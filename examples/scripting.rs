//! Make the "scripting" mod: modes of a stock map get the engine that runs
//! Portal's actions and events, so that match scripts work there too.
//! Usage: scripting MAP MODE..., such as
//! `scripting mp_orbital conquest0 conquestsmall0`.
//!
//! The engine is one blueprint. What it needs that a mode does not load is
//! taken from the map's own Portal modes, without their rules of a round.
//! Vehicles, soldiers and players have parts that tell it about them, which
//! only wake up in modes they know. Flags are put in a wrapper that does.
use std::collections::{HashMap, HashSet};

use bf2042_explorer::{
    archive::{Archive, Bundle, Guid, Location, Toc},
    assemble::{Assembly, Pick},
    bundle_list::{BundleList, Resource},
    bytes,
    common::Key,
    cut::{Cut, BLUEPRINT_AT},
    ebx_new::{Link, NewFile, Row},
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
const MODES: [&str; 2] = ["Conquest", "ConquestSmall"];

/// A flag of Conquest, and Portal's flag that has one inside.
const FLAG: &str = "gmo_conquest_objective_capture";
const WRAPPER: &str = "mica/gamemodes/modbuilder/logic/modbuilder_objectives_capturepoint";
/// The wrapper's input that says which flag it is, as one of a list of names.
const WHICH_FLAG: u32 = 0xdab7_45c0;
const FLAG_NAMES: &str = "mica/modbuilder/library/enums/modbuilder_enum_capturepoints";
const LETTERS: [char; 7] = ['A', 'B', 'C', 'D', 'E', 'F', 'G'];
/// The ids of the fields that have those names.
const OUR_FIELDS: u32 = 0x5651_0000;
/// For the server alone.
const FOR_SERVER: u32 = 0x13;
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
/// Where a file lists the wires between its objects, and a row of it.
const WIRES_AT: usize = 40;
const WIRE_SIZE: usize = 32;
const WIRE_FLAGS_AT: usize = 2 * POINTER_SIZE;
/// Where the fields of a file's interface are, and a row of them.
const FIELDS_AT: usize = 24;
const FIELD_SIZE: usize = 56;
const FIELD_VALUE_AT: usize = 24;
const FIELD_ID_AT: usize = 52;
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
    let [map, modes @ ..] = args.as_slice() else { return Err(Error::new("usage: scripting MAP MODE...")) };
    let store = Store::open(&|_| {})?;
    let path = store.archive.tables().into_iter().find(|path| path.file_stem().is_some_and(|name| name.eq_ignore_ascii_case(map)));
    let table = Toc::open(&path.ok_or_else(|| Error::new(format!("the game has no map {map}")))?)?;
    let output = Writer::new(&store, &format!("scripting-{map}"));
    output.clear()?;
    for mode in modes {
        give(&store, &table, &output, map, mode)?;
    }
    wake(&store, &output)
}

