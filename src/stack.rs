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
//! A map of its own is a text file, `maps/<Name>.map`. Its first line is the
//! name of the stock map that it starts out as, such as `mp_ridge`, and its
//! second is the title that the server gives it in the menu. What is in the
//! folder `maps/<Name>/` changes that map alone; the files in it go by the
//! stock map's names. With a file `only.files` in it, the map has just what
//! this lists: a type, `chunk` or `bundle`, a space, and a name or id on each
//! line.
//!
//! A new map can have bundles that its stock map does not: `add/<bundle>.bundle/`
//! with a file `new.bundle` in it, and the world that the bundle is named after.
//! Chunks in `loose/` are only listed in the map's table, such as the near
//! levels of detail of a mesh. A chunk in a bundle has the hash of its owner's
//! name in its `.info`; with a number behind that, the bundle only has the chunk
//! from that byte on, and the table has all of it.
//!
//! Mods stack in the order of their names, and the last one wins. A name that
//! starts with "_" is left out.
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use image::RgbaImage;
use rayon::prelude::*;

use crate::archive::{Guid, MODS};
use crate::archives::Data;
use crate::bundle_list::{Resource, Wanted};
use crate::names::Names;
use crate::new_map::names;
use crate::overlay::{self, MapChanges, New, Overlay};
use crate::store::Store;
use crate::texture::Texture;
use crate::{archives, bytes, kinds, streaming, Error, Result};

pub const FOLDER: &str = "Overlays";
/// Written into Mods, so that only a folder made here is ever replaced.
const LIST: &str = "overlays.txt";
const OFF: char = '_';
const ADD: &str = "add/";
const BUNDLE_END: &str = ".bundle/";
/// Says that a bundle is one the stock map does not have.
const NEW_BUNDLE: &str = "new.bundle";
const LOOSE: &str = "loose/";
const INFO: &str = "info";
const MAPS: &str = "maps/";
const MAP: &str = "map";
/// Of a map's file: its stock map, its title, its modes, its place, and the
/// folder of its pictures for the menu.
const ART_LINE: usize = 4;
/// The folder of its teams, then their factions. What is behind
/// those is for the server.
const SIDES_LINE: usize = 5;
const SIDES_WORDS: usize = 3;
/// Behind them, when the side like the RU is team 1. The
/// line has the teams in order; here the US's is first.
const SWAPPED: &str = "swapped";
const ONLY: &str = "only.files";
const BUNDLE: &str = "bundle";
/// An info file holds an id of this many bytes, then the meta.
const ID_SIZE: usize = 8;
/// That of a chunk starts with its owner's hash, in bytes.
const HASH_SIZE: usize = 4;
/// Notes and licences that mods come with.
const IGNORED: [&str; 4] = ["txt", "md", "jpg", "license"];

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Target {
    Chunk(Guid),
    File(Option<u32>, String),
    /// What the bundle of this name gets: a file, and its info if it has one.
    New(String, Box<Target>, Vec<u8>),
    /// A new map of this name.
    Map(String),
    /// All that a new map has.
    Only,
    /// What the bots and squads of its factions are called.
    Names,
    /// Something of that map alone, by its name in small letters.
    InMap(String, Box<Target>),
    /// A bundle that the stock map does not have.
    Bundle(String),
    /// A chunk that is only in the new map's table.
    Loose(Guid),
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
    let report = build_from(store, &root.join(FOLDER), &root.join(MODS))?;
    // The game opens a file's folder in Data before it looks for the file, and
    // only the file is then taken from Mods. A new map's folder has to exist.
    for folder in report.tables.iter().filter_map(|table| table.parent()) {
        std::fs::create_dir_all(root.join(folder))?;
    }
    Ok(report)
}

/// The files of all mods, by what they are for, with the number of their mod.
type Stacked = BTreeMap<Target, (usize, Data)>;

