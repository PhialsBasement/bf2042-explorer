//! Portal's engine, which runs its actions and events, for modes that are not
//! Portal's, so that match scripts work there too.
//!
//! The engine is one blueprint. What it needs that a mode does not load is
//! taken from the Portal modes of one map, without their rules of a round.
//! Vehicles, soldiers and players have parts that tell it about them, which
//! only wake up in modes they know. Flags are put in a wrapper that does.
mod flags;

use std::collections::{BTreeSet, HashMap, HashSet};

use rayon::prelude::*;

use crate::archive::{Archive, Bundle, Guid, Location, Toc};
use crate::bundle_list::{BundleList, Resource};
use crate::common::Key;
use crate::cut::{Cut, BLUEPRINT_AT};
use crate::ebx_new::{Link, Row};
use crate::ebx_write::Draft;
use crate::stack::Writer;
use crate::store::Store;
use crate::new_map::{FOLDER as SOURCE_LEVEL, LIKE as SOURCE_MAP, REGISTRY};
use crate::{bytes, kinds, Error, Result};

/// Portal's mode with the engine and what shows its messages.
const ROOT: &str = "mica/gamemodes/modbuilder/ffa/gm_modbuilder_ffa";
/// Which blueprints stay in each file. The others are what every mode has of
/// its own, such as a round, a scoreboard and squad orders.
const KEPT: [(&str, &[&str]); 6] = [
    (ROOT, &["modbuildercore", "ui_modbuilder_ffa"]),
    (SCREENS, &["ui_modbuilder_system"]),
    ("mica/gamemodes/modbuilder/ui/ui_modbuilder_system", &["modbuildercustommessage"]),
    (CORE, &["modbuildercore_logic", "modbuildercore_layout", "gmc_modbuilder_triggersoundatlocation"]),
    ("mica/gamemodes/modbuilder/logic/modbuildercore_layout", &[]),
    (CORE_LOGIC, &[
        "gmc_modbuilder_inputrestriction", "gmc_modbuilder_inputtrigger", "modbuilder_humanplayerproxyhooks",
        "gmc_modbuilder_worldiconmanager", "gmc_modbuilder_triggersound", "gmc_modbuilder_triggervoiceover",
    ]),
];
/// All else in this file is for the screens that are left out too.
const SCREENS: &str = "mica/gamemodes/modbuilder/ui/ui_modbuilder_ffa";
const INTERFACE: &str = "InterfaceDescriptorData";
/// The bundles of a map that have all of the engine. It is the same on all
/// maps, but some have none.
const SOURCES: [&str; 6] = [
    "modbuilder", "modbuildercustom0", "modbuildercustom0_ffa_sl", "modbuildercustom0_tdm_sl", "modbuildercustom1", PORTAL_CONQUEST,
];
const PORTAL_CONQUEST: &str = "modbuildercustom1_ccq_sl";

/// What vehicles, soldiers and players tell the engine, if the mode is one of
/// those in a list of theirs.
const SLEEPING: [&str; 3] = [
    "mica/modbuilder/logic/modbuilder_vehiclelogic", "common/gameplay/soldier/mp_soldier_modbuilder", "mica/modbuilder/logic/modbuilder_bfplayerownerlogic",
];
const SWITCH: &str = "InclusionSettingEntityData";
const PORTAL_MODE: &str = "ModBuilderCustom";

/// What the names of bundles start with, and no file's.
const PLATFORM: &str = "win32/";
const SHARED: &str = "gameplay";
const LAYER: &str = "LayerReferenceObjectData";
const PLACES: &str = "SpatialPrefabReferenceObjectData";

