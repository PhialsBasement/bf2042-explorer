//! Overlays: new versions of files, without touching the originals.
//!
//! New data goes into new archives, and copies of the tables that name those
//! files are changed to point at them. All of it is written to the game's Mods
//! folder, where dinput8.dll finds it. The tables' signatures no longer match,
//! which dinput8.dll tells the game to accept.
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use rayon::prelude::*;

use crate::archive::{Archive, Bundle, Guid, Item, Location, Toc, SIGNATURE_SIZE};
use crate::archives::{save, stored_start, Archives, Data, Stored};
use crate::bundle_list::{Placed, Resource, Wanted};
use crate::ebx_write::Draft;
use crate::layout::Layout;
use crate::map::{self, Changed, Copied, Rename};
use crate::menu::{self, Art};
use crate::new_map::{briefing, names, teams};
use crate::table;
use crate::{bytes, kinds, Error, Result};

/// Every bundle's name starts with this.
const PLATFORM: &str = "win32/";
/// A table keeps this in the size of every bundle, above the size itself.
pub(crate) const BUNDLE_FLAG: u32 = 0x4000_0000;
const BUNDLE_HEADER: usize = 32;

/// A file that a bundle does not have yet.
#[derive(Clone, Debug)]
pub enum New {
    Ebx(String),
    Resource(String, Resource),
    /// With the hash of the name of the file it belongs to.
    Chunk(Guid, u32),
    /// A chunk that the map's table has whole, of which the bundle only has what
    /// is behind this many bytes: the small versions of a picture.
    Streamed(Guid, u32, u32),
}

impl std::fmt::Display for New {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            New::Ebx(name) | New::Resource(name, _) => f.write_str(name),
            New::Chunk(guid, _) | New::Streamed(guid, ..) => write!(f, "chunk {}", bytes::hex(guid)),
        }
    }
}

type Addition = (New, Stored);

pub struct Overlay {
    target: PathBuf,
    archives: Archives,
    chunks: HashMap<Guid, Stored>,
    /// By resource type and name; an EBX file has no type.
    files: HashMap<(Option<u32>, String), Stored>,
    /// By the bundle's name, without its platform.
    additions: HashMap<String, Vec<Addition>>,
    /// Maps of our own.
    maps: Vec<NewMap>,
    /// The ids of their descriptions.
    levels: Vec<Guid>,
    /// The menu's files that got records for them.
    menu: HashMap<String, Draft>,
}

/// What a new map has other than its stock map.
#[derive(Default)]
pub struct MapChanges {
    pub changed: Changed,
    /// New files, by the bundle that gets them. Like all else here, bundles go
    /// by the stock map's name.
    pub added: Vec<(String, New, Data)>,
    /// Bundles that the stock map does not have, each for a world of its name.
    pub bundles: Vec<String>,
    /// Chunks that are only in the map's table: the near levels of detail of
    /// meshes.
    pub loose: Vec<(Guid, Data)>,
    /// All that the map has. Without this it has all that its stock map has.
    pub only: Option<Wanted>,
    /// The folder of its own pictures for the menu, in the game.
    pub art: Option<String>,
    /// The folder of its teams, then the names of the factions.
    /// Empty for the US and RU.
    pub sides: Vec<String>,
    /// What the bots and squads of those are called.
    pub names: names::All,
}

/// A map's table, still to be written.
struct NewMap {
    /// Paths below `Data`, without an extension.
    like: String,
    table: String,
    signature: Vec<u8>,
    bundles: Vec<PlacedBundle>,
    chunks: Vec<(Guid, Location)>,
}

const LAYOUT: &str = "Data/layout.toc";
/// The list of all levels, by the ids of their descriptions, in order. A
/// server that is told to load a level looks for it here, and crashes when
/// it is missing.
const LEVEL_LIST: &str = "worldlistreport";
/// Where that file keeps its list.
const LEVELS_AT: usize = 32;
const DESCRIPTION: &str = "/description";