/// Give one mode the engine.
fn give(store: &Store, table: &Toc, output: &Writer, map: &str, mode: &str) -> Result<()> {
    let here = loaded(&store.archive, table, &[map, SHARED, mode])?;
    let there = loaded(&store.archive, table, &SOURCES)?;
    let bundle = table.bundles.iter().map(|row| row.name.to_lowercase()).find(|name| name.ends_with(&format!("/{mode}")));
    let bundle = bundle.ok_or_else(|| Error::new(format!("{map} has no mode {mode}")))?;
    let bundle = bundle.strip_prefix(PLATFORM).unwrap_or(&bundle).to_owned();

    let mut changed = trimmed(store)?;
    let mut layer = open(store, &format!("{bundle}_global"))?;
    place(store, &mut layer)?;
    let flags = wrap_flags(store, output, &bundle, &mut layer, &mut changed)?;
    output.file(&format!("{bundle}_global"), kinds::EBX, &layer.to_bytes())?;

    let read = |key: &Key| match changed.get(&key.1).filter(|_| key.0.is_none()) {
        Some(data) => Ok(data.clone()),
        None => read(store, key),
    };
    let needed = needed(&here, &there, &read)?;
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
    let registered = register(store, output, &bundle, &ids)?;
    println!("{bundle}: {} files, {} chunks, {registered} on the network, {flags} flags", needed.len(), chunks.len());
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

    let mut seen = HashSet::from([ROOT, WRAPPER]);
    let mut waiting = vec![ROOT, WRAPPER];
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

/// How other files name a file's main object.
fn main_object(store: &Store, name: &str) -> Result<(Guid, Guid)> {
    let file = open(store, name)?;
    Ok((file.guid(), file.object_guid(0).ok_or_else(|| Error::new(format!("{name} has no id")))?))
}

/// Place the engine in a layer of the mode, like another blueprint there.
fn place(store: &Store, file: &mut Draft) -> Result<()> {
    let core = main_object(store, ROOT)?;
    let is_like = |file: &Draft, object: usize| file.kind(object).is_some_and(|kind| kind.name == PLACES) && file.object_guid(object).is_some();
    let like = (0..file.len()).find(|&object| is_like(file, object)).ok_or_else(|| Error::new("the mode's layer places nothing"))?;
    let new = file.copy(like, OUR_OBJECT)?;
    let at = file.at(new)?;
    file.put(at + NUMBER_AT, &OUR_NUMBER.to_le_bytes())?;
    file.put_transform(at + TRANSFORM_AT, glam::Mat3::IDENTITY, glam::Vec3::ZERO)?;
    file.import(at + BLUEPRINT_AT, core.0, core.1)?;
    let row = file.grow(file.at(0)? + OBJECTS_AT, 1, POINTER_SIZE)?;
    file.point(row, file.at(new)?)
}

/// A number that a wire has behind its two ends.
fn number(file: &Draft, at: usize) -> Result<u32> {
    bytes::u32_le(file.read(at, 4)?, 0)
}

fn rows_of(file: &Draft, field: usize, size: usize) -> Result<Vec<usize>> {
    let (start, count) = file.list(field)?;
    Ok((0..count).map(|row| start + row * size).collect())
}

fn interface(file: &Draft) -> Result<usize> {
    let found = (0..file.len()).find(|&object| file.kind(object).is_some_and(|kind| kind.name == INTERFACE));
    found.ok_or_else(|| Error::new("a file has no interface"))
}

fn fields_of(file: &Draft) -> Result<Vec<usize>> {
    rows_of(file, file.at(interface(file)?)? + FIELDS_AT, FIELD_SIZE)
}

/// The same file with more fields in its interface. Their values have a type
/// each, which only a file that is written anew can get.
fn with_fields(from: &Draft, more: Vec<Row>) -> Result<Vec<u8>> {
    let picks: Vec<Pick> = (0..from.len()).map(|object| Pick { from, object, guid: from.object_guid(object) }).collect();
    let mut file = NewFile::new(from.guid());
    let mut assembly = Assembly::default();
    assembly.add_all(&mut file, 0, &picks)?;
    let number = interface(from)?;
    let Some(Link::Rows(list, mut fields)) = assembly.link_at(from, from.at(number)? + FIELDS_AT)? else {
        return Err(Error::new("the mode has no settings"));
    };
    fields.extend(more);
    file.link(number, FIELDS_AT, Link::Rows(list, fields));
    file.to_bytes()
}

/// Add a wire, and return its row. Its ends are still to be set.
fn add_wire(file: &mut Draft, flags: u32, to: u32, from: u32) -> Result<usize> {
    let row = file.grow(file.at(0)? + WIRES_AT, 1, WIRE_SIZE)?;
    file.put(row + WIRE_FLAGS_AT, bytemuck::bytes_of(&[flags, to, from, 0]))?;
    Ok(row)
}

/// Put Portal's wrapper around each flag of the layer. It passes on all that
/// the mode tells its flags, and gets their numbers. Returns how many there are.
fn wrap_flags(store: &Store, output: &Writer, bundle: &str, layer: &mut Draft, changed: &mut HashMap<String, Vec<u8>>) -> Result<usize> {
    let flags: Vec<usize> = (0..layer.len()).filter(|&object| placed(store, layer, object) == Some(FLAG)).collect();
    if flags.is_empty() {
        return Ok(0);
    }
    let wrapper = main_object(store, WRAPPER)?;
    let mut world = open(store, bundle)?;
    let mut ids = Vec::new();
    for object in flags {
        layer.import(layer.at(object)? + BLUEPRINT_AT, wrapper.0, wrapper.1)?;
        ids.push((layer.guid(), layer.object_guid(object).ok_or_else(|| Error::new("a flag has no id"))?));
    }
    // every input that the mode sets, with the flags of the wire
    let mut inputs: HashMap<u32, u32> = HashMap::new();
    for row in rows_of(&world, world.at(0)? + WIRES_AT, WIRE_SIZE)? {
        if world.imported(row + TO_AT).is_some_and(|to| ids.contains(&to)) {
            inputs.insert(number(&world, row + TO_EVENT_AT)?, number(&world, row + WIRE_FLAGS_AT)?);
        }
    }
    changed.insert(WRAPPER.to_owned(), pass_on(store, inputs)?);

    let like = named_field(store, bundle)?;
    let names = flag_names(store)?;
    if ids.len() > names.len() {
        return Err(Error::new(format!("{bundle} has more flags than there are letters")));
    }
    let mut fields = Vec::new();
    for (which, flag) in ids.iter().enumerate() {
        let id = OUR_FIELDS + which as u32;
        fields.push(with_name(&like, id, names[which])?);
        let wire = add_wire(&mut world, FOR_SERVER, WHICH_FLAG, id)?;
        let from = world.at(interface(&world)?)?;
        world.point(wire, from)?;
        world.import(wire + TO_AT, flag.0, flag.1)?;
    }
    output.file(bundle, kinds::EBX, &with_fields(&world, fields)?)?;
    Ok(ids.len())
}

/// The wrapper, with a way to the flag inside for each of these inputs.
fn pass_on(store: &Store, inputs: HashMap<u32, u32>) -> Result<Vec<u8>> {
    let mut file = open(store, WRAPPER)?;
    let flag = (0..file.len()).find(|&object| placed(store, &file, object) == Some(FLAG)).ok_or_else(|| Error::new("the wrapper has no flag"))?;
    let fields = fields_of(&file)?;
    let known: Vec<u32> = fields.iter().map(|row| number(&file, row + FIELD_ID_AT)).collect::<Result<_>>()?;
    let plain = fields.iter().find(|row| file.target(**row + FIELD_VALUE_AT).is_none()).ok_or_else(|| Error::new("the wrapper has no plain input"))?;
    let plain = file.read(*plain, FIELD_SIZE)?.to_vec();
    for (id, flags) in inputs.into_iter().filter(|(id, _)| !known.contains(id)) {
        let field = file.grow(file.at(interface(&file)?)? + FIELDS_AT, 1, FIELD_SIZE)?;
        file.put(field, &plain)?;
        file.put(field + FIELD_ID_AT, &id.to_le_bytes())?;
        let wire = add_wire(&mut file, flags, id, id)?;
        file.point(wire, file.at(interface(&file)?)?)?;
        file.point(wire + TO_AT, file.at(flag)?)?;
    }
    Ok(file.to_bytes())
}

/// The first flag of each letter, such as A1, as other files name them.
fn flag_names(store: &Store) -> Result<Vec<(Guid, Guid)>> {
    let file = open(store, FLAG_NAMES)?;
    LETTERS.iter().map(|letter| {
        let name = format!("{letter}1");
        let is_it = |object: &usize| {
            let text = file.field(*object, "Name").ok().and_then(|at| file.text(file.target(at)?).ok());
            text.is_some_and(|text| text == name)
        };
        let id = (0..file.len()).find(is_it).and_then(|object| file.object_guid(object));
        Ok((file.guid(), id.ok_or_else(|| Error::new(format!("the game has no flag {name}")))?))
    }).collect()
}

/// A field with the name of a flag, as the map's Portal mode has them.
fn named_field(store: &Store, bundle: &str) -> Result<Row> {
    let level = bundle.rsplit_once('/').map_or("", |(level, _)| level);
    let file = open(store, &format!("{level}/{PORTAL_CONQUEST}"))?;
    let lost = || Error::new("the map's Portal mode does not name its flags");
    let wires = rows_of(&file, file.at(0)? + WIRES_AT, WIRE_SIZE)?;
    let wire = wires.into_iter().find(|row| number(&file, row + TO_EVENT_AT).is_ok_and(|to| to == WHICH_FLAG)).ok_or_else(lost)?;
    let id = number(&file, wire + FROM_EVENT_AT)?.to_le_bytes();
    let Some(Link::Rows(_, fields)) = Assembly::default().link_at(&file, file.at(interface(&file)?)? + FIELDS_AT)? else { return Err(lost()) };
    fields.into_iter().find(|field| field.data[FIELD_ID_AT..][..id.len()] == id).ok_or_else(lost)
}

fn with_name(like: &Row, id: u32, name: (Guid, Guid)) -> Result<Row> {
    let mut field = like.clone();
    field.data[FIELD_ID_AT..][..size_of::<u32>()].copy_from_slice(&id.to_le_bytes());
    for (at, link) in &mut field.links {
        let (&mut FIELD_VALUE_AT, Link::Boxed(boxed)) = (at, link) else { continue };
        let [(_, value @ Link::Import(..))] = boxed.value.links.as_mut_slice() else { continue };
        *value = Link::Import(name.0, name.1);
        return Ok(field);
    }
    Err(Error::new("the name of a flag is stored another way"))
}

/// Put these modes on the lists of those that wake up what tells the engine
/// about vehicles, soldiers and players.
fn wake(store: &Store, output: &Writer) -> Result<()> {
    for name in SLEEPING {
        let mut file = open(store, name)?;
        let lists: Vec<usize> = (0..file.len()).filter(|&object| file.kind(object).is_some_and(|kind| kind.name == SWITCH)).collect();
        for object in lists {
            let rows = rows_of(&file, file.field(object, "Settings")?, POINTER_SIZE)?;
            let is_portal = rows.iter().any(|row| file.target(*row).is_some_and(|text| file.text(text).is_ok_and(|text| text == PORTAL_MODE)));
            for mode in MODES.iter().filter(|_| is_portal) {
                let row = file.grow(file.field(object, "Settings")?, 1, POINTER_SIZE)?;
                file.put_row(row, &Row { data: vec![0; POINTER_SIZE], links: vec![(0, Link::Text((*mode).to_owned()))] })?;
            }
        }
        output.file(name, kinds::EBX, &file.to_bytes())?;
    }
    Ok(())
}
