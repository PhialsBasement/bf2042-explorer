//! Make the "scripting" mod: a stock map's mode gets the engine that runs
//! Portal's actions and events, so that match scripts work there too.
//! Usage: scripting MAP MODE, such as `scripting mp_orbital conquest0`.
//!
//! The engine is one blueprint. What it needs that the mode does not load is
//! taken from the map's own Portal modes, without their rules of a round.
use std::collections::{HashMap, HashSet};

use bf2042_explorer::{
    archive::{Archive, Bundle, Guid, Location, Toc},
    bundle_list::{BundleList, Resource},
    common::Key,
    cut::{Cut, BLUEPRINT_AT},
    ebx_write::Draft,
    kinds,
    stack::Writer,
    store::Store,
    Error, Result,
};
use rayon::prelude::*;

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
/// The bundles of a map that have all of the engine.
const SOURCES: [&str; 4] = ["modbuilder", "modbuildercustom0", "modbuildercustom0_ffa_sl", "modbuildercustom0_tdm_sl"];
/// What the names of bundles start with, and no file's.
const PLATFORM: &str = "win32/";
const SHARED: &str = "gameplay";
const REGISTRY: &str = "_networkregistry_win32";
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

struct Loaded {
    files: HashMap<Key, Option<Resource>>,
    chunks: HashMap<Guid, Location>,
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [map, mode] = args.as_slice() else { return Err(Error::new("usage: scripting MAP MODE")) };
    let store = Store::open(&|_| {})?;
    let path = store.archive.tables().into_iter().find(|path| path.file_stem().is_some_and(|name| name.eq_ignore_ascii_case(map)));
    let table = Toc::open(&path.ok_or_else(|| Error::new(format!("the game has no map {map}")))?)?;
    let here = loaded(&store.archive, &table, &[map, SHARED, mode])?;
    let there = loaded(&store.archive, &table, &SOURCES)?;
    let bundle = table.bundles.iter().map(|row| row.name.to_lowercase()).find(|name| name.ends_with(&format!("/{mode}")));
    let bundle = bundle.ok_or_else(|| Error::new(format!("{map} has no mode {mode}")))?;
    let bundle = bundle.strip_prefix(PLATFORM).unwrap_or(&bundle).to_owned();

    let changed = trimmed(&store)?;
    let read = |key: &Key| match changed.get(&key.1).filter(|_| key.0.is_none()) {
        Some(data) => Ok(data.clone()),
        None => read(&store, key),
    };
    let needed = needed(&here, &there, &read)?;

    let output = Writer::new(&store, &format!("scripting-{map}-{mode}"));
    output.clear()?;
    let mut ids = HashSet::new();
    let mut chunks = HashSet::new();
    for key in &needed {
        let data = read(key)?;
        for id in data.array_windows().filter(|id| there.chunks.contains_key(*id) && !here.chunks.contains_key(*id)) {
            if chunks.insert(*id) {
                output.new_chunk(&bundle, &key.1, id, &store.archive.read(there.chunks[id])?)?;
            }
        }
        match there.files[key] {
            Some(resource) => output.new_resource(&bundle, &key.1, resource, &data)?,
            None => {
                let file = Draft::parse(&data)?;
                ids.extend((0..file.len()).filter_map(|object| Some((file.guid(), file.object_guid(object)?))));
                output.new_ebx(&bundle, &key.1, &data)?;
            }
        }
    }
    let registered = register(&store, &output, &bundle, &ids)?;
    place(&store, &output, &format!("{bundle}_global"))?;
    println!("{}: {} files, {} chunks, {registered} on the network", bundle, needed.len(), chunks.len());
    Ok(())
}

fn read(store: &Store, (kind, name): &Key) -> Result<Vec<u8>> {
    let file = store.find(name, &kinds::name(*kind)).ok_or_else(|| Error::new(format!("the game has no {name}")))?;
    store.read(&store.index.entries[file])
}

fn open(store: &Store, name: &str) -> Result<Draft> {
    Draft::parse(&read(store, &(None, name.to_owned()))?)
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

    let mut seen = HashSet::from([ROOT]);
    let mut waiting = vec![ROOT];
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

/// Objects that the server shares with players are on a list of their bundle.
/// Put those of the new files on the mode's.
fn register(store: &Store, output: &Writer, bundle: &str, ours: &HashSet<(Guid, Guid)>) -> Result<usize> {
    let level = bundle.rsplit_once('/').map_or("", |(level, _)| level);
    let path = format!("{bundle}{REGISTRY}");
    let mut list = open(store, &path)?;
    let rows = |file: &Draft| -> Result<Vec<(Guid, Guid)>> {
        let (start, count) = file.list(file.at(0)? + REGISTRY_ROWS_AT)?;
        Ok((0..count).filter_map(|row| file.imported(start + row * POINTER_SIZE)).collect())
    };
    let mut known: HashSet<(Guid, Guid)> = rows(&list)?.into_iter().collect();
    let before = known.len();
    for source in SOURCES {
        for object in rows(&open(store, &format!("{level}/{source}{REGISTRY}"))?)? {
            if ours.contains(&object) && known.insert(object) {
                let row = list.grow(list.at(0)? + REGISTRY_ROWS_AT, 1, POINTER_SIZE)?;
                list.import(row, object.0, object.1)?;
            }
        }
    }
    output.file(&path, kinds::EBX, &list.to_bytes())?;
    Ok(known.len() - before)
}

/// Place the engine in a layer of the mode, like another blueprint there.
fn place(store: &Store, output: &Writer, layer: &str) -> Result<()> {
    let core = open(store, ROOT)?;
    let core = (core.guid(), core.object_guid(0).ok_or_else(|| Error::new("the engine's blueprint has no id"))?);
    let mut file = open(store, layer)?;
    let is_like = |file: &Draft, object: usize| file.kind(object).is_some_and(|kind| kind.name == PLACES) && file.object_guid(object).is_some();
    let like = (0..file.len()).find(|&object| is_like(&file, object)).ok_or_else(|| Error::new(format!("{layer} places nothing")))?;
    let new = file.copy(like, OUR_OBJECT)?;
    let at = file.at(new)?;
    file.put(at + NUMBER_AT, &OUR_NUMBER.to_le_bytes())?;
    file.put_transform(at + TRANSFORM_AT, glam::Mat3::IDENTITY, glam::Vec3::ZERO)?;
    file.import(at + BLUEPRINT_AT, core.0, core.1)?;
    let row = file.grow(file.at(0)? + OBJECTS_AT, 1, POINTER_SIZE)?;
    file.point(row, file.at(new)?)?;
    output.file(layer, kinds::EBX, &file.to_bytes())
}