/// The tables with the menu's files.
const MENU_TABLES: [&str; 2] = ["ui.toc", "globals.toc"];
/// What the names of the files with the maps' records have in them.
const MENU_RECORDS: &str = "/uileveldescriptionmetadata";
const LOADING_SCREENS: &str = "common/ui/loadingscreen/loadingscreenconfig";
const LEVEL_TITLE: &str = "_leveldescription";

impl Overlay {
    /// One that is written below `target` while it is filled.
    pub fn new(archive: &Archive, target: &Path) -> Result<Overlay> {
        Ok(Overlay {
            target: target.to_owned(),
            archives: Archives::new(archive, target)?,
            chunks: HashMap::new(),
            files: HashMap::new(),
            additions: HashMap::new(),
            maps: Vec::new(),
            levels: Vec::new(),
            menu: HashMap::new(),
        })
    }

    /// Use the archives of the last overlay, in `old`, that hold these files.
    pub fn keep<'a>(&mut self, old: &Path, files: impl Iterator<Item = &'a Path>) -> Result<()> {
        self.archives.keep(old, files)
    }

    /// Make a new map from a stock one. `like` is the word in that one's
    /// paths, such as `mp_ridge`, and `name` takes its place.
    pub fn map(&mut self, archive: &Archive, like: &str, name: &str, changes: MapChanges) -> Result<()> {
        let mut rename = Rename::new(like, name)?;
        let file = format!("{}.toc", like.to_ascii_lowercase());
        let path = archive.tables().into_iter().find(|p| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(&file)));
        let path = path.ok_or_else(|| Error::new(format!("the game has no map {like}")))?;
        let raw = std::fs::read(&path)?;
        let signature = bytes::slice(&raw, 0, SIGNATURE_SIZE)?.to_vec();
        let table = Toc::parse(raw)?;
        let read = |place| archive.read(place);
        for row in &table.bundles {
            rename.keep_hashed(&table.bundle(archive, row)?.items, &read)?;
        }
        check_bundles(&changes, &rename, &table)?;
        let (mut added, mut loose) = self.add_new(changes.added, &rename)?;
        let (ids, data): (Vec<Guid>, Vec<Data>) = changes.loose.into_iter().unzip();
        let stored = self.archives.add_all(&data.iter().collect::<Vec<_>>())?;
        loose.extend(ids.into_iter().zip(stored.iter().map(|stored| stored.place)));

        let mut chunks = table.chunks()?;
        let mut parts = Vec::new();
        for row in &table.bundles {
            let (list, _, places) = table.bundle_parts(archive, row)?;
            parts.push((row.name.clone(), Placed::parse(&list, places)?));
        }
        if let Some(only) = &changes.only {
            parts = only_wanted(parts, only)?;
            chunks.retain(|(guid, _)| only.chunks.contains(guid));
        }
        chunks.extend(loose);
        parts.extend(changes.bundles.iter().map(|name| (format!("{PLATFORM}{name}"), Placed::default())));
        let mut bundles = Vec::new();
        for (bundle, placed) in parts {
            let mut add = |data: &[u8]| self.archives.add(data);
            let mut copied = map::copy_bundle(&bundle, placed, &rename, &changes.changed, &read, &mut add)?;
            if let Some(added) = added.remove(&bundle.to_lowercase()) {
                copied.content.add_all(added.iter().map(|(file, stored)| (file, *stored)))?;
            }
            bundles.push(self.place_bundle(copied)?);
        }
        for bundle in [menu::MENU_BUNDLE, menu::LEVELS_BUNDLE, menu::LOADING_BUNDLE] {
            let Some(files) = added.remove(&format!("{PLATFORM}{bundle}")) else { continue };
            self.additions.entry(bundle.to_owned()).or_default().extend(files);
        }
        if let Some(bundle) = added.keys().next() {
            return Err(Error::new(format!("{like} has no bundle {bundle}, and it is not a new one")));
        }
        let art = changes.art.as_deref().map(Art::in_folder);
        self.describe(archive, &rename, name, art.as_ref())?;
        self.edit_menu(archive, MENU_RECORDS, &mut |file| menu::add_record(file, like, name, art.as_ref()))?;
        self.edit_menu(archive, LOADING_SCREENS, &mut |file| menu::add_loading_screen(file, &rename, name, art.as_ref()).map(|_| true))?;
        if let [folder, factions @ ..] = changes.sides.as_slice() {
            for (side, faction) in factions.iter().enumerate() {
                self.edit_menu(archive, teams::MENU_LIST, &mut |file| teams::add_to_menu(file, folder, faction))?;
                self.edit_menu(archive, briefing::VOICE_LIST, &mut |file| briefing::add_voice(file, faction, side))?;
            }
        }
        for (faction, own) in &changes.names {
            self.edit_menu(archive, names::BOT_LIST, &mut |file| names::add_bots(file, faction, own))?;
            self.edit_menu(archive, names::SQUAD_LIST, &mut |file| names::add_squads(file, faction))?;
        }
        let inside = path.strip_prefix(archive.root.join("Data")).map_err(|e| Error::new(e.to_string()))?.with_extension("");
        let like = inside.to_string_lossy().replace('\\', "/");
        let table_name = rename.text(&like);
        self.maps.push(NewMap { like, table: table_name, signature, bundles, chunks });
        Ok(())
    }

    /// Store a map's new files. Returns them by bundle, and the chunks that the
    /// map's table has to have whole.
    fn add_new(&mut self, added: Vec<(String, New, Data)>, rename: &Rename) -> Result<(HashMap<String, Vec<Addition>>, Vec<(Guid, Location)>)> {
        let renamed = added.into_iter().map(|(bundle, file, data)| {
            let (file, data) = rename_new(file, data, rename)?;
            Ok((bundle, file, data))
        });
        let added = renamed.collect::<Result<Vec<_>>>()?;
        let stored = self.archives.add_all(&added.iter().map(|(.., data)| data).collect::<Vec<_>>())?;
        let mut out: HashMap<String, Vec<Addition>> = HashMap::new();
        // two worlds may have the same picture, but the table has it once
        let mut loose: HashMap<Guid, Location> = HashMap::new();
        for ((bundle, file, _), stored) in added.into_iter().zip(stored) {
            if let New::Streamed(guid, ..) = file {
                if loose.insert(guid, stored.place).is_some_and(|known| known != stored.place) {
                    return Err(Error::new(format!("there are two different versions of {file}")));
                }
            }
            out.entry(format!("{PLATFORM}{bundle}")).or_default().push((file, stored));
        }
        Ok((out, loose.into_iter().collect()))
    }

    /// The bundle as its table has it: the list goes in an archive, in front of
    /// what it lists.
    fn place_bundle(&mut self, bundle: Copied) -> Result<PlacedBundle> {
        let list = self.archives.append(&bundle.content.list.to_bytes())?;
        Ok(PlacedBundle { name: bundle.name, places: [vec![list], bundle.content.places()].concat() })
    }

    /// Give a new map descriptions like its stock map's.
    fn describe(&mut self, archive: &Archive, rename: &Rename, map: &str, art: Option<&Art>) -> Result<()> {
        let wanted = format!("{PLATFORM}{}", menu::LEVELS_BUNDLE);
        for path in archive.tables() {
            let table = Toc::open(&path)?;
            let Some(row) = table.bundles.iter().find(|b| b.name.eq_ignore_ascii_case(&wanted)) else { continue };
            let items = table.bundle(archive, row)?.items;
            let own = items.iter().filter(|i| i.resource.is_none() && rename.owns(&i.name));
            let files = own.map(|i| Ok((i.name.clone(), archive.read(i.place)?))).collect::<Result<Vec<_>>>()?;
            if files.is_empty() {
                return Err(Error::new("the stock map has no description"));
            }
            for (name, mut data) in map::copy_files(files, rename)? {
                if name.ends_with(LEVEL_TITLE) {
                    let mut file = Draft::parse(&data)?;
                    menu::set_level_title(&mut file, map, art.is_some())?;
                    data = file.to_bytes();
                }
                if name.ends_with(DESCRIPTION) {
                    let mut file = Draft::parse(&data)?;
                    self.levels.push(file.guid());
                    if let Some(art) = art {
                        menu::set_level_pin(&mut file, art)?;
                        data = file.to_bytes();
                    }
                }
                self.add_file(menu::LEVELS_BUNDLE, New::Ebx(name), &data)?;
            }
            let list = items.iter().find(|i| i.resource.is_none() && i.name == LEVEL_LIST);
            let list = list.ok_or_else(|| Error::new("the game has no list of levels"))?;
            let list = self.with_levels(&archive.read(list.place)?)?;
            return self.file(None, LEVEL_LIST, &list);
        }
        Err(Error::new("the game has no descriptions of levels"))
    }

    /// Change the menu's files with `part` in their names. `change` says
    /// whether it did anything.
    fn edit_menu(&mut self, archive: &Archive, part: &str, change: &mut dyn FnMut(&mut Draft) -> Result<bool>) -> Result<()> {
        let is_wanted = |item: &Item| item.resource.is_none() && item.name.contains(part);
        for path in archive.tables().into_iter().filter(|p| MENU_TABLES.iter().any(|name| p.ends_with(name))) {
            let table = Toc::open(&path)?;
            let mut items = Vec::new();
            for row in &table.bundles {
                items.extend(table.bundle(archive, row)?.items.into_iter().filter(is_wanted));
            }
            if items.is_empty() {
                continue;
            }
            items.dedup_by(|a, b| a.name == b.name);
            for item in items {
                let mut file = match self.menu.remove(&item.name) {
                    Some(file) => file,
                    None => Draft::parse(&archive.read(item.place)?)?,
                };
                if change(&mut file)? {
                    self.file(None, &item.name, &file.to_bytes())?;
                }
                self.menu.insert(item.name, file);
            }
            return Ok(());
        }
        Err(Error::new(format!("the game has no menu files like {part}")))
    }

    /// The list of levels with all of ours in, each at its place.
    fn with_levels(&self, stock: &[u8]) -> Result<Vec<u8>> {
        let mut file = Draft::parse(stock)?;
        let field = file.at(0)? + LEVELS_AT;
        for id in &self.levels {
            let (start, count) = file.list(field)?;
            let mut before = 0;
            while before < count && file.read(start + before * id.len(), id.len())? < id.as_slice() {
                before += 1;
            }
            let row = file.grow_at(field, before, 1, id.len())?;
            file.put(row, id)?;
        }
        Ok(file.to_bytes())
    }

    /// Write the new maps' tables, and the list of all tables with them in.
    fn write_maps(&self, archive: &Archive) -> Result<Vec<PathBuf>> {
        if self.maps.is_empty() {
            return Ok(Vec::new());
        }
        let mut layout = Layout::parse(&std::fs::read(archive.root.join(LAYOUT))?)?;
        let mut written = vec![PathBuf::from(LAYOUT)];
        for map in &self.maps {
            layout.add_table(&map.like, &map.table)?;
            let path = PathBuf::from(format!("Data/{}.toc", map.table));
            save(&self.target.join(&path), &table::build(&map.signature, &map.bundles, &map.chunks)?)?;
            written.push(path);
        }
        save(&self.target.join(LAYOUT), &layout.to_bytes())?;
        Ok(written)
    }

    pub fn chunk(&mut self, guid: Guid, data: &[u8]) -> Result<()> {
        let stored = self.archives.add(data)?;
        self.chunks.insert(guid, stored);
        Ok(())
    }

    pub fn file(&mut self, resource: Option<u32>, name: &str, data: &[u8]) -> Result<()> {
        let stored = self.archives.add(data)?;
        self.files.insert((resource, name.to_owned()), stored);
        Ok(())
    }

    /// Put a new file in a bundle, whose name has no platform in front.
    pub fn add_file(&mut self, bundle: &str, file: New, data: &[u8]) -> Result<()> {
        if matches!(file, New::Streamed(..)) {
            return Err(Error::new("only a new map can have streamed chunks of its own"));
        }
        let stored = self.archives.add(data)?;
        self.additions.entry(bundle.to_lowercase()).or_default().push((file, stored));
        Ok(())
    }

    /// Write all that is left; returns the tables that changed.
    pub fn write(mut self, archive: &Archive) -> Result<Vec<PathBuf>> {
        let changes = archive
            .tables()
            .into_par_iter()
            .map(|path| self.changes(archive, path))
            .collect::<Result<Vec<_>>>()?;
        let mut changes: Vec<Changes> = changes.into_iter().filter(|c| !c.is_empty()).collect();
        if changes.is_empty() && self.maps.is_empty() {
            return Err(Error::new("no table names any of these files"));
        }
        // a bundle whose files changed size needs a new list, kept as it is
        for bundle in changes.iter_mut().flat_map(|c| &mut c.bundles) {
            if let Some(list) = bundle.new_list.take() {
                bundle.list_place = self.archives.append(&list)?;
            }
        }
        let mut written = self.write_maps(archive)?;
        for change in changes {
            let inside = change.path.strip_prefix(&archive.root).map_err(|e| Error::new(e.to_string()))?.to_owned();
            save(&self.target.join(&inside), &change.apply()?)?;
            written.push(inside);
        }
        self.archives.finish(archive)?;
        Ok(written)
    }

    /// What has to change in one table.
    fn changes(&self, archive: &Archive, path: PathBuf) -> Result<Changes> {
        let table = Toc::open(&path)?;
        let ours = |(guid, row)| self.chunks.get(&guid).map(|stored| (row, stored.place));
        let chunks = table.chunk_rows()?.into_iter().filter_map(ours).collect();
        let mut bundles = Vec::new();
        for (number, row) in table.bundles.iter().enumerate() {
            let (mut list, list_place, mut places) = table.bundle_parts(archive, row)?;
            let bundle = Bundle::parse(&list, &places)?;
            let mut resized = Vec::new();
            let additions = row.name.to_lowercase();
            let additions = additions.strip_prefix(PLATFORM).and_then(|name| self.additions.get(name));
            if !self.repoint(&bundle, &mut places, &mut resized)? && additions.is_none() {
                continue;
            }
            for &(at, size) in &resized {
                list[at..at + 4].copy_from_slice(&size.to_le_bytes());
            }
            if let Some(additions) = additions {
                let mut placed = Placed::parse(&list, places)?;
                placed.add_all(additions.iter().map(|(file, stored)| (file, *stored)))?;
                (list, places) = (placed.list.to_bytes(), placed.places());
            }
            let list_place = list_place.ok_or_else(|| Error::new(format!("{} has its list in the table", row.name)))?;
            let new_list = (!resized.is_empty() || additions.is_some()).then_some(list);
            bundles.push(BundleChange { row: table.bundle_row(number), new_list, list_place, places });
        }
        Ok(Changes { path, chunks, bundles })
    }

    /// Point the bundle's places at our files, and note each size that is
    /// different: where the list writes it, and what it is now.
    fn repoint(&self, bundle: &Bundle, places: &mut [Location], resized: &mut Vec<(usize, u32)>) -> Result<bool> {
        let mut is_changed = false;
        for (item, place) in bundle.items.iter().zip(places.iter_mut()) {
            let Some(new) = self.files.get(&(item.resource, item.name.clone())) else { continue };
            if new.size != item.size {
                resized.push((item.size_at, new.size));
            }
            *place = new.place;
            is_changed = true;
        }
        for (chunk, place) in bundle.chunks.iter().zip(places[bundle.items.len()..].iter_mut()) {
            let Some(new) = self.chunks.get(&chunk.guid) else { continue };
            is_changed = true;
            if chunk.start == 0 {
                if new.size != chunk.size {
                    resized.push((chunk.size_at, new.size));
                }
                *place = new.place;
                continue;
            }
            // the bundle keeps just the low detail end of this chunk
            if chunk.start.checked_add(chunk.size) != Some(new.size) {
                return Err(Error::new("a chunk that is loaded in parts must keep its size"));
            }
            *place = new.tail(chunk.start)?;
        }
        Ok(is_changed)
    }
}