/// Merge every mod in `folder` into an overlay at `live`. It is written beside
/// the old one and swapped in whole. With no mods left, the old one is only
/// taken away.
pub fn build_from(store: &Store, folder: &Path, live: &Path) -> Result<Report> {
    if live.exists() && !live.join(LIST).exists() {
        return Err(Error::new(format!("{} was not made by this program; move it away first", live.display())));
    }
    let (mut report, stacked) = stack(store, &mods(folder)?)?;
    let draft = live.with_extension("new");
    if draft.exists() {
        std::fs::remove_dir_all(&draft)?;
    }
    if !stacked.is_empty() {
        let written = fill(store, stacked, live, &draft, &report.mods);
        if written.is_err() && draft.exists() {
            std::fs::remove_dir_all(&draft)?;
        }
        report.tables = written?;
    }
    if live.exists() {
        std::fs::remove_dir_all(live)?;
    }
    if draft.exists() {
        std::fs::rename(&draft, live)?;
    }
    Ok(report)
}

fn stack(store: &Store, mods: &[PathBuf]) -> Result<(Report, Stacked)> {
    let mut stacked = Stacked::new();
    let mut report = Report { mods: mods.iter().map(|m| name_of(m)).collect(), files: 0, clashes: Vec::new(), tables: Vec::new() };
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
            if let Some((loser, _)) = stacked.insert(target.clone(), (number, data)) {
                if loser != number {
                    let label = label(store, &target);
                    report.clashes.push((label, report.mods[loser].clone(), report.mods[number].clone()));
                }
            }
        }
    }
    check_names(store, &stacked)?;
    Ok((report, stacked))
}

/// New meshes and textures are found by the hash of their names.
fn check_names(store: &Store, stacked: &Stacked) -> Result<()> {
    let mut names = Names::of(store);
    for target in stacked.keys() {
        let inside = if let Target::InMap(_, inside) = target { inside } else { target };
        let Target::New(_, file, _) = inside else { continue };
        if let Target::File(Some(kind), path) = &**file {
            names.claim(*kind, path)?;
        }
    }
    Ok(())
}

/// Write the overlay below `draft`. `live` is the last one.
fn fill(store: &Store, stacked: Stacked, live: &Path, draft: &Path, mods: &[String]) -> Result<Vec<PathBuf>> {
    std::fs::create_dir_all(draft)?;
    std::fs::write(draft.join(LIST), mods.join("\n"))?;
    let mut overlay = Overlay::new(&store.archive, draft)?;
    let on_disk = |(_, data): &'_ (usize, Data)| if let Data::File(path) = data { Some(path.clone()) } else { None };
    let files: Vec<PathBuf> = stacked.values().filter_map(on_disk).collect();
    overlay.keep(live, files.iter().map(PathBuf::as_path))?;

    let mut changes: BTreeMap<String, MapChanges> = BTreeMap::new();
    let (in_maps, others): (Vec<_>, Vec<_>) = stacked.into_iter().partition(|(target, _)| matches!(target, Target::InMap(..)));
    for (target, (_, data)) in in_maps {
        let Target::InMap(map, inside) = target else { continue };
        change_map(changes.entry(map).or_default(), *inside, data)?;
    }
    for (target, (_, data)) in others {
        match target {
            Target::Chunk(guid) => overlay.chunk(guid, &data.load()?)?,
            Target::File(resource, path) => overlay.file(resource, &path, &data.load()?)?,
            Target::New(bundle, file, info) => overlay.add_file(&bundle, new_file(*file, &info)?, &data.load()?)?,
            Target::Map(name) => {
                let text = String::from_utf8_lossy(&data.load()?).into_owned();
                // the lines between are for the server
                let line = |number: usize| text.lines().nth(number).map(str::trim).filter(|line| !line.is_empty());
                let mut changes = changes.remove(&name.to_lowercase()).unwrap_or_default();
                changes.art = line(ART_LINE).map(str::to_owned);
                let words: Vec<&str> = line(SIDES_LINE).into_iter().flat_map(str::split_whitespace).collect();
                changes.sides = words.iter().take(SIDES_WORDS).map(|word| (*word).to_owned()).collect();
                if words.len() > SIDES_WORDS && words[SIDES_WORDS..].contains(&SWAPPED) {
                    changes.sides[1..].reverse();
                }
                overlay.map(&store.archive, line(0).unwrap_or_default(), &name, changes)?;
            }
            Target::Bundle(_) | Target::Loose(_) => return Err(Error::new("only a new map can have bundles and loose chunks of its own")),
            Target::InMap(..) | Target::Only | Target::Names => {}
        }
    }
    if let Some(map) = changes.keys().next() {
        return Err(Error::new(format!("there are files for a map {map}, which no mod makes")));
    }
    overlay.write(&store.archive)
}

