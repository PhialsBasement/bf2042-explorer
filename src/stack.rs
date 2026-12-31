//! Mod folders, and stacking them into one overlay.
//!
//! Each folder in the game's Overlays folder is a mod. Its files are named as
//! the explorer exports them:
//!
//! - `<path>.png` repaints a texture;
//! - `<path>.<kind>`, such as `.mesh` or `.ebx`, replaces a file's raw bytes;
//! - `chunks/<2 digits>/<id>.chunk` replaces a chunk's.
//!
//! What the game does not have goes into a bundle: the same names, inside
//! `add/<bundle>.bundle/`. A file that is neither EBX nor a chunk needs one
//! named `<path>.<kind>.info` beside it, with its id and meta in hex.
//!
//! Mods stack in the order of their names, and the last one wins. A name that
//! starts with "_" is left out.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use image::RgbaImage;
use rayon::prelude::*;

use crate::archive::{Guid, MODS};
use crate::bundle_list::Resource;
use crate::overlay::{self, New, Overlay};
use crate::store::Store;
use crate::texture::Texture;
use crate::{bytes, kinds, Error, Result};

pub const FOLDER: &str = "Overlays";
/// Written into Mods, so that only a folder made here is ever replaced.
const LIST: &str = "overlays.txt";
const OFF: char = '_';
const ADD: &str = "add/";
const BUNDLE_END: &str = ".bundle/";
const INFO: &str = "info";
/// An info file holds an id of this many bytes, then the meta.
const ID_SIZE: usize = 8;
/// Notes and licences that mods come with.
const IGNORED: [&str; 4] = ["txt", "md", "jpg", "license"];

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Target {
    Chunk(Guid),
    File(Option<u32>, String),
    /// What the bundle of this name gets: a file, and its info if it has one.
    New(String, Box<Target>, Vec<u8>),
}

pub struct Report {
    pub mods: Vec<String>,
    pub files: usize,
    /// What was replaced twice: the file, the mod that lost, the one that won.
    pub clashes: Vec<(String, String, String)>,
    pub tables: Vec<PathBuf>,
}

/// The mods that are on, in stacking order.
pub fn mods(folder: &Path) -> Result<Vec<PathBuf>> {
    if !folder.exists() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        if path.is_dir() && !name_of(&path).starts_with([OFF, '.']) {
            out.push(path);
        }
    }
    out.sort();
    Ok(out)
}

fn name_of(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

fn files_in(folder: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        if path.is_dir() {
            files_in(&path, out)?;
        } else {
            out.push(path);
        }
    }
    Ok(())
}

/// Merge every mod in the game's Overlays folder into its Mods folder.
pub fn build(store: &Store) -> Result<Report> {
    let root = &store.archive.root;
    let mods = mods(&root.join(FOLDER))?;
    let mut wanted: BTreeMap<Target, (usize, Vec<u8>)> = BTreeMap::new();
    let mut report = Report {
        mods: mods.iter().map(|m| name_of(m)).collect(),
        files: 0,
        clashes: Vec::new(),
        tables: Vec::new(),
    };
    for (number, folder) in mods.iter().enumerate() {
        let mut files = Vec::new();
        files_in(folder, &mut files)?;
        files.sort();
        report.files += files.len();
        let read = files
            .par_iter()
            .map(|file| read(store, folder, file).map_err(|e| Error::new(format!("{}: {e}", file.display()))))
            .collect::<Result<Vec<_>>>()?;
        for (target, data) in read.into_iter().flatten() {
            if let Some((loser, _)) = wanted.insert(target.clone(), (number, data)) {
                if loser != number {
                    let label = label(store, &target);
                    report.clashes.push((label, report.mods[loser].clone(), report.mods[number].clone()));
                }
            }
        }
    }
    let mut overlay = Overlay::default();
    for (target, (_, data)) in wanted {
        match target {
            Target::Chunk(guid) => overlay.chunk(guid, &data)?,
            Target::File(resource, path) => overlay.file(resource, &path, &data)?,
            Target::New(bundle, file, info) => overlay.add_file(&bundle, new_file(*file, &info)?, data)?,
        }
    }
    report.tables = install(store, overlay, &report.mods)?;
    Ok(report)
}

