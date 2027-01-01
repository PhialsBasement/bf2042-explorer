//! Put a new file together from single objects of others.
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Mutex;

use crate::archive::Guid;
use crate::ebx_new::{Boxed, Class, Kind, Link, List, NewFile, Row, TypeOf, PLAIN_TYPE};
use crate::ebx_write::Draft;
use crate::types::Types;
use crate::{bytes, Error, Result};

const HEADER_SIZE: usize = 24;
const POINTER_SIZE: usize = 8;
const OBJECT_ALIGNMENT: usize = 16;
const NO_TYPE: u16 = u16::MAX;
/// The flags of a list have the number of its rows' type here.
const TYPE_SHIFT: u16 = 5;
const TYPE_MASK: u16 = 0x1f;

/// One object to take, and the id it gets. Only objects with an id can be seen
/// from other files.
pub struct Pick<'a> {
    pub from: &'a Draft,
    pub object: usize,
    pub guid: Option<Guid>,
}

/// Types that the game does not name, by their ids, and their sizes. Those
/// were found from all the lists of the game that have such rows.
const UNNAMED: [(&str, usize); 16] = [
    ("6d19fe4a5438e51a09f86d751c415bd1", 4),
    ("af75a346a12b7356754adef959733e7e", 4),
    ("f9b2dce03d8ba92400669029195bd0eb", 4),
    ("0d54902bb76182caa3349fba6e43b5d1", 4),
    ("b09bd11c35b8865115cdd90fc004451d", 64),
    ("f83139ef6989ab76564118ba3c09f31f", 8),
    ("0c9f4c19619655359360f8c871320909", 16),
    // a place in the level
    ("101dce064e9a64fc2a9fa9d482576ffa", 64),
    // a part's box
    ("11c7c0c47c9a537014f1711c724ed6ef", 32),
    ("12abf28ac321e5c0626267800225cb87", 16),
    ("2ad95f3224c43700409d15d8066d2a85", 4),
    ("6b6842fd33d181cca59ff79ff6ed07ae", 4),
    ("7d8e01dce60a45708efd7f92e81a3fe6", 4),
    ("a21fd5250df8fbb825e16452120fbd8e", 4),
    ("b7c78908a6084a7a966fce94c1fd625e", 16),
    ("bd17c2baece50223320df681ba6c1763", 16),
];
/// The type data gives no size for named choices.
const CHOICE_SIZE: usize = 4;

/// Objects of other files by where they were, and their numbers in the new one.
#[derive(Default)]
pub struct Assembly {
    /// What references to other files become: another one, or none.
    pub replaced: HashMap<(Guid, Guid), Option<(Guid, Guid)>>,
    numbers: HashMap<(Guid, usize), usize>,
    /// Those that other files know, by the id they had.
    known: HashMap<(Guid, Guid), usize>,
}

/// Types that a file names though no object, list or value of it has them:
/// those that are inside others.
fn inner_types(from: &Draft) -> Result<Vec<Kind>> {
    let mut used: BTreeSet<Guid> = BTreeSet::new();
    for object in 0..from.len() {
        used.insert(exact_kind(from, object)?.guid()?);
    }
    let places = from.list_starts().filter_map(|at| from.list_description(at)).chain(from.boxed_starts().filter_map(|at| from.boxed_description(at)));
    used.extend(places.filter_map(|(_, about)| from.type_guid(u16::from_le_bytes([about[6], about[7]]) as usize)));
    from.types().filter(|(guid, _)| !used.contains(guid)).map(|(guid, signature)| exact(guid, signature)).collect()
}

/// The type of an object, just as its file has it.
fn exact_kind(from: &Draft, object: usize) -> Result<Kind> {
    let number = bytes::u64_le(from.read(from.at(object)?, POINTER_SIZE)?, 0)? as usize;
    let (guid, signature) = from.type_at(number).ok_or_else(|| Error::new("an object without a type"))?;
    exact(guid, signature)
}

fn exact(guid: Guid, signature: u32) -> Result<Kind> {
    if let Some(found) = Types::get().by_guid(&guid) {
        let kind = Kind { name: &found.name, signature };
        if kind.guid()? == guid {
            return Ok(kind);
        }
    }
    // unknown, or another type has the same name, so it goes by its id
    Ok(Kind { name: lasting(bytes::hex(&guid)), signature })
}