/// Where files have what this changes.
const POINTER_SIZE: usize = 8;
const NUMBER_AT: usize = 24;
const TRANSFORM_AT: usize = 32;
const OBJECTS_AT: usize = 72;
const REGISTRY_ROWS_AT: usize = 32;
/// Where a file lists which event of an object sets off what, and a row of it.
const EVENTS_AT: usize = 64;
const EVENT_SIZE: usize = 32;
const TO_AT: usize = POINTER_SIZE;
const TO_EVENT_AT: usize = 2 * POINTER_SIZE + 4;
const FROM_EVENT_AT: usize = TO_EVENT_AT + 4;
const EVENT_ID_SIZE: usize = 4;
/// Teleporting waits for one of these to find that the place is inside the
/// mode's own outline. Scripts may use the whole map.
const AREA_CHECK: &str = "ObjectAreaQueryEntityData";
const IS_INSIDE: [u8; EVENT_ID_SIZE] = [0x23, 0x42, 0xf0, 0x29];
const CORE: &str = "mica/gamemodes/modbuilder/logic/modbuildercore";
const CORE_LOGIC: &str = "mica/gamemodes/modbuilder/logic/modbuildercore_logic";

/// The low bits of an object's number, which are its own in its layer.
const OUR_NUMBER: u32 = 0x0170_0000;

const OUR_OBJECT: Guid = *b"scripting engine";

/// What a map or some of its modes have.
struct Loaded {
    files: HashMap<Key, Option<Resource>>,
    chunks: HashMap<Guid, Location>,
}

fn read(store: &Store, (kind, name): &Key) -> Result<Vec<u8>> {
    let file = store.find(name, &kinds::name(*kind)).ok_or_else(|| Error::new(format!("the game has no {name}")))?;
    store.read(&store.index.entries[file])
}

fn open(store: &Store, name: &str) -> Result<Draft> {
    Draft::parse(&read(store, &(None, name.to_owned()))?)
}

/// What a mode was given, to tell the maker.
pub struct Given {
    pub bundle: String,
    pub files: usize,
    pub chunks: usize,
    /// How many of its objects the server shares with players.
    pub shared: usize,
    pub flags: usize,
}

/// The files of the engine that a mode does not have.
pub struct Engine {
    files: Vec<(String, Option<Resource>, Vec<u8>)>,
    /// Each with the path of the file it belongs to.
    chunks: Vec<(String, Guid, Vec<u8>)>,
    objects: HashSet<(Guid, Guid)>,
    /// Files of the mode that are other than the game's for it.
    replaced: Vec<(String, Vec<u8>)>,
}

impl Engine {
    /// `changed` is files of the engine and the mode that are to be other than
    /// the game's.
    fn gather(store: &Store, here: &Loaded, changed: &HashMap<String, Vec<u8>>) -> Result<Engine> {
        let there = loaded(&store.archive, &table(store, SOURCE_MAP)?, &SOURCES)?;
        let read = |key: &Key| match changed.get(&key.1).filter(|_| key.0.is_none()) {
            Some(data) => Ok(data.clone()),
            None => read(store, key),
        };
        let mut out = Engine { files: Vec::new(), chunks: Vec::new(), objects: HashSet::new(), replaced: Vec::new() };
        let mut known = HashSet::new();
        for key in needed(here, &there, &read)? {
            let data = read(&key)?;
            for id in data.array_windows().filter(|id| there.chunks.contains_key(*id) && !here.chunks.contains_key(*id)) {
                if known.insert(*id) {
                    out.chunks.push((key.1.clone(), *id, store.archive.read(there.chunks[id])?));
                }
            }
            let resource = there.files[&key];
            if resource.is_none() {
                let file = Draft::parse(&data)?;
                out.objects.extend((0..file.len()).filter_map(|object| Some((file.guid(), file.object_guid(object)?))));
            }
            out.files.push((key.1, resource, data));
        }
        let is_there = |name: &str| here.files.contains_key(&(None, name.to_owned()));
        out.replaced = changed.iter().filter(|(name, _)| is_there(name)).map(|(name, data)| (name.clone(), data.clone())).collect();
        out.replaced.sort();
        Ok(out)
    }

    /// What is in its files, in which others are named.
    pub fn data(&self) -> impl Iterator<Item = &[u8]> {
        self.files.iter().map(|(_, _, data)| data.as_slice())
    }