fn change_map(change: &mut MapChanges, target: Target, data: Data) -> Result<()> {
    match target {
        Target::New(bundle, file, info) => change.added.push((bundle, new_file(*file, &info)?, data)),
        Target::File(resource, path) => drop(change.changed.insert((resource, path), data.load()?.into_owned())),
        Target::Only => change.only = Some(wanted_files(&String::from_utf8_lossy(&data.load()?))?),
        Target::Names => change.names = serde_json::from_slice(&data.load()?).map_err(|e| Error::new(format!("{}: {e}", names::FILE)))?,
        Target::Bundle(name) => change.bundles.push(name),
        Target::Loose(guid) => change.loose.push((guid, data)),
        _ => return Err(Error::new("a new map can only have files of its own")),
    }
    Ok(())
}

fn wanted_files(text: &str) -> Result<Wanted> {
    let mut out = Wanted::default();
    for line in text.lines() {
        let (kind, name) = line.split_once(' ').ok_or_else(|| Error::new(format!("{ONLY} has a line without a name")))?;
        if kind == kinds::CHUNK {
            out.chunks.insert(chunk_guid(name)?);
            continue;
        }
        if kind == BUNDLE {
            out.bundles.insert(name.to_owned());
            continue;
        }
        let kind = kinds::resource(kind).ok_or_else(|| Error::new(format!("{ONLY} has an unknown type {kind}")))?;
        out.files.insert((kind, name.to_owned()));
    }
    Ok(out)
}

fn label(store: &Store, target: &Target) -> String {
    match target {
        Target::File(_, path) => path.clone(),
        Target::New(_, file, _) => label(store, file),
        Target::Map(name) => name.clone(),
        Target::InMap(_, file) => label(store, file),
        Target::Only => ONLY.to_owned(),
        Target::Names => names::FILE.to_owned(),
        Target::Bundle(name) => name.clone(),
        Target::Loose(guid) => bytes::hex(guid),
        Target::Chunk(guid) => store
            .by_guid(guid, kinds::CHUNK)
            .map_or_else(|| bytes::hex(guid), |i| store.index.entries[i].path.clone()),
    }
}

/// What one file of a mod replaces, and with what.
fn read(store: &Store, folder: &Path, file: &Path) -> Result<Vec<(Target, Data)>> {
    let inside = file.strip_prefix(folder).map_err(|e| Error::new(e.to_string()))?;
    let inside = inside.to_string_lossy().replace('\\', "/").to_lowercase();
    if let Some((map, rest)) = inside.strip_prefix(MAPS).and_then(|rest| rest.split_once('/')) {
        let targets = match rest {
            ONLY => vec![(Target::Only, Data::File(file.to_owned()))],
            names::FILE => vec![(Target::Names, Data::File(file.to_owned()))],
            _ => read_as(store, rest, file)?,
        };
        return Ok(targets.into_iter().map(|(target, data)| (Target::InMap(map.to_owned(), Box::new(target)), data)).collect());
    }
    read_as(store, &inside, file)
}

/// The same for a file as if it was at `inside` in a mod's folder.
fn read_as(store: &Store, inside: &str, file: &Path) -> Result<Vec<(Target, Data)>> {
    let (path, extension) = inside.rsplit_once('.').ok_or_else(|| Error::new("has no extension"))?;
    if IGNORED.contains(&extension) || extension == INFO {
        return Ok(Vec::new());
    }
    if let Some((bundle, inside)) = inside.strip_prefix(ADD).and_then(|rest| rest.split_once(BUNDLE_END)) {
        return Ok(vec![added(bundle, inside, file)?]);
    }
    let data = Data::File(file.to_owned());
    if let Some(chunk) = path.strip_prefix(LOOSE).filter(|_| extension == kinds::CHUNK) {
        return Ok(vec![(Target::Loose(chunk_guid(chunk)?), data)]);
    }
    if extension == MAP && path.starts_with(MAPS) {
        // spelled as in the file's name, not in small letters
        let name = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        return Ok(vec![(Target::Map(name), data)]);
    }
    if extension == "png" {
        return repaint(store, path, &picture(file)?);
    }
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

fn added(bundle: &str, inside: &str, file: &Path) -> Result<(Target, Data)> {
    let data = Data::File(file.to_owned());
    if inside == NEW_BUNDLE {
        return Ok((Target::Bundle(bundle.to_owned()), data));
    }
    let (path, extension) = inside.rsplit_once('.').ok_or_else(|| Error::new("has no extension"))?;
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
        Target::Chunk(guid) if info.len() > HASH_SIZE => Ok(New::Streamed(guid, bytes::u32_le(info, 0)?, bytes::u32_le(info, HASH_SIZE)?)),
        Target::Chunk(guid) => Ok(New::Chunk(guid, bytes::u32_le(info, 0)?)),
        Target::File(None, path) => Ok(New::Ebx(path)),
        Target::File(Some(kind), path) => {
            Ok(New::Resource(path, Resource { kind, id: bytes::u64_le(info, 0)?, meta: bytes::array(info, ID_SIZE)? }))
        }
        _ => Err(Error::new("a bundle cannot hold this")),
    }
}