fn label(store: &Store, target: &Target) -> String {
    match target {
        Target::File(_, path) => path.clone(),
        Target::New(_, file, _) => label(store, file),
        Target::Chunk(guid) => store
            .by_guid(guid, kinds::CHUNK)
            .map_or_else(|| bytes::hex(guid), |i| store.index.entries[i].path.clone()),
    }
}

/// What one file of a mod replaces, and with what.
fn read(store: &Store, folder: &Path, file: &Path) -> Result<Vec<(Target, Vec<u8>)>> {
    let inside = file.strip_prefix(folder).map_err(|e| Error::new(e.to_string()))?;
    let inside = inside.to_string_lossy().replace('\\', "/").to_lowercase();
    let (path, extension) = inside.rsplit_once('.').ok_or_else(|| Error::new("has no extension"))?;
    if IGNORED.contains(&extension) || extension == INFO {
        return Ok(Vec::new());
    }
    if let Some((bundle, inside)) = inside.strip_prefix(ADD).and_then(|rest| rest.split_once(BUNDLE_END)) {
        return Ok(vec![added(bundle, inside, file)?]);
    }
    if extension == "png" {
        return repaint(store, path, &picture(file)?);
    }
    let data = std::fs::read(file)?;
    if extension == kinds::CHUNK {
        let guid = chunk_guid(path)?;
        store.by_guid(&guid, kinds::CHUNK).ok_or_else(|| Error::new("the game has no such chunk"))?;
        return Ok(vec![(Target::Chunk(guid), data)]);
    }
    let resource = kinds::resource(extension).ok_or_else(|| Error::new("is of a kind that cannot be replaced"))?;
    store.find(path, &kinds::name(resource)).ok_or_else(|| Error::new("the game has no such file"))?;
    Ok(vec![(Target::File(resource, path.to_owned()), data)])
}

fn chunk_guid(path: &str) -> Result<Guid> {
    let guid = path.rsplit('/').next().and_then(bytes::from_hex).and_then(|g| g.try_into().ok());
    guid.ok_or_else(|| Error::new("is not named after a chunk"))
}

fn added(bundle: &str, inside: &str, file: &Path) -> Result<(Target, Vec<u8>)> {
    let (path, extension) = inside.rsplit_once('.').ok_or_else(|| Error::new("has no extension"))?;
    let data = std::fs::read(file)?;
    if extension == kinds::CHUNK {
        return Ok((Target::New(bundle.to_owned(), Box::new(Target::Chunk(chunk_guid(path)?)), info_of(file)?), data));
    }
    let resource = kinds::resource(extension).ok_or_else(|| Error::new("is of a kind that cannot be added"))?;
    let info = match resource {
        None => Vec::new(),
        Some(_) => info_of(file)?,
    };
    Ok((Target::New(bundle.to_owned(), Box::new(Target::File(resource, path.to_owned())), info), data))
}

/// What the file beside a new one says about it.
fn info_of(file: &Path) -> Result<Vec<u8>> {
    let text = std::fs::read_to_string(format!("{}.{INFO}", file.display()))?;
    bytes::from_hex(&text).ok_or_else(|| Error::new("has an info file that is not hex"))
}

fn new_file(file: Target, info: &[u8]) -> Result<New> {
    match file {
        Target::Chunk(guid) => Ok(New::Chunk(guid, bytes::u32_le(info, 0)?)),
        Target::File(None, path) => Ok(New::Ebx(path)),
        Target::File(Some(kind), path) => {
            Ok(New::Resource(path, Resource { kind, id: bytes::u64_le(info, 0)?, meta: bytes::array(info, ID_SIZE)? }))
        }
        Target::New(..) => Err(Error::new("a new file is inside another")),
    }
}

fn picture(file: &Path) -> Result<RgbaImage> {
    Ok(image::open(file).map_err(|e| Error::new(e.to_string()))?.into_rgba8())
}