    pub fn save(&self, output: &Writer, bundle: &str) -> Result<()> {
        for (path, resource, data) in &self.files {
            match resource {
                Some(resource) => output.new_resource(bundle, path, *resource, data)?,
                None => output.new_ebx(bundle, path, data)?,
            }
        }
        self.replaced.iter().try_for_each(|(path, data)| output.file(path, kinds::EBX, data))?;
        self.chunks.iter().try_for_each(|(owner, id, data)| output.new_chunk(bundle, owner, id, data))
    }

    /// Objects that the server shares with players are on a list of their
    /// bundle. Put the engine's on that of the mode, and return how many
    /// there are.
    pub fn register(&self, store: &Store, list: &mut Draft) -> Result<usize> {
        let rows = |file: &Draft| -> Result<Vec<(Guid, Guid)>> {
            let (start, count) = file.list(file.at(0)? + REGISTRY_ROWS_AT)?;
            Ok((0..count).filter_map(|row| file.imported(start + row * POINTER_SIZE)).collect())
        };
        let mut known: HashSet<(Guid, Guid)> = rows(list)?.into_iter().collect();
        let before = known.len();
        for source in SOURCES {
            for object in rows(&open(store, &format!("{SOURCE_LEVEL}/{source}{REGISTRY}"))?)? {
                if self.objects.contains(&object) && known.insert(object) {
                    let row = list.grow(list.at(0)? + REGISTRY_ROWS_AT, 1, POINTER_SIZE)?;
                    list.import(row, object.0, object.1)?;
                }
            }
        }
        Ok(known.len() - before)
    }
}

/// Save a mod that gives modes of one of the game's maps the engine, in place
/// of what `output` had before.
pub fn overlay(store: &Store, map: &str, modes: &[String], output: &Writer) -> Result<Vec<Given>> {
    let table = table(store, map)?;
    let bundles = modes.iter().map(|mode| bundle_of(&table, map, mode)).collect::<Result<Vec<_>>>()?;
    output.clear()?;
    let given = bundles.iter().map(|bundle| give(store, &table, output, map, bundle)).collect::<Result<_>>()?;
    for (path, data) in woken(store)? {
        output.file(path, kinds::EBX, &data)?;
    }
    Ok(given)
}

/// Give a mode of a new map the engine. `world` is the map's file with the
/// mode's rules, which comes back with the engine in it. `like` is the map of
/// the game's that the new one is made from.
pub fn for_new_map(store: &Store, like: &str, mode: &str, world: &[u8]) -> Result<(Engine, Vec<u8>)> {
    let table = table(store, like)?;
    let here = loaded(&store.archive, &table, &[like, SHARED, mode])?;
    let mut changed = trimmed(store)?;
    let mut file = Draft::parse(world)?;
    let flags = flags::wrap(store, &Draft::parse(world)?, std::slice::from_mut(&mut file))?;
    place(store, std::slice::from_mut(&mut file))?;
    let mut world = file.to_bytes();
    if let Some(flags) = flags {
        let joined = flags::join(store, file, &flags)?;
        changed.extend(joined.changed);
        world = joined.world;
    }
    Ok((Engine::gather(store, &here, &changed)?, world))
}

fn table(store: &Store, map: &str) -> Result<Toc> {
    let path = store.archive.tables().into_iter().find(|path| path.file_stem().is_some_and(|name| name.eq_ignore_ascii_case(map)));
    Toc::open(&path.ok_or_else(|| Error::new(format!("the game has no map {map}")))?)
}

/// The path of a mode's bundle, and of its file.
fn bundle_of(table: &Toc, map: &str, mode: &str) -> Result<String> {
    let end = format!("/{}", mode.to_lowercase());
    let found = table.bundles.iter().map(|row| row.name.to_lowercase()).find(|name| name.ends_with(&end));
    let name = found.ok_or_else(|| Error::new(format!("{map} has no mode {mode}")))?;
    Ok(name.strip_prefix(PLATFORM).unwrap_or(&name).to_owned())
}