fn picture(file: &Path) -> Result<RgbaImage> {
    Ok(image::open(file).map_err(|e| Error::new(e.to_string()))?.into_rgba8())
}

fn repaint(store: &Store, path: &str, image: &RgbaImage) -> Result<Vec<(Target, Data)>> {
    let file = store.find(path, kinds::TEXTURE).ok_or_else(|| Error::new("the game has no such texture"))?;
    let (header, data) = Texture::repaint(&store.read(&store.index.entries[file])?, image)?;
    let chunk = Texture::parse(&header)?.chunk;
    let kind = kinds::resource(kinds::TEXTURE).flatten();
    Ok(vec![
        (Target::File(kind, path.to_owned()), Data::Bytes(overlay::texture_header(&header)?)),
        (Target::Chunk(chunk), Data::Bytes(data)),
    ])
}

fn chunk_path(bundle: &str, guid: &Guid) -> String {
    let name = bytes::hex(guid);
    format!("{ADD}{bundle}{BUNDLE_END}chunks/{}/{name}.{}", &name[..2], kinds::CHUNK)
}

/// Saves a mod's files under the names `build` expects.
pub struct Writer {
    root: PathBuf,
    /// What was saved by this one.
    saved: Mutex<HashSet<PathBuf>>,
}

impl Writer {
    pub fn new(store: &Store, name: &str) -> Writer {
        Writer::at(&store.archive.root.join(FOLDER).join(name))
    }

    /// Save files that only one new map gets.
    pub fn for_map(store: &Store, name: &str, map: &str) -> Writer {
        Writer::at(&store.archive.root.join(FOLDER).join(name).join(MAPS).join(map))
    }

    /// Take away what was saved for that map before.
    pub fn clear(&self) -> Result<()> {
        if self.root.exists() {
            std::fs::remove_dir_all(&self.root)?;
        }
        Ok(())
    }

    /// The text file that makes a folder of files a map, beside that folder.
    pub fn map(&self, text: &str) -> Result<()> {
        Ok(std::fs::write(self.root.with_extension(MAP), text)?)
    }

    /// Save to a folder that is not in the game.
    pub fn at(root: &Path) -> Writer {
        Writer { root: root.to_owned(), saved: Mutex::default() }
    }

    /// A file that already is the same is left alone, so that the next build
    /// knows that it did not change.
    fn save(&self, inside: &str, data: &[u8]) -> Result<()> {
        let path = self.root.join(inside);
        let size = std::fs::metadata(&path).map_or(0, |facts| facts.len());
        let is_same = size == data.len() as u64 && std::fs::read(&path).is_ok_and(|old| old == data);
        if !is_same {
            archives::save(&path, data)?;
        }
        self.remember(path);
        Ok(())
    }

    fn remember(&self, path: PathBuf) {
        self.saved.lock().unwrap_or_else(|e| e.into_inner()).insert(path);
    }

    /// Whether a chunk of this size was saved before. It stays then. Only for
    /// ids that are made from what is in the chunk.
    pub(crate) fn has_chunk(&self, bundle: &str, guid: &Guid, size: usize) -> bool {
        let path = self.root.join(chunk_path(bundle, guid));
        let is_there = std::fs::metadata(&path).is_ok_and(|facts| facts.len() == size as u64);
        if is_there {
            self.remember(path);
        }
        is_there
    }