impl Assembly {
    /// Add copies of objects, with all the lists in them. The first one gets
    /// the number `first`. Those with an id have to be in front.
    pub fn add_all(&mut self, file: &mut NewFile, first: usize, picks: &[Pick]) -> Result<()> {
        // numbers first, as they may refer to each other
        for (number, pick) in (first..).zip(picks) {
            self.numbers.insert((pick.from.guid(), pick.from.at(pick.object)?), number);
            if let Some(old) = pick.from.object_guid(pick.object) {
                self.known.insert((pick.from.guid(), old), number);
            }
        }
        let mut sources: Vec<&Draft> = Vec::new();
        for pick in picks {
            if !sources.iter().any(|known| std::ptr::eq(*known, pick.from)) {
                sources.push(pick.from);
                inner_types(pick.from)?.into_iter().for_each(|kind| file.declare(kind));
                let values = pick.from.types().count()..pick.from.type_count();
                values.filter_map(|number| pick.from.type_guid(number)).for_each(|guid| file.declare_value(guid));
            }
        }
        for (number, pick) in (first..).zip(picks) {
            if self.add(file, pick)? != number {
                return Err(Error::new("the new file has other objects than expected"));
            }
        }
        Ok(())
    }

    /// The parts of an object: all that it refers to in its own file, and so on.
    pub fn parts(from: &Draft, object: usize) -> Result<Vec<usize>> {
        let mut out = vec![object];
        let mut next = 0;
        while let Some(&object) = out.get(next) {
            next += 1;
            let size = from.size(object)?;
            let mut found = Vec::new();
            references(from, from.at(object)?, size, &mut found)?;
            found.into_iter().for_each(|part| if !out.contains(&part) { out.push(part) });
        }
        Ok(out)
    }

    fn add(&self, file: &mut NewFile, pick: &Pick) -> Result<usize> {
        let (from, object) = (pick.from, pick.object);
        let at = from.at(object)?;
        let alignment = from.kind(object).map_or(OBJECT_ALIGNMENT, |kind| kind.alignment.clamp(POINTER_SIZE, OBJECT_ALIGNMENT));
        let class = Class { kind: exact_kind(from, object)?, size: from.size(object)?, alignment };
        let (data, links) = self.piece(from, at, class.size, HEADER_SIZE)?;
        let number = file.add(class, pick.guid);
        file.put(number, HEADER_SIZE, &data[HEADER_SIZE..]);
        links.into_iter().for_each(|(at, link)| file.link(number, at, link));
        Ok(number)
    }

    /// What a field leads to, for the same field of a new object.
    pub fn link_at(&self, from: &Draft, at: usize) -> Result<Option<Link>> {
        Ok(self.piece(from, at, POINTER_SIZE, 0)?.1.pop().map(|(_, link)| link))
    }

    /// The wires in a list, as far as both of their ends are in the new file.
    pub fn wires(&self, from: &Draft, field: usize, size: usize) -> Result<Vec<Row>> {
        let (start, count) = from.list(field)?;
        let mut out = Vec::new();
        for at in (0..count).map(|row| start + row * size) {
            let (Some(source), Some(target)) = (self.end(from, at), self.end(from, at + POINTER_SIZE)) else { continue };
            let mut data = from.read(at, size)?.to_vec();
            data[..2 * POINTER_SIZE].fill(0);
            out.push(Row { data, links: vec![(0, Link::Object(source)), (POINTER_SIZE, Link::Object(target))] });
        }
        Ok(out)
    }

    /// The new number of what a wire of another file ends at.
    pub fn end(&self, from: &Draft, at: usize) -> Option<usize> {
        match from.imported(at) {
            Some(object) => self.known.get(&object).copied(),
            None => self.numbers.get(&(from.guid(), from.target(at)?)).copied(),
        }
    }

    /// The new number of an object by the file and id it had.
    pub fn number_of(&self, object: &(Guid, Guid)) -> Option<usize> {
        self.known.get(object).copied()
    }

    /// Some bytes with everything in them that leads elsewhere.
    fn piece(&self, from: &Draft, at: usize, size: usize, first: usize) -> Result<(Vec<u8>, Vec<(usize, Link)>)> {
        let mut data = from.read(at, size)?.to_vec();
        let mut links = Vec::new();
        for offset in (first..size.saturating_sub(POINTER_SIZE - 1)).step_by(POINTER_SIZE) {
            let place = at + offset;
            let link = if let Some(object) = from.imported(place) {
                let Some((file, object)) = self.replaced.get(&object).copied().unwrap_or(Some(object)) else {
                    data[offset..offset + POINTER_SIZE].fill(0);
                    continue;
                };
                self.known.get(&(file, object)).map_or(Link::Import(file, object), |&number| Link::Object(number))
            } else if from.is_type_at(place) {
                Link::Type(type_at(from, bytes::u64_le(&data, offset)?)?)
            } else if from.resource_at(place) {
                Link::Resource(bytes::u64_le(&data, offset)?)
            } else if let Some(target) = from.target(place) {
                self.link(from, target)?
            } else {
                continue;
            };
            data[offset..offset + POINTER_SIZE].fill(0);
            links.push((offset, link));
        }
        Ok((data, links))
    }