/// The files that a mode keeps what it places in.
fn layers(store: &Store, world: &Draft) -> Result<Vec<String>> {
    let is_layer = |object: &usize| world.kind(*object).is_some_and(|kind| kind.name == LAYER);
    (0..world.len()).filter(is_layer).filter_map(|object| {
        let (file, _) = world.imported(world.field(object, "Blueprint").ok()?)?;
        Some(Ok(store.index.entries[store.by_guid(&file, kinds::EBX)?].path.clone()))
    }).collect()
}

fn give(store: &Store, table: &Toc, output: &Writer, map: &str, bundle: &str) -> Result<Given> {
    let (_, mode) = bundle.rsplit_once('/').ok_or_else(|| Error::new(format!("{bundle} is in no map")))?;
    let here = loaded(&store.archive, table, &[map, SHARED, mode])?;

    let mut changed = trimmed(store)?;
    let world = open(store, bundle)?;
    let paths = layers(store, &world)?;
    let mut files = paths.iter().map(|path| open(store, path)).collect::<Result<Vec<_>>>()?;
    let flags = flags::wrap(store, &world, &mut files)?;
    place(store, &mut files)?;
    if let Some(flags) = &flags {
        let joined = flags::join(store, world, flags)?;
        changed.extend(joined.changed);
        output.file(bundle, kinds::EBX, &joined.world)?;
    }
    for (path, file) in paths.iter().zip(&files) {
        let data = file.to_bytes();
        if data != read(store, &(None, path.clone()))? {
            output.file(path, kinds::EBX, &data)?;
        }
    }

    let engine = Engine::gather(store, &here, &changed)?;
    engine.save(output, bundle)?;
    let list_path = format!("{bundle}{REGISTRY}");
    let mut list = open(store, &list_path)?;
    let shared = engine.register(store, &mut list)?;
    output.file(&list_path, kinds::EBX, &list.to_bytes())?;
    Ok(Given { bundle: bundle.to_owned(), files: engine.files.len(), chunks: engine.chunks.len(), shared, flags: flags.map_or(0, |flags| flags.all.len()) })
}

/// What some of a map's bundles have, by the last part of their names.
fn loaded(archive: &Archive, table: &Toc, names: &[&str]) -> Result<Loaded> {
    let mut out = Loaded { files: HashMap::new(), chunks: HashMap::new() };
    for row in &table.bundles {
        let name = row.name.rsplit('/').next().unwrap_or(&row.name);
        if !names.iter().any(|wanted| name.eq_ignore_ascii_case(wanted)) {
            continue;
        }
        let list = BundleList::parse(&table.bundle_parts(archive, row)?.0)?;
        let mut resources = list.resources().copied();
        let Bundle { items, chunks, .. } = table.bundle(archive, row)?;
        for item in items {
            let resource = item.resource.and_then(|_| resources.next());
            out.files.entry((item.resource, item.name)).or_insert(resource);
        }
        out.chunks.extend(chunks.into_iter().map(|chunk| (chunk.guid, chunk.place)));
    }
    Ok(out)
}

/// The name of the blueprint that an object places.
fn placed<'a>(store: &'a Store, file: &Draft, object: usize) -> Option<&'a str> {
    let at = file.field(object, "Blueprint").ok()?;
    let used = store.by_guid(&file.imported(at)?.0, kinds::EBX)?;
    Some(store.index.entries[used].name())
}

/// How other files name a file's objects of one kind.
fn objects_of(file: &Draft, kind: &str) -> HashSet<(Guid, Guid)> {
    let is_wanted = |object: &usize| file.kind(*object).is_some_and(|found| found.name == kind);
    (0..file.len()).filter(is_wanted).filter_map(|object| Some((file.guid(), file.object_guid(object)?))).collect()
}