/// New bundles have to be the map's own, and to have the world that they are
/// for. The game asks for a bundle by the name that its world is placed by.
fn check_bundles(changes: &MapChanges, rename: &Rename, table: &Toc) -> Result<()> {
    let known: HashSet<String> = table.bundles.iter().map(|row| row.name.to_lowercase()).collect();
    let mut worlds: Vec<(&str, Vec<u8>)> = Vec::new();
    for (bundle, file, data) in &changes.added {
        // a soldier's bundle is named by its character instead
        match file {
            New::Ebx(name) if name == bundle && changes.bundles.contains(bundle) => worlds.push((bundle, data.load()?.to_ascii_lowercase())),
            New::Ebx(name) if rename.owns(name) && !changes.bundles.contains(bundle) => worlds.push((name, data.load()?.to_ascii_lowercase())),
            _ => {}
        }
    }
    let changed = changes.changed.iter().filter(|((kind, _), _)| kind.is_none());
    worlds.extend(changed.map(|((_, name), data)| (name.as_str(), data.to_ascii_lowercase())));
    let names = |data: &[u8], bundle: &str| data.windows(bundle.len()).any(|text| text == bundle.as_bytes());
    for bundle in &changes.bundles {
        if !rename.owns(bundle) || known.contains(&format!("{PLATFORM}{bundle}")) {
            return Err(Error::new(format!("{bundle} cannot be a new bundle of this map")));
        }
        if !worlds.iter().any(|(name, _)| name == bundle) {
            return Err(Error::new(format!("the new bundle {bundle} has no world of its name")));
        }
        if !worlds.iter().any(|(name, data)| name != bundle && names(data, bundle)) {
            return Err(Error::new(format!("no world of the map places the new one {bundle}")));
        }
    }
    Ok(())
}

