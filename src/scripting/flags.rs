//! The flags of a mode, for the engine: Portal's wrapper around each, which
//! tells the engine about it and passes on all that the mode tells its flags.
use std::collections::BTreeMap;
use std::ops::RangeInclusive;

use super::{main_object, number, open, placed, rows_of, FROM_EVENT_AT, INTERFACE, POINTER_SIZE, PORTAL_CONQUEST, TO_AT, TO_EVENT_AT};
use crate::archive::Guid;
use crate::assemble::{Assembly, Pick};
use crate::bytes::exact_hash;
use crate::cut::BLUEPRINT_AT;
use crate::ebx_new::{Link, NewFile, Row};
use crate::ebx_write::Draft;
use crate::new_map::{flag_of, id_of, sector_of};
use crate::store::Store;
use crate::{Error, Result};

/// A flag of Conquest, and Portal's flag that has one inside.
const FLAG: &str = "gmo_conquest_objective_capture";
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

/// A flag, as other files name it.
type Flag = (Guid, Guid);

/// A wire between two objects, and which input of the second it goes to.
struct Wire {
    from: Option<Flag>,
    to: Option<Flag>,
    input: u32,
    flags: u32,
}

/// What a mode's flags need to work with the engine.
pub(super) struct Joined {
    /// The mode's world.
    pub world: Vec<u8>,
    /// Files of the engine that are other than the game's.
    pub changed: [(&'static str, Vec<u8>); 2],
}

/// Put the wrapper around each flag that a file places.
pub(super) fn wrap(store: &Store, file: &mut Draft) -> Result<Vec<Flag>> {
    let wrapper = main_object(store, WRAPPER)?;
    let found: Vec<usize> = (0..file.len()).filter(|&object| placed(store, file, object) == Some(FLAG)).collect();
    found.into_iter().map(|object| {
        file.import(file.at(object)? + BLUEPRINT_AT, wrapper.0, wrapper.1)?;
        Ok((file.guid(), file.object_guid(object).ok_or_else(|| Error::new("a flag has no id"))?))
    }).collect()
}

/// Join wrapped flags to the mode's `world`, and tell each which one it is.
pub(super) fn join(store: &Store, level: &str, mut world: Draft, flags: &[Flag]) -> Result<Joined> {
    let wires = wires(&world)?;
    // every input that the mode sets, with the flags of the wire
    let inputs = wires.iter().filter(|wire| wire.to.is_some_and(|to| flags.contains(&to))).map(|wire| (wire.input, wire.flags)).collect();
    let (list, names) = all_names(store)?;
    let like = named_field(store, level)?;
    let mut fields = Vec::new();
    for (which, flag) in flags.iter().enumerate() {
        let id = OUR_FIELDS + which as u32;
        let name = name_of(&wires, flag)?;
        fields.push(with_name(&like, id, names[&name])?);
        let wire = add_wire(&mut world, FOR_SERVER, WHICH_FLAG, id)?;
        let from = world.at(interface(&world)?)?;
        world.point(wire, from)?;
        lead(&mut world, wire + TO_AT, flag)?;
    }
    Ok(Joined { changed: [(WRAPPER, pass_on(store, inputs)?), (FLAG_NAMES, list)], world: with_fields(&world, fields)? })
}

fn wires(world: &Draft) -> Result<Vec<Wire>> {
    rows_of(world, world.at(0)? + WIRES_AT, WIRE_SIZE)?.into_iter().map(|row| Ok(Wire {
        from: leads_to(world, row),
        to: leads_to(world, row + TO_AT),
        input: number(world, row + TO_EVENT_AT)?,
        flags: number(world, row + WIRE_FLAGS_AT)?,
    })).collect()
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

/// The wrapper, with a way to the flag inside for each of these inputs.
fn pass_on(store: &Store, inputs: BTreeMap<u32, u32>) -> Result<Vec<u8>> {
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

/// The name of a flag, as the mode's wires have it: the letter of its sector,
/// and its number there.
fn name_of(wires: &[Wire], flag: &Flag) -> Result<String> {
    let lost = || Error::new("a flag is in no sector");
    let place = |from: &Flag, known: fn(u32) -> Option<usize>| {
        wires.iter().filter(|wire| wire.from == Some(*from)).find_map(|wire| Some((known(wire.input)?, wire.to?)))
    };
    let (number, sector) = place(flag, flag_of).ok_or_else(lost)?;
    let (letter, _) = place(&sector, sector_of).ok_or_else(lost)?;
    Ok(format!("{}{}", char::from(b'A' + letter as u8), number + 1))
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

/// A field with the name of a flag, as the map's Portal mode has them.
fn named_field(store: &Store, level: &str) -> Result<Row> {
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