/// Let what asks for a check set off at once what the check would have.
fn pass_by(file: &mut Draft, checks: &HashSet<(Guid, Guid)>) -> Result<()> {
    let (start, count) = file.list(file.at(0)? + EVENTS_AT)?;
    let rows: Vec<usize> = (0..count).map(|row| start + row * EVENT_SIZE).collect();
    for check in checks {
        let asks = |row: &&usize| file.imported(**row + TO_AT) == Some(*check);
        let answers = |row: &&usize| file.imported(**row) == Some(*check) && file.read(**row + FROM_EVENT_AT, EVENT_ID_SIZE).is_ok_and(|event| event == IS_INSIDE);
        let (Some(&ask), Some(&answer)) = (rows.iter().find(asks), rows.iter().find(answers)) else {
            return Err(Error::new("an area check is not asked, or sets off nothing"));
        };
        let next = file.imported(answer + TO_AT).ok_or_else(|| Error::new("an area check sets off something else"))?;
        let event = file.read(answer + TO_EVENT_AT, EVENT_ID_SIZE)?.to_vec();
        file.import(ask + TO_AT, next.0, next.1)?;
        file.put(ask + TO_EVENT_AT, &event)?;
    }
    Ok(())
}

/// The files of `KEPT`, with only that in them.
fn trimmed(store: &Store) -> Result<HashMap<String, Vec<u8>>> {
    let mut cut = Cut::default();
    let mut files = Vec::new();
    let checks = objects_of(&open(store, CORE_LOGIC)?, AREA_CHECK);
    for (name, kept) in KEPT {
        let mut file = open(store, name)?;
        if name == CORE {
            pass_by(&mut file, &checks)?;
        }
        let is_unwanted = |file: &Draft, object: usize| match placed(store, file, object) {
            Some(placed) => !kept.contains(&placed),
            None => file.kind(object).is_some_and(|kind| kind.name == AREA_CHECK || (name == SCREENS && kind.name != INTERFACE)),
        };
        cut.take(&mut file, &is_unwanted)?;
        files.push((name, file));
    }
    files.into_iter().map(|(name, mut file)| {
        cut.disconnect(&mut file)?;
        Ok((name.to_owned(), file.to_bytes()))
    }).collect()
}

/// How other files name a file's main object.
fn main_object(store: &Store, name: &str) -> Result<(Guid, Guid)> {
    let file = open(store, name)?;
    Ok((file.guid(), file.object_guid(0).ok_or_else(|| Error::new(format!("{name} has no id")))?))
}

/// A number that a wire has behind its two ends.
fn number(file: &Draft, at: usize) -> Result<u32> {
    bytes::u32_le(file.read(at, 4)?, 0)
}

fn rows_of(file: &Draft, field: usize, size: usize) -> Result<Vec<usize>> {
    let (start, count) = file.list(field)?;
    Ok((0..count).map(|row| start + row * size).collect())
}

/// The files that the engine leads to and the mode does not have.
fn needed(here: &Loaded, there: &Loaded, read: &(dyn Fn(&Key) -> Result<Vec<u8>> + Sync)) -> Result<Vec<Key>> {
    let all: Vec<&Key> = there.files.keys().filter(|key| key.0.is_none()).collect();
    let named = all.par_iter().map(|key| {
        let file = Draft::parse(&read(key)?)?;
        Ok([Some(file.guid()), file.object_guid(0)].map(|id| id.map(|id| (id, key.1.as_str()))))
    });
    let names: HashMap<Guid, &str> = named.collect::<Result<Vec<_>>>()?.into_iter().flatten().flatten().collect();
    let mut kinds: HashMap<&str, Vec<&Key>> = HashMap::new();
    there.files.keys().for_each(|key| kinds.entry(&key.1).or_default().push(key));

    let mut seen = HashSet::from([ROOT, flags::WRAPPER]);
    let mut waiting = vec![ROOT, flags::WRAPPER];
    let mut out = Vec::new();
    while let Some(name) = waiting.pop() {
        let key = (None, name.to_owned());
        if here.files.contains_key(&key) {
            continue;
        }
        out.extend(kinds[name].iter().filter(|key| !here.files.contains_key(**key)).map(|key| (*key).clone()));
        let data = read(&key)?;
        let leads_to = data.array_windows().filter_map(|id: &Guid| names.get(id).copied());
        waiting.extend(leads_to.filter(|name| seen.insert(name)));
    }
    out.sort();
    Ok(out)
}