/// A new file by the new map's name, where it goes by the stock map's.
fn rename_new(file: New, data: Data, rename: &Rename) -> Result<(New, Data)> {
    match file {
        New::Ebx(name) if rename.owns(&name) => {
            let mut data = data.load()?.into_owned();
            rename.apply(&mut data);
            Ok((New::Ebx(rename.text(&name)), Data::Bytes(data)))
        }
        New::Resource(name, resource) if rename.owns(&name) => {
            // the game finds these by a hash, which others have already
            if [kinds::MESH, kinds::TEXTURE].contains(&kinds::name(Some(resource.kind)).as_str()) {
                return Err(Error::new(format!("{name} has to be outside of the map's folder")));
            }
            Ok((New::Resource(rename.text(&name), resource), data))
        }
        file => Ok((file, data)),
    }
}

/// The bundles that are wanted, with just what is wanted in them.
fn only_wanted(all: Vec<(String, Placed)>, wanted: &Wanted) -> Result<Vec<(String, Placed)>> {
    let mut found = Wanted::default();
    let mut out = Vec::new();
    for (name, placed) in all {
        let short = name.rsplit('/').next().unwrap_or(&name).to_owned();
        if !wanted.bundles.contains(&short) {
            continue;
        }
        let (mut kept, mut here) = (Placed::default(), Wanted::default());
        kept.take(&placed, wanted, &mut here)?;
        found.files.extend(here.files);
        found.bundles.insert(short);
        out.push((name, kept));
    }
    if let Some(name) = wanted.bundles.difference(&found.bundles).next() {
        return Err(Error::new(format!("the map has no bundle {name}")));
    }
    match wanted.files.difference(&found.files).next() {
        Some((_, name)) => Err(Error::new(format!("no bundle has {name}"))),
        None => Ok(out),
    }
}

