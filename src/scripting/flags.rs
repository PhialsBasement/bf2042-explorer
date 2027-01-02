//! The flags of a mode, for the engine: Portal's wrapper around each, which
//! tells the engine about it and passes on all that the mode tells its flags.
use std::collections::BTreeMap;
use std::ops::RangeInclusive;

use super::{EVENTS_AT, EVENT_ID_SIZE, main_object, number, open, placed, rows_of, FROM_EVENT_AT, INTERFACE, POINTER_SIZE, PORTAL_CONQUEST, SOURCE_LEVEL, TO_AT, TO_EVENT_AT};
use crate::archive::Guid;
use crate::assemble::{Assembly, Pick};
use crate::bytes::exact_hash;
use crate::cut::BLUEPRINT_AT;
use crate::ebx_new::{Link, List, NewFile, Row};
use crate::ebx_write::Draft;
use crate::new_map::{flag_of, id_of, sector_of};
use crate::store::Store;
use crate::{kinds, Error, Result};

/// What the flags of all modes are made around, and Portal's wrapper, which
/// has a flag of Conquest inside.
const SHARED_FLAG: &str = "gmo_objective_capture";
pub(super) const WRAPPER: &str = "mica/gamemodes/modbuilder/logic/modbuilder_objectives_capturepoint";
/// The wrapper's input that says which flag it is, as one of a list of names.
const WHICH_FLAG: u32 = 0xdab7_45c0;
const FLAG_NAMES: &str = "mica/modbuilder/library/enums/modbuilder_enum_capturepoints";
const FLAG_TEXTS: &str = "ID_GAMEMODE_BREAKTHROUGH_OBJ_";
/// What the rules have places for: ten sectors, with five flags each.
const LETTERS: RangeInclusive<char> = 'A'..='J';
const NUMBERS: [u32; 5] = [1, 2, 3, 4, 5];
/// The ids of the fields that have those names.
const OUR_FIELDS: u32 = 0x5651_0000;
/// For the server alone.
const FOR_SERVER: u32 = 0x13;
/// Where a file lists the wires between its objects, and a row of it.
const WIRES_AT: usize = 40;
const WIRE_SIZE: usize = 32;
const WIRE_FLAGS_AT: usize = 2 * POINTER_SIZE;
/// Where the fields of a file's interface are, and a row of them.
const FIELDS_AT: usize = 24;
const FIELD_SIZE: usize = 56;
const FIELD_VALUE_AT: usize = 24;
const FIELD_ID_AT: usize = 52;
/// Where it has the ids of its events.
const EVENTS_IN_AT: usize = 40;
const EVENTS_OUT_AT: usize = 48;

/// A flag, as other files name it.
type Flag = (Guid, Guid);

/// A wire between two objects, and which input of the second it goes to.
struct Wire {
    from: Option<Flag>,
    to: Option<Flag>,
    input: u32,
}

/// What a mode's flags need to work with the engine.
pub(super) struct Joined {
    /// The mode's world.
    pub world: Vec<u8>,
    /// Files that are other than the game's.
    pub changed: Vec<(String, Vec<u8>)>,
}

/// The flags of a mode with their names, and the path of the blueprint of all
/// of them.
pub(super) struct Flags {
    path: String,
    pub all: BTreeMap<Flag, String>,
}

/// Put the wrapper around each flag in the files of a mode. A flag of any mode
/// is what has the shared one inside. Some maps have spare ones that the
/// wires of the mode's `world` put in no sector, and those stay as they are.
pub(super) fn wrap(store: &Store, world: &Draft, files: &mut [Draft]) -> Result<Option<Flags>> {
    let wrapper = main_object(store, WRAPPER)?;
    let wires = wires(world)?;
    let mut paths = BTreeMap::new();
    for (number, file) in files.iter().enumerate() {
        for object in 0..file.len() {
            let Some(path) = placed_path(store, file, object) else { continue };
            paths.entry(path.to_owned()).or_insert_with(Vec::new).push((number, object));
        }
    }
    paths.remove(WRAPPER);
    let mut kinds = Vec::new();
    for (path, objects) in paths {
        if inside(store, &open(store, &path)?, SHARED_FLAG).is_some() {
            kinds.push((path, objects));
        }
    }
    if kinds.len() > 1 {
        return Err(Error::new("the mode has flags of more than one kind"));
    }
    let Some((path, objects)) = kinds.pop() else { return Ok(None) };
    let mut all = BTreeMap::new();
    for (number, object) in objects {
        let file = &mut files[number];
        let Some(id) = file.object_guid(object) else { continue };
        let Some(name) = name_of(&wires, &(file.guid(), id)) else { continue };
        file.import(file.at(object)? + BLUEPRINT_AT, wrapper.0, wrapper.1)?;
        all.insert((file.guid(), id), name);
    }
    Ok((!all.is_empty()).then_some(Flags { path, all }))
}