fn repaint(store: &Store, path: &str, image: &RgbaImage) -> Result<Vec<(Target, Vec<u8>)>> {
    let file = store.find(path, kinds::TEXTURE).ok_or_else(|| Error::new("the game has no such texture"))?;
    let (header, data) = Texture::repaint(&store.read(&store.index.entries[file])?, image)?;
    let chunk = Texture::parse(&header)?.chunk;
    let kind = kinds::resource(kinds::TEXTURE).flatten();
    Ok(vec![
        (Target::File(kind, path.to_owned()), overlay::texture_header(&header)?),
        (Target::Chunk(chunk), data),
    ])
}

/// Written beside the old overlay and swapped in whole. With no mods left,
/// the old one is only taken away.
fn install(store: &Store, overlay: Overlay, mods: &[String]) -> Result<Vec<PathBuf>> {
    let root = &store.archive.root;
    let (live, draft) = (root.join(MODS), root.join(format!("{MODS}.new")));
    if live.exists() && !live.join(LIST).exists() {
        return Err(Error::new(format!("{} was not made by this program; move it away first", live.display())));
    }
    if draft.exists() {
        std::fs::remove_dir_all(&draft)?;
    }
    let mut tables = Vec::new();
    if !overlay.is_empty() {
        std::fs::create_dir_all(&draft)?;
        std::fs::write(draft.join(LIST), mods.join("\n"))?;
        tables = overlay.write(&store.archive, &draft)?;
    }
    if live.exists() {
        std::fs::remove_dir_all(&live)?;
    }
    if draft.exists() {
        std::fs::rename(&draft, &live)?;
    }
    Ok(tables)
}

/// Saves a mod's files under the names `build` expects.
pub struct Writer {
    root: PathBuf,
}

impl Writer {
    pub fn new(store: &Store, name: &str) -> Writer {
        Writer::at(&store.archive.root.join(FOLDER).join(name))
    }

    /// Save to a folder that is not in the game.
    pub fn at(root: &Path) -> Writer {
        Writer { root: root.to_owned() }
    }

    fn save(&self, inside: &str, data: &[u8]) -> Result<()> {
        let path = self.root.join(inside);
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        Ok(std::fs::write(path, data)?)
    }

    /// A new EBX file for a bundle.
    pub fn new_ebx(&self, bundle: &str, path: &str, data: &[u8]) -> Result<()> {
        self.file(&format!("{ADD}{bundle}{BUNDLE_END}{path}"), kinds::EBX, data)
    }

    /// A new file of another kind for a bundle.
    pub fn new_resource(&self, bundle: &str, path: &str, resource: Resource, data: &[u8]) -> Result<()> {
        let path = format!("{ADD}{bundle}{BUNDLE_END}{path}");
        let kind = kinds::name(Some(resource.kind));
        let info = [resource.id.to_le_bytes().as_slice(), &resource.meta].concat();
        self.file(&path, &kind, data)?;
        self.save(&format!("{path}.{}.{INFO}", kinds::extension(&kind)), bytes::hex(&info).as_bytes())
    }

    /// `owner` is the path of the mesh or texture that the chunk belongs to.
    pub fn new_chunk(&self, bundle: &str, owner: &str, guid: &Guid, data: &[u8]) -> Result<()> {
        let name = bytes::hex(guid);
        let path = format!("{ADD}{bundle}{BUNDLE_END}chunks/{}/{name}.{}", &name[..2], kinds::CHUNK);
        self.save(&path, data)?;
        self.save(&format!("{path}.{INFO}"), bytes::hex(&bytes::name_hash(owner).to_le_bytes()).as_bytes())
    }

    /// A file's raw bytes, of one of the names in `kinds`.
    pub fn file(&self, path: &str, kind: &str, data: &[u8]) -> Result<()> {
        self.save(&format!("{path}.{}", kinds::extension(kind)), data)
    }

    pub fn chunk(&self, guid: &Guid, data: &[u8]) -> Result<()> {
        let name = bytes::hex(guid);
        self.save(&format!("chunks/{}/{name}.{}", &name[..2], kinds::CHUNK), data)
    }

    /// Any size will do; it is fitted to the texture.
    pub fn picture(&self, path: &str, image: &RgbaImage) -> Result<()> {
        let mut out = std::io::Cursor::new(Vec::new());
        image.write_to(&mut out, image::ImageFormat::Png).map_err(|e| Error::new(e.to_string()))?;
        self.save(&format!("{path}.png"), &out.into_inner())
    }
}