    fn link(&self, from: &Draft, target: usize) -> Result<Link> {
        if let Some(&number) = self.numbers.get(&(from.guid(), target)) {
            return Ok(Link::Object(number));
        }
        if (0..from.len()).any(|object| from.at(object).ok() == Some(target)) {
            return Err(Error::new("an object refers to one that is not in the new file"));
        }
        if let Some((_, about)) = from.boxed_description(target) {
            let (list, size) = described(from, &about)?;
            let (data, links) = self.piece(from, target, size, 0)?;
            return Ok(Link::Boxed(Box::new(Boxed { hash: list.hash, flags: list.flags, kind: list.kind, alignment: list.alignment, value: Row { data, links } })));
        }
        let Some((list, size)) = list_at(from, target)? else {
            // no list starts here, so it is one of the empty ones, or text
            let is_empty = from.empty_place().ok() == Some(target);
            return Ok(if is_empty { Link::Empty } else { Link::Text(from.text(target)?) });
        };
        let count = from.list_description(target).map_or(0, |(count, _)| count as usize);
        let room = from.behind_list(target) - target;
        if count * size > room {
            return Err(Error::new(format!("{count} rows of {size} bytes do not fit in a list of {room}")));
        }
        let rows = (0..count).map(|row| {
            let (data, links) = self.piece(from, target + row * size, size, 0)?;
            Ok(Row { data, links })
        });
        Ok(Link::Rows(list, rows.collect::<Result<_>>()?))
    }
}

/// The files that a piece of data leads to, also through lists and objects.
pub fn files_behind(from: &Draft, at: usize, size: usize) -> Result<HashSet<Guid>> {
    let objects = (0..from.len()).map(|object| Ok((from.at(object)?, from.size(object)?))).collect::<Result<HashMap<_, _>>>()?;
    let mut out = HashSet::new();
    let mut seen = HashSet::new();
    let mut waiting = vec![(at, size)];
    while let Some((at, size)) = waiting.pop() {
        for place in (at..at + size).step_by(POINTER_SIZE) {
            out.extend(from.imported(place).map(|(file, _)| file));
            let Some(target) = from.target(place).filter(|target| seen.insert(*target)) else { continue };
            if let Some(size) = objects.get(&target) {
                waiting.push((target, *size));
                continue;
            }
            let Some((_, row_size)) = list_at(from, target)? else { continue };
            let count = from.list_description(target).map_or(0, |(count, _)| count as usize);
            waiting.push((target, count * row_size));
        }
    }
    Ok(out)
}

/// The size of a row that is no struct, by the number of its type.
fn plain_size(kind: u16) -> Option<usize> {
    Some(match kind {
        // yes or no, and the smallest numbers
        10..=12 => 1,
        13 | 14 => 2,
        // a named choice, numbers, and a number with a fraction
        8 | 15 | 16 | 19 => 4,
        // an object, a text, large numbers, and a file that is no EBX
        3 | 7 | 17 | 18 | 20 | 23 => 8,
        // a type
        25 => 8,
        // an id, and a checksum
        21 => 16,
        // a value with its type
        26 => 16,
        22 => 20,
        _ => return None,
    })
}

/// How the list that starts somewhere is described, and the size of its rows.
pub fn list_at(from: &Draft, target: usize) -> Result<Option<(List, usize)>> {
    from.list_description(target).map(|(_, about)| described(from, &about)).transpose()
}

/// A type that is written as a value.
fn type_at(from: &Draft, word: u64) -> Result<TypeOf> {
    if word & PLAIN_TYPE == PLAIN_TYPE {
        return Ok(TypeOf::Plain(word as u16));
    }
    let guid = from.type_guid((word >> 2) as usize).ok_or_else(|| Error::new("a value of a type that is not named"))?;
    Ok(TypeOf::Named(guid))
}

/// A type by its number in a file, and the size of its values.
/// `None` where the type data does not say how it is aligned.
fn named(from: &Draft, number: usize) -> Result<(Kind, usize, Option<usize>)> {
    let (guid, signature) = from.type_at(number).ok_or_else(|| Error::new("a list without its type"))?;
    let unnamed = UNNAMED.iter().find(|(id, _)| *id == bytes::hex(&guid)).map(|(_, size)| *size);
    let named = Types::get().by_guid(&guid).map(|found| if found.size == 0 { CHOICE_SIZE } else { found.size });
    let size = unnamed.or(named).ok_or_else(|| Error::new(format!("a list of unknown type {}", bytes::hex(&guid))))?;
    let alignment = Types::get().by_guid(&guid).map(|found| found.alignment).filter(|alignment| *alignment > 0);
    Ok((exact(guid, signature)?, size, alignment))
}