    /// Take away what was there before and was not saved again. Use this in place
    /// of `clear` to make a large map again quickly.
    pub fn prune(&self) -> Result<()> {
        let mut files = Vec::new();
        files_in(&self.root, &mut files)?;
        let saved = self.saved.lock().unwrap_or_else(|e| e.into_inner());
        files.iter().filter(|path| !saved.contains(*path)).try_for_each(|path| Ok(std::fs::remove_file(path)?))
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
        self.chunk_data(bundle, guid, data)?;
        self.chunk_info(bundle, owner, guid, None)
    }

    /// The chunk of a texture that is streamed: the map's table has all of it,
    /// and the bundle what is behind the first `start` bytes.
    pub fn streamed_chunk(&self, bundle: &str, owner: &str, guid: &Guid, data: &[u8], start: u32) -> Result<()> {
        self.chunk_data(bundle, guid, data)?;
        self.chunk_info(bundle, owner, guid, Some(start))
    }

    pub(crate) fn chunk_data(&self, bundle: &str, guid: &Guid, data: &[u8]) -> Result<()> {
        self.save(&chunk_path(bundle, guid), data)
    }

    /// Say whose a chunk is, and from where on the bundle has it.
    pub(crate) fn chunk_info(&self, bundle: &str, owner: &str, guid: &Guid, start: Option<u32>) -> Result<()> {
        let info = bytes::name_hash(owner).to_le_bytes().into_iter().chain(start.into_iter().flat_map(u32::to_le_bytes));
        let info = bytes::hex(&info.collect::<Vec<u8>>());
        self.save(&format!("{}.{INFO}", chunk_path(bundle, guid)), info.as_bytes())
    }

    /// A chunk that only the map's table has: a near level of detail of a mesh.
    pub fn loose_chunk(&self, guid: &Guid, data: &[u8]) -> Result<()> {
        let name = bytes::hex(guid);
        self.save(&format!("{LOOSE}chunks/{}/{name}.{}", &name[..2], kinds::CHUNK), data)
    }

    /// A bundle that the stock map does not have. It has to get the world that it
    /// is named after, and another world has to place that.
    pub fn new_bundle(&self, bundle: &str) -> Result<()> {
        self.save(&format!("{ADD}{bundle}{BUNDLE_END}{NEW_BUNDLE}"), &[])
    }

    /// A mesh file with its levels of detail, the nearest first. The nearest are
    /// streamed, as in the game's meshes.
    pub fn new_mesh(&self, bundle: &str, path: &str, resource: Resource, mut file: Vec<u8>, chunks: &[(Guid, Vec<u8>)]) -> Result<()> {
        let loose = streaming::loose_levels(chunks.len());
        streaming::mark_levels(&mut file, loose)?;
        let (near, far) = chunks.split_at(loose);
        near.iter().try_for_each(|(guid, data)| self.loose_chunk(guid, data))?;
        far.iter().try_for_each(|(guid, data)| self.new_chunk(bundle, path, guid, data))?;
        self.new_resource(bundle, path, resource, &file)
    }

    /// A file's raw bytes, of one of the names in `kinds`.
    pub fn file(&self, path: &str, kind: &str, data: &[u8]) -> Result<()> {
        self.save(&format!("{path}.{}", kinds::extension(kind)), data)
    }

    /// What bots and squads are called, by the faction.
    pub fn names(&self, names: &names::All) -> Result<()> {
        let data = serde_json::to_vec_pretty(names).map_err(|e| Error::new(format!("{}: {e}", names::FILE)))?;
        self.save(names::FILE, &data)
    }

    /// Say all that a new map has.
    pub fn only(&self, wanted: &Wanted) -> Result<()> {
        let files = wanted.files.iter().map(|(kind, name)| format!("{} {name}\n", kinds::extension(&kinds::name(*kind))));
        let mut lines: Vec<String> = files.chain(wanted.chunks.iter().map(|id| format!("{} {}\n", kinds::CHUNK, bytes::hex(id)))).collect();
        lines.extend(wanted.bundles.iter().map(|name| format!("{BUNDLE} {name}\n")));
        lines.sort();
        self.save(ONLY, lines.concat().as_bytes())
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