/// Join wrapped flags to the mode's `world`, and tell each which one it is.
/// The flag lets through to the shared one what the wrapper needs, and
/// the wrapper to the flag what the mode does.
pub(super) fn join(store: &Store, mut world: Draft, flags: &Flags) -> Result<Joined> {
    let of_mode = needs(&world, &|file, at| leads_to(file, at).is_some_and(|to| flags.all.contains_key(&to)))?;

    let mut wrapper = open(store, WRAPPER)?;
    let conquest = (0..wrapper.len()).find(|&object| placed_path(store, &wrapper, object).is_some()).ok_or_else(|| Error::new("the wrapper has no flag"))?;
    let (guid, main) = main_object(store, &flags.path)?;
    wrapper.import(wrapper.at(conquest)? + BLUEPRINT_AT, guid, main)?;
    let place = wrapper.at(conquest)?;
    let of_wrapper = needs(&wrapper, &|file, at| file.target(at) == Some(place))?;

    let flag = open(store, &flags.path)?;
    let shared = inside(store, &flag, SHARED_FLAG).ok_or_else(|| Error::new("the flag is another kind"))?;
    let shared_file = open(store, placed_path(store, &flag, shared).unwrap_or_default())?;
    let new_flag = let_through(flag, shared, &shared_file, &of_wrapper)?;
    let flag = new_flag.as_ref().map_or_else(|| open(store, &flags.path), |data| Draft::parse(data))?;
    cut_loose(&mut wrapper, conquest, &flag)?;
    let old_wrapper = wrapper.to_bytes();
    let new_wrapper = let_through(wrapper, conquest, &flag, &of_mode)?.unwrap_or(old_wrapper);

    let (list, names) = all_names(store)?;
    let like = named_field(store)?;
    let mut fields = Vec::new();
    for (which, (flag, name)) in flags.all.iter().enumerate() {
        let id = OUR_FIELDS + which as u32;
        fields.push(with_name(&like, id, names[name])?);
        let wire = add_wire(&mut world, WIRES_AT, FOR_SERVER, WHICH_FLAG, id)?;
        let from = world.at(interface(&world)?)?;
        world.point(wire, from)?;
        lead(&mut world, wire + TO_AT, flag)?;
    }
    let mut changed = vec![(WRAPPER.to_owned(), new_wrapper), (FLAG_NAMES.to_owned(), list)];
    changed.extend(new_flag.map(|data| (flags.path.clone(), data)));
    Ok(Joined { world: with_rows(&world, BTreeMap::from([(FIELDS_AT, fields)]), &world)?, changed })
}

fn wires(world: &Draft) -> Result<Vec<Wire>> {
    rows_of(world, world.at(0)? + WIRES_AT, WIRE_SIZE)?.into_iter().map(|row| Ok(Wire {
        from: leads_to(world, row),
        to: leads_to(world, row + TO_AT),
        input: number(world, row + TO_EVENT_AT)?,
    })).collect()
}

/// One way into an object or out of it, for a value or an event.
#[derive(PartialEq, Eq, PartialOrd, Ord, Clone, Copy)]
struct Way {
    is_event: bool,
    is_in: bool,
    id: u32,
}

impl Way {
    /// Where a file lists its wires of this sort.
    fn wires(self) -> usize {
        if self.is_event { EVENTS_AT } else { WIRES_AT }
    }

    /// Where an interface lists its ways of this sort.
    fn list(self) -> usize {
        match (self.is_event, self.is_in) {
            (false, _) => FIELDS_AT,
            (true, true) => EVENTS_IN_AT,
            (true, false) => EVENTS_OUT_AT,
        }
    }

    fn is_on(self, file: &Draft) -> Result<bool> {
        let (size, id_at) = if self.is_event { (EVENT_ID_SIZE, 0) } else { (FIELD_SIZE, FIELD_ID_AT) };
        let rows = rows_of(file, file.at(interface(file)?)? + self.list(), size).unwrap_or_default();
        Ok(rows.into_iter().any(|row| number(file, row + id_at).is_ok_and(|id| id == self.id)))
    }
}