/// Place the engine in the file of the mode that places the most, like another
/// blueprint there.
fn place(store: &Store, files: &mut [Draft]) -> Result<()> {
    let core = main_object(store, ROOT)?;
    let likes = |file: &Draft| -> Vec<usize> {
        let is_like = |object: &usize| file.kind(*object).is_some_and(|kind| kind.name == PLACES) && file.object_guid(*object).is_some();
        (0..file.len()).filter(is_like).collect()
    };
    let nothing = || Error::new("the mode places nothing");
    let file = files.iter_mut().max_by_key(|file| likes(file).len()).ok_or_else(nothing)?;
    let like = *likes(file).first().ok_or_else(nothing)?;
    let new = file.copy(like, OUR_OBJECT)?;
    let at = file.at(new)?;
    file.put(at + NUMBER_AT, &OUR_NUMBER.to_le_bytes())?;
    file.put_transform(at + TRANSFORM_AT, glam::Mat3::IDENTITY, glam::Vec3::ZERO)?;
    file.import(at + BLUEPRINT_AT, core.0, core.1)?;
    let row = file.grow(file.at(0)? + OBJECTS_AT, 1, POINTER_SIZE)?;
    file.point(row, file.at(new)?)
}

/// The modes of all maps but Portal's, as the game writes them, such as
/// `ConquestSmall0`, and without the number. Each map has a file that picks among its own.
fn all_modes(store: &Store) -> Result<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    for path in store.archive.tables() {
        let table = Toc::open(&path)?;
        let names: Vec<String> = table.bundles.iter().map(|row| row.name.to_lowercase()).collect();
        let Some(picks) = names.iter().find_map(|name| name.strip_prefix(PLATFORM)?.strip_suffix("/gameplay")) else { continue };
        let Ok(file) = read(store, &(None, format!("{picks}/gameplay"))) else { continue };
        let own = format!("{PLATFORM}{picks}/");
        for mode in names.iter().filter_map(|name| name.strip_prefix(&own)) {
            if mode.starts_with(SOURCES[0]) || !mode.ends_with(|end: char| end.is_ascii_digit()) {
                continue;
            }
            let found = file.windows(mode.len()).find(|text| text.eq_ignore_ascii_case(mode.as_bytes()) && text[0].is_ascii_uppercase());
            let Some(name) = found.map(|text| String::from_utf8_lossy(text).into_owned()) else { continue };
            out.insert(name.trim_end_matches(|end: char| end.is_ascii_digit()).to_owned());
            out.insert(name);
        }
    }
    Ok(out)
}

/// What tells the engine about vehicles, soldiers and players, with all modes
/// on the lists of those that wake it up.
pub fn woken(store: &Store) -> Result<Vec<(&'static str, Vec<u8>)>> {
    let modes = all_modes(store)?;
    SLEEPING.into_iter().map(|name| {
        let mut file = open(store, name)?;
        let lists: Vec<usize> = (0..file.len()).filter(|&object| file.kind(object).is_some_and(|kind| kind.name == SWITCH)).collect();
        for object in lists {
            let rows = rows_of(&file, file.field(object, "Settings")?, POINTER_SIZE)?;
            let is_portal = rows.iter().any(|row| file.target(*row).is_some_and(|text| file.text(text).is_ok_and(|text| text == PORTAL_MODE)));
            for mode in modes.iter().filter(|_| is_portal) {
                let row = file.grow(file.field(object, "Settings")?, 1, POINTER_SIZE)?;
                file.put_row(row, &Row { data: vec![0; POINTER_SIZE], links: vec![(0, Link::Text(mode.clone()))] })?;
            }
        }
        Ok((name, file.to_bytes()))
    }).collect()
}