/// Text that lasts as long as the program, each once.
fn lasting(text: String) -> &'static str {
    static ALL: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());
    let mut all = ALL.lock().unwrap_or_else(|broken| broken.into_inner());
    if let Some(known) = all.get(text.as_str()) {
        return known;
    }
    let text = Box::leak(text.into_boxed_str());
    all.insert(text);
    text
}

fn described(from: &Draft, about: &[u8; 8]) -> Result<(List, usize)> {
    let word = |i: usize| u16::from_le_bytes([about[i], about[i + 1]]);
    let (hash, flags, number) = (bytes::u32_le(about, 0)?, word(4), word(6));
    if number == NO_TYPE {
        let size = plain_size(flags >> TYPE_SHIFT & TYPE_MASK).ok_or_else(|| Error::new(format!("a list of unknown rows, {flags:#x}")))?;
        return Ok((List { hash, flags, kind: None, inside: None, alignment: if size > POINTER_SIZE { size_of::<u32>() } else { size } }, size));
    }
    let (kind, size, alignment) = named(from, number as usize)?;
    // more than it needs does no harm, and too little would
    let alignment = alignment.unwrap_or(if size.is_multiple_of(OBJECT_ALIGNMENT) { OBJECT_ALIGNMENT } else { size_of::<u32>() });
    Ok((List { hash, flags, kind: Some(kind), inside: None, alignment }, size))
}

/// All that an object says: its plain bytes, and what everything in it leads
/// to, on through lists. Two files that say the same mean the same.
pub fn says(file: &Draft, object: usize) -> Result<Vec<String>> {
    let (at, size) = (file.at(object)?, file.size(object)?);
    let mut out = vec![bytes::hex(&exact_kind(file, object)?.guid()?)];
    piece_says(file, at + HEADER_SIZE, size - HEADER_SIZE, &mut out)?;
    Ok(out)
}

fn piece_says(file: &Draft, at: usize, size: usize, out: &mut Vec<String>) -> Result<()> {
    let mut plain = file.read(at, size)?.to_vec();
    for offset in (0..size.saturating_sub(POINTER_SIZE - 1)).step_by(POINTER_SIZE) {
        let place = at + offset;
        let word = bytes::u64_le(&plain, offset)?;
        if let Some(other) = file.imported(place) {
            out.push(format!("file {other:?}"));
        } else if file.is_type_at(place) {
            out.push(match type_at(file, word)? {
                TypeOf::Named(guid) => format!("type {}", bytes::hex(&guid)),
                TypeOf::Plain(flags) => format!("type {flags:#x}"),
            });
        } else if file.resource_at(place) {
            out.push(format!("resource {word:x}"));
        } else if let Some(target) = file.target(place) {
            target_says(file, target, out)?;
        } else {
            continue;
        }
        plain[offset..offset + POINTER_SIZE].fill(0);
    }
    // zeros at the end only align what comes next
    plain.truncate(plain.iter().rposition(|byte| *byte != 0).map_or(0, |last| last + 1));
    out.push(bytes::hex(&plain));
    Ok(())
}

fn target_says(file: &Draft, target: usize, out: &mut Vec<String>) -> Result<()> {
    if let Some(object) = (0..file.len()).find(|&object| file.at(object).ok() == Some(target)) {
        out.push(format!("object {object}"));
        return Ok(());
    }
    if let Some((_, about)) = file.boxed_description(target) {
        out.push(format!("value {}", bytes::hex(&about[..6])));
        return piece_says(file, target, described(file, &about)?.1, out);
    }
    if let Some((list, size)) = list_at(file, target)? {
        let count = file.list_description(target).map_or(0, |(count, _)| count as usize);
        if !target.is_multiple_of(list.alignment) {
            return Err(Error::new(format!("a list of {} is not aligned to {}", list.kind.map_or("numbers", |kind| kind.name), list.alignment)));
        }
        out.push(format!("list {:x} {:x} of {count}", list.hash, list.flags));
        return (0..count).try_for_each(|row| piece_says(file, target + row * size, size, out));
    }
    out.push(if file.empty_place().ok() == Some(target) { "nothing".to_owned() } else { format!("text {:?}", file.text(target)?) });
    Ok(())
}

/// The objects of the same file that some bytes refer to, also through lists.
fn references(from: &Draft, at: usize, size: usize, out: &mut Vec<usize>) -> Result<()> {
    for place in (at..at + size.saturating_sub(POINTER_SIZE - 1)).step_by(POINTER_SIZE) {
        let Some(target) = from.target(place) else { continue };
        if let Some(object) = (0..from.len()).find(|&object| from.at(object).ok() == Some(target)) {
            out.push(object);
            continue;
        }
        let Some((_, row_size)) = list_at(from, target)? else { continue };
        let count = from.list_description(target).map_or(0, |(count, _)| count as usize);
        (0..count).try_for_each(|row| references(from, target + row * row_size, row_size, out))?;
    }
    Ok(())
}