/// The ways that a file's wires use of some objects, each with the flags of
/// the wire.
fn needs(file: &Draft, is_it: &dyn Fn(&Draft, usize) -> bool) -> Result<BTreeMap<Way, u32>> {
    let mut out = BTreeMap::new();
    for (list, is_event) in [(WIRES_AT, false), (EVENTS_AT, true)] {
        for row in rows_of(file, file.at(0)? + list, WIRE_SIZE).unwrap_or_default() {
            for (end, is_in, id_at) in [(TO_AT, true, TO_EVENT_AT), (0, false, FROM_EVENT_AT)] {
                if is_it(file, row + end) {
                    out.insert(Way { is_event, is_in, id: number(file, row + id_at)? }, number(file, row + WIRE_FLAGS_AT)?);
                }
            }
        }
    }
    Ok(out)
}

/// A blueprint that also lets through these ways to the object `inner`, whose
/// own file is `source`. Values that its own rules already set are left to
/// them. None when nothing is to be added.
fn let_through(mut outer: Draft, inner: usize, source: &Draft, needed: &BTreeMap<Way, u32>) -> Result<Option<Vec<u8>>> {
    let place = outer.at(inner)?;
    let used = needs(&outer, &|file, at| file.target(at) == Some(place))?;
    let mut more: BTreeMap<usize, Vec<Row>> = BTreeMap::new();
    for (way, flags) in needed {
        if way.is_on(&outer)? || !way.is_on(source)? || (way.is_in && !way.is_event && used.contains_key(way)) {
            continue;
        }
        more.entry(way.list()).or_default().push(row_of(source, *way)?);
        let wire = add_wire(&mut outer, way.wires(), *flags, way.id, way.id)?;
        let own = interface(&outer)?;
        let (from, to) = if way.is_in { (own, inner) } else { (inner, own) };
        outer.point(wire, outer.at(from)?)?;
        outer.point(wire + TO_AT, outer.at(to)?)?;
    }
    if more.is_empty() {
        return Ok(None);
    }
    with_rows(&outer, more, source).map(Some)
}

/// Take away wires to ways that the flag inside the wrapper does not have.
fn cut_loose(wrapper: &mut Draft, inner: usize, flag: &Draft) -> Result<()> {
    let place = wrapper.at(inner)?;
    for way in needs(wrapper, &|file, at| file.target(at) == Some(place))?.into_keys() {
        if way.is_on(flag)? {
            continue;
        }
        let (end, id_at) = if way.is_in { (TO_AT, TO_EVENT_AT) } else { (0, FROM_EVENT_AT) };
        let place = wrapper.at(inner)?;
        let is_loose = |file: &Draft, row: usize| file.target(row + end) == Some(place) && number(file, row + id_at).is_ok_and(|id| id == way.id);
        wrapper.keep_rows(wrapper.at(0)? + way.wires(), WIRE_SIZE, &|file, row| !is_loose(file, row))?;
    }
    Ok(())
}

/// The path of the blueprint that an object places.
fn placed_path<'a>(store: &'a Store, file: &Draft, object: usize) -> Option<&'a str> {
    let used = store.by_guid(&file.imported(file.field(object, "Blueprint").ok()?)?.0, kinds::EBX)?;
    Some(&store.index.entries[used].path)
}

/// The object of a file that places a blueprint of this name.
fn inside(store: &Store, file: &Draft, name: &str) -> Option<usize> {
    (0..file.len()).find(|&object| placed(store, file, object) == Some(name))
}

/// A row of a file's interface.
fn row_of(file: &Draft, way: Way) -> Result<Row> {
    let id_at = if way.is_event { 0 } else { FIELD_ID_AT };
    let rows = rows_in(file, way.list())?.map_or(Vec::new(), |(_, rows)| rows);
    let found = rows.into_iter().find(|row| row.data[id_at..][..EVENT_ID_SIZE] == way.id.to_le_bytes());
    found.ok_or_else(|| Error::new("a flag does not have what it says"))
}

fn rows_in(file: &Draft, list: usize) -> Result<Option<(List, Vec<Row>)>> {
    let found = Assembly::default().link_at(file, file.at(interface(file)?)? + list)?;
    Ok(match found {
        Some(Link::Rows(list, rows)) => Some((list, rows)),
        _ => None,
    })
}