/// A bundle as a table has it: its name with the platform in front, and the
/// places of its list and of all that this lists.
pub struct PlacedBundle {
    pub name: String,
    pub places: Vec<Location>,
}

struct BundleChange {
    /// Where the table describes the bundle.
    row: usize,
    new_list: Option<Vec<u8>>,
    list_place: Location,
    places: Vec<Location>,
}

struct Changes {
    path: PathBuf,
    /// Where the table places a chunk, and its new place.
    chunks: Vec<(usize, Location)>,
    bundles: Vec<BundleChange>,
}

impl Changes {
    fn is_empty(&self) -> bool {
        self.chunks.is_empty() && self.bundles.is_empty()
    }

    /// The whole table with everything changed.
    fn apply(&self) -> Result<Vec<u8>> {
        let mut raw = std::fs::read(&self.path)?;
        for (row, place) in &self.chunks {
            put(&mut raw, SIGNATURE_SIZE + row, &[place.cas, place.offset, place.size]);
        }
        for bundle in &self.bundles {
            let data = contents(&[&[bundle.list_place], bundle.places.as_slice()].concat());
            let at = (raw.len() - SIGNATURE_SIZE) as u64;
            let entry = SIGNATURE_SIZE + bundle.row;
            put(&mut raw, entry + 4, &[flagged_size(&data)?, (at >> 32) as u32, at as u32]);
            raw.extend(data);
        }
        Ok(raw)
    }
}

