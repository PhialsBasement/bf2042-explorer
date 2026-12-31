//! Mod folders, and stacking them into one overlay.
//!
//! Each folder in the game's Overlays folder is a mod. Its files are named as
//! the explorer exports them:
//!
//! - `<path>.png` repaints a texture;
//! - `<path>.<kind>`, such as `.mesh` or `.ebx`, replaces a file's raw bytes;
//! - `chunks/<2 digits>/<id>.chunk` replaces a chunk's.
//!
//! Mods stack in the order of their names, and the last one wins. A name that
//! starts with "_" is left out.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use image::RgbaImage;
use rayon::prelude::*;

use crate::archive::{Guid, MODS};
use crate::overlay::{self, Overlay};
use crate::store::Store;
use crate::texture::Texture;
use crate::{bytes, kinds, Error, Result};

pub const FOLDER: &str = "Overlays";
/// Written into Mods, so that only a folder made here is ever replaced.
const LIST: &str = "overlays.txt";
const OFF: char = '_';
/// Notes and licences that mods come with.
const IGNORED: [&str; 4] = ["txt", "md", "jpg", "license"];

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Target {
    Chunk(Guid),
    File(Option<u32>, String),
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
        }
    }
    report.tables = install(store, overlay, &report.mods)?;
    Ok(report)
}

fn label(store: &Store, target: &Target) -> String {
    match target {
        Target::File(_, path) => path.clone(),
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
    if IGNORED.contains(&extension) {
        return Ok(Vec::new());
    }
    if extension == "png" {
        return repaint(store, path, &picture(file)?);
    }
    let data = std::fs::read(file)?;
    if extension == kinds::CHUNK {
        let guid = path.rsplit('/').next().and_then(bytes::from_hex).and_then(|g| g.try_into().ok());
        let guid = guid.ok_or_else(|| Error::new("is not named after a chunk"))?;
        store.by_guid(&guid, kinds::CHUNK).ok_or_else(|| Error::new("the game has no such chunk"))?;
        return Ok(vec![(Target::Chunk(guid), data)]);
    }
    let resource = kinds::resource(extension).ok_or_else(|| Error::new("is of a kind that cannot be replaced"))?;
    store.find(path, &kinds::name(resource)).ok_or_else(|| Error::new("the game has no such file"))?;
    Ok(vec![(Target::File(resource, path.to_owned()), data)])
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
        Writer { root: store.archive.root.join(FOLDER).join(name) }
    }

    fn save(&self, inside: &str, data: &[u8]) -> Result<()> {
        let path = self.root.join(inside);
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        Ok(std::fs::write(path, data)?)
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