/// The same file with more rows in the lists of its interface. Values have a
/// type each, which only a file that is written anew can get. A list that the
/// file does not have yet is like that of `source`.
fn with_rows(from: &Draft, more: BTreeMap<usize, Vec<Row>>, source: &Draft) -> Result<Vec<u8>> {
    let picks: Vec<Pick> = (0..from.len()).map(|object| Pick { from, object, guid: from.object_guid(object) }).collect();
    let mut file = NewFile::new(from.guid());
    let mut assembly = Assembly::default();
    assembly.add_all(&mut file, 0, &picks)?;
    let number = interface(from)?;
    for (at, new) in more {
        let (list, mut rows) = match rows_in(from, at)? {
            Some(known) => known,
            None => (rows_in(source, at)?.ok_or_else(|| Error::new("an interface has no such list"))?.0, Vec::new()),
        };
        rows.extend(new);
        file.link(number, at, Link::Rows(list, rows));
    }
    file.to_bytes()
}

/// Add a wire to a list of them, and return its row. Its ends are still to be
/// set.
fn add_wire(file: &mut Draft, list: usize, flags: u32, to: u32, from: u32) -> Result<usize> {
    let row = file.grow(file.at(0)? + list, 1, WIRE_SIZE)?;
    file.put(row + WIRE_FLAGS_AT, bytemuck::bytes_of(&[flags, to, from, 0]))?;
    Ok(row)
}

/// What a reference leads to, in this file or another.
fn leads_to(file: &Draft, at: usize) -> Option<(Guid, Guid)> {
    let Some(target) = file.target(at) else { return file.imported(at) };
    let object = (0..file.len()).find(|&object| file.at(object).is_ok_and(|at| at == target))?;
    Some((file.guid(), file.object_guid(object)?))
}

/// Let a reference lead to an object, in this file or another.
fn lead(file: &mut Draft, at: usize, to: &(Guid, Guid)) -> Result<()> {
    if to.0 != file.guid() {
        return file.import(at, to.0, to.1);
    }
    let object = (0..file.len()).find(|&object| file.object_guid(object) == Some(to.1)).ok_or_else(|| Error::new("a flag is not in its file"))?;
    file.point(at, file.at(object)?)
}

fn interface(file: &Draft) -> Result<usize> {
    let found = (0..file.len()).find(|&object| file.kind(object).is_some_and(|kind| kind.name == INTERFACE));
    found.ok_or_else(|| Error::new("a file has no interface"))
}

/// The name of a flag, as the mode's wires have it: the letter of its sector,
/// and its number there. None for one in no sector.
fn name_of(wires: &[Wire], flag: &Flag) -> Option<String> {
    let place = |from: &Flag, known: fn(u32) -> Option<usize>| {
        wires.iter().filter(|wire| wire.from == Some(*from)).find_map(|wire| Some((known(wire.input)?, wire.to?)))
    };
    let (number, sector) = place(flag, flag_of)?;
    let (letter, _) = place(&sector, sector_of)?;
    Some(format!("{}{}", char::from(b'A' + letter as u8), number + 1))
}

/// Portal's list of flags goes to G3. This is the list with all that a map can
/// have, and how other files name each.
fn all_names(store: &Store) -> Result<(Vec<u8>, BTreeMap<String, Flag>)> {
    let mut file = open(store, FLAG_NAMES)?;
    let name_at = |file: &Draft, object: usize| file.text(file.target(file.field(object, "Name")?).ok_or_else(|| Error::new("a flag has no name"))?);
    let mut known = BTreeMap::new();
    for object in 1..file.len() {
        known.insert(name_at(&file, object)?, file.object_guid(object).ok_or_else(|| Error::new("the name of a flag has no id"))?);
    }
    for name in LETTERS.flat_map(|letter| NUMBERS.map(move |number| format!("{letter}{number}"))) {
        if known.contains_key(&name) {
            continue;
        }
        let id = id_of(&format!("{FLAG_NAMES}/{name}"));
        let new = file.copy(1, id)?;
        for (field, text) in [("Name", name.clone()), ("NameSid", format!("{FLAG_TEXTS}{name}"))] {
            file.put_row(file.field(new, field)?, &Row { data: vec![0; POINTER_SIZE], links: vec![(0, Link::Text(text))] })?;
        }
        file.put(file.field(new, "NameHash")?, &exact_hash(&name).to_le_bytes())?;
        let row = file.grow(file.field(0, "Values")?, 1, POINTER_SIZE)?;
        file.point(row, file.at(new)?)?;
        known.insert(name, id);
    }
    let guid = file.guid();
    Ok((file.to_bytes(), known.into_iter().map(|(name, id)| (name, (guid, id))).collect()))
}

/// A field with the name of a flag, as Portal's mode has them.
fn named_field(store: &Store) -> Result<Row> {
    let file = open(store, &format!("{SOURCE_LEVEL}/{PORTAL_CONQUEST}"))?;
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