/// The size of a bundle's part of the table, as the table writes it.
pub(crate) fn flagged_size(contents: &[u8]) -> Result<u32> {
    let size = u32::try_from(contents.len()).ok().filter(|size| *size < BUNDLE_FLAG);
    Ok(size.ok_or_else(|| Error::new("a bundle has too many files for a table"))? | BUNDLE_FLAG)
}

/// A bundle's part of the table: a header, the places of its list and files,
/// and flags. Every table of the game keeps the list itself in an archive.
pub(crate) fn contents(places: &[Location]) -> Vec<u8> {
    // each place here names its archive, which its flag announces
    let flags_at = (BUNDLE_HEADER + 12 * places.len()) as u32;
    let start = BUNDLE_HEADER as u32;
    let head = [0, 0, flags_at, places.len() as u32, start, start, start, 0];
    let mut out: Vec<u8> = head.iter().flat_map(|w| w.to_be_bytes()).collect();
    out.extend(places.iter().flat_map(|p| [p.cas, p.offset, p.size]).flat_map(u32::to_be_bytes));
    out.extend(std::iter::repeat_n(1u8, places.len()));
    out
}

fn put(raw: &mut [u8], at: usize, words: &[u32]) {
    for (i, word) in words.iter().enumerate() {
        raw[at + 4 * i..at + 4 * i + 4].copy_from_slice(&word.to_be_bytes());
    }
}

/// Tells a texture where its second and third mip start once stored.
pub fn texture_header(raw: &[u8]) -> Result<Vec<u8>> {
    let mut out = raw.to_vec();
    let mips = crate::texture::Texture::parse(raw)?.mips;
    let whole: usize = mips.iter().sum();
    for (word, count) in [(0, 1), (1, 2)] {
        let at: usize = mips.iter().take(count).sum();
        let start = if at < whole { stored_start(at) } else { 0 };
        bytes::slice(&out, 4 * word, 4)?;
        out[4 * word..4 * word + 4].copy_from_slice(&(start as u32).to_le_bytes());
    }
    Ok(out)
}
