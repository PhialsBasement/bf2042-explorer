//! Write new EBX files from nothing.
//!
//! A file is objects, then the lists they have, then their text. What each
//! type looks like comes from the game's own type names; its signature and
//! how its lists are described are the same in every file of the game.
use crate::archive::Guid;
use crate::ebx_write::{Draft, ListInfo};
use crate::types::Types;
use crate::{bytes, Error, Result};

const GUID_SIZE: usize = 16;
const COUNT_SIZE: usize = 4;
/// Every file has room for the lists that are empty, in front of the others.
const EMPTY_SIZE: usize = 16;
const TEXT_ALIGNMENT: usize = 16;
const REGION_ALIGNMENT: usize = 16;
/// Says that an object can be seen from other files, or not.
pub(crate) const EXPORTED: u64 = 0xb100_0000_0002;
const INTERNAL: u64 = 0xa000_0000_0002;
/// A list of plain rows has no type.
const NO_TYPE: u16 = u16::MAX;

/// A type the game's files name by id, with its signature.
#[derive(Clone, Copy)]
pub struct Kind {
    /// Its name, or its id in hex where the game does not say.
    pub name: &'static str,
    pub signature: u32,
}

impl Kind {
    pub(crate) fn guid(&self) -> Result<Guid> {
        if let Some(found) = Types::get().by_name(self.name) {
            return found.guid().ok_or_else(|| Error::new(format!("{} has no id", self.name)));
        }
        let id = bytes::from_hex(self.name).and_then(|id| id.try_into().ok());
        id.ok_or_else(|| Error::new(format!("there is no type {}", self.name)))
    }
}

/// A type written as a value: its number in the file, moved up, and this.
pub(crate) const NAMED_TYPE: u64 = 2;
/// Or its flags, with all of these.
pub(crate) const PLAIN_TYPE: u64 = 0xffff_ffff_8000_0000;

/// A type that objects can have.
#[derive(Clone, Copy)]
pub struct Class {
    pub kind: Kind,
    pub size: usize,
    pub alignment: usize,
}

/// How a field's list is described.
#[derive(Clone, Copy)]
pub struct List {
    pub hash: u32,
    pub flags: u16,
    /// What the rows are; none when they are plain numbers or references.
    pub kind: Option<Kind>,
    /// The struct that the field is in, when it is not in the object itself.
    pub inside: Option<Kind>,
    pub alignment: usize,
}

/// A value that leads somewhere, inside an object or a list's row.
#[derive(Clone)]
pub enum Link {
    Object(usize),
    Import(Guid, Guid),
    /// A file that is no EBX, by its id.
    Resource(u64),
    Text(String),
    Empty,
    Rows(List, Vec<Row>),
    /// A type, as a value.
    Type(TypeOf),
    /// A value on its own, whose type is said beside the reference to it.
    Boxed(Box<Boxed>),
}

/// A type of the game's by its name, or a plain one by its flags.
#[derive(Clone, Copy)]
pub enum TypeOf {
    Named(Guid),
    Plain(u16),
}

#[derive(Clone)]
pub struct Boxed {
    pub hash: u32,
    pub flags: u16,
    pub kind: Option<Kind>,
    pub alignment: usize,
    pub value: Row,
}

/// One row of a list: its bytes, and what in it leads elsewhere.
#[derive(Clone, Default)]
pub struct Row {
    pub data: Vec<u8>,
    pub links: Vec<(usize, Link)>,
}

struct Object {
    class: Class,
    guid: Option<Guid>,
    data: Vec<u8>,
    links: Vec<(usize, Link)>,
}

/// A file being made. Objects that other files can see come first.
pub struct NewFile {
    guid: Guid,
    objects: Vec<Object>,
    /// Types that the file has inside others, which it has to name too.
    declared: Vec<Kind>,
    /// The same, for types without a signature.
    declared_values: Vec<Guid>,
}

impl NewFile {
    pub fn new(guid: Guid) -> NewFile {
        NewFile { guid, objects: Vec::new(), declared: Vec::new(), declared_values: Vec::new() }
    }

    /// Add an object; returns its number.
    pub fn add(&mut self, class: Class, guid: Option<Guid>) -> usize {
        let mut data = vec![0; class.size];
        data[16..24].copy_from_slice(&if guid.is_some() { EXPORTED } else { INTERNAL }.to_le_bytes());
        self.objects.push(Object { class, guid, data, links: Vec::new() });
        self.objects.len() - 1
    }

    /// Name a type that some object has inside.
    pub fn declare(&mut self, kind: Kind) {
        self.declared.push(kind);
    }

    pub fn declare_value(&mut self, guid: Guid) {
        self.declared_values.push(guid);
    }

    pub fn put(&mut self, object: usize, at: usize, value: &[u8]) {
        self.objects[object].data[at..at + value.len()].copy_from_slice(value);
    }

    pub fn link(&mut self, object: usize, at: usize, link: Link) {
        let links = &mut self.objects[object].links;
        links.retain(|(known, _)| *known != at);
        links.push((at, link));
    }

    /// The files it refers to, each once, in the order of their ids.
    fn imports(&self) -> Vec<(Guid, Guid)> {
        fn collect(links: &[(usize, Link)], out: &mut Vec<(Guid, Guid)>) {
            for (_, link) in links {
                match link {
                    Link::Import(file, object) => out.push((*file, *object)),
                    Link::Rows(_, rows) => rows.iter().for_each(|row| collect(&row.links, out)),
                    Link::Boxed(boxed) => collect(&boxed.value.links, out),
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        self.objects.iter().for_each(|object| collect(&object.links, &mut out));
        out.sort();
        out.dedup();
        out
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        Layout::default().file(self)
    }
}

#[derive(Default)]
struct Layout {
    body: Vec<u8>,
    kinds: Vec<Guid>,
    signatures: Vec<u32>,
    objects: Vec<u32>,
    pointers: Vec<u32>,
    resources: Vec<u32>,
    imports: Vec<(Guid, Guid)>,
    import_offsets: Vec<u32>,
    lists: Vec<ListInfo>,
    texts: Vec<(usize, String)>,
    /// Values that are still to be written, and what refers to them.
    waiting: Vec<(usize, Boxed)>,
    boxed: Vec<ListInfo>,
    type_offsets: Vec<u32>,
    /// Types written as values, and where.
    type_values: Vec<(usize, Guid)>,
    empty: usize,
}

impl Layout {
    fn kind(&mut self, kind: &Kind) -> Result<usize> {
        let guid = kind.guid()?;
        if let Some(known) = self.kinds.iter().position(|k| *k == guid) {
            return Ok(known);
        }
        self.kinds.push(guid);
        self.signatures.push(kind.signature);
        Ok(self.kinds.len() - 1)
    }

    fn align(&mut self, alignment: usize) {
        self.body.resize(self.body.len().next_multiple_of(alignment), 0);
    }

    fn file(mut self, file: &NewFile) -> Result<Vec<u8>> {
        self.imports = file.imports();
        let exported = file.objects.iter().take_while(|o| o.guid.is_some()).count();
        if file.objects[exported..].iter().any(|o| o.guid.is_some()) {
            return Err(Error::new("objects with an id must come first"));
        }
        // the game looks at the main object, then searches the others by id
        if exported > 1 && !file.objects[1..exported].is_sorted_by_key(|o| o.guid) {
            return Err(Error::new("objects must be in the order of their ids"));
        }
        for object in &file.objects {
            let kind = self.kind(&object.class.kind)?;
            if let Some(guid) = object.guid {
                // the id is right in front of the object
                let place = (self.body.len() + GUID_SIZE).next_multiple_of(object.class.alignment);
                self.body.resize(place - GUID_SIZE, 0);
                self.body.extend(guid);
            }
            self.align(object.class.alignment);
            self.objects.push(self.body.len() as u32);
            self.body.extend(&object.data);
            let at = self.objects[self.objects.len() - 1] as usize;
            self.body[at..at + 8].copy_from_slice(&(kind as u64).to_le_bytes());
        }
        self.align(REGION_ALIGNMENT);
        let lists_at = self.body.len();
        self.empty = lists_at + EMPTY_SIZE;
        self.body.resize(self.empty + EMPTY_SIZE, 0);
        for (number, object) in file.objects.iter().enumerate() {
            let mut links: Vec<&(usize, Link)> = object.links.iter().collect();
            links.sort_by_key(|(at, _)| *at);
            for (at, link) in links {
                self.link(self.objects[number] as usize + at, link)?;
            }
        }
        let mut boxed_at = self.body.len();
        if !self.waiting.is_empty() {
            self.align(REGION_ALIGNMENT);
            boxed_at = self.body.len();
            for (at, boxed) in std::mem::take(&mut self.waiting) {
                self.write_boxed(at, &boxed)?;
            }
        }
        self.align(TEXT_ALIGNMENT);
        let texts_at = self.body.len();
        if self.boxed.is_empty() {
            boxed_at = texts_at;
        }
        // objects' own text comes before the text in their lists, each once
        let (own, listed): (Vec<_>, Vec<_>) = std::mem::take(&mut self.texts).into_iter().partition(|(at, _)| *at < lists_at);
        let mut places = std::collections::HashMap::new();
        for (at, text) in own.into_iter().chain(listed) {
            if let Some(&known) = places.get(&text) {
                self.point(at, known)?;
                continue;
            }
            let place = self.body.len();
            self.point(at, place)?;
            self.body.extend(crate::bytes::from_text(&text));
            self.body.push(0);
            places.insert(text, place);
        }
        for kind in &file.declared {
            self.kind(kind)?;
        }
        // types that are only values come last, and have no signature
        for (at, guid) in std::mem::take(&mut self.type_values) {
            let number = self.kinds.iter().position(|known| *known == guid).unwrap_or_else(|| {
                self.kinds.push(guid);
                self.kinds.len() - 1
            });
            self.write_type(at, (number as u64) << 2 | NAMED_TYPE)?;
        }
        for guid in &file.declared_values {
            if !self.kinds.contains(guid) {
                self.kinds.push(*guid);
            }
        }
        self.pointers.sort();
        self.import_offsets.sort();
        self.type_offsets.sort();
        let regions = [lists_at as u32, boxed_at as u32, texts_at as u32, 0];
        let draft = Draft::from_parts(
            file.guid,
            self.body,
            (self.kinds, self.signatures),
            (exported as u32, self.objects),
            (self.pointers, self.resources),
            (self.imports, self.import_offsets),
            regions,
            (self.lists, self.boxed, self.type_offsets),
        );
        Ok(draft.to_bytes())
    }

    fn point(&mut self, at: usize, to: usize) -> Result<()> {
        let step = i32::try_from(to as i64 - at as i64).map_err(|_| Error::new("the file is too large"))?;
        self.body[at..at + 4].copy_from_slice(&step.to_le_bytes());
        self.pointers.push(at as u32);
        Ok(())
    }

    fn link(&mut self, at: usize, link: &Link) -> Result<()> {
        match link {
            Link::Object(number) => {
                let to = *self.objects.get(*number).ok_or_else(|| Error::new("a reference to no object"))?;
                self.point(at, to as usize)
            }
            Link::Resource(id) => {
                self.body[at..at + 8].copy_from_slice(&id.to_le_bytes());
                self.resources.push(at as u32);
                Ok(())
            }
            Link::Import(file, object) => {
                let known = self.imports.iter().position(|row| *row == (*file, *object));
                let number = known.ok_or_else(|| Error::new("a reference to a file that was not listed"))?;
                self.body[at..at + 8].copy_from_slice(&((number as u64) << 1 | 1).to_le_bytes());
                self.import_offsets.push(at as u32);
                Ok(())
            }
            Link::Text(text) => {
                self.texts.push((at, text.clone()));
                Ok(())
            }
            Link::Empty => self.point(at, self.empty),
            Link::Rows(list, rows) => self.rows(at, list, rows),
            Link::Type(TypeOf::Named(guid)) => {
                self.type_values.push((at, *guid));
                Ok(())
            }
            Link::Type(TypeOf::Plain(flags)) => self.write_type(at, PLAIN_TYPE | *flags as u64),
            Link::Boxed(boxed) => {
                self.waiting.push((at, (**boxed).clone()));
                Ok(())
            }
        }
    }

    fn write_type(&mut self, at: usize, word: u64) -> Result<()> {
        self.body[at..at + 8].copy_from_slice(&word.to_le_bytes());
        self.type_offsets.push(at as u32);
        Ok(())
    }

    fn write_boxed(&mut self, at: usize, boxed: &Boxed) -> Result<()> {
        self.align(boxed.alignment);
        let place = self.body.len();
        self.body.extend(&boxed.value.data);
        self.point(at, place)?;
        let kind = boxed.kind.as_ref().map(|kind| self.kind(kind)).transpose()?;
        self.boxed.push(ListInfo { at: place as u32, count: 1, rest: description(boxed.hash, boxed.flags, kind) });
        boxed.value.links.iter().try_for_each(|(offset, link)| self.link(place + offset, link))
    }

    fn rows(&mut self, at: usize, list: &List, rows: &[Row]) -> Result<()> {
        if rows.is_empty() {
            return self.point(at, self.empty);
        }
        let start = (self.body.len() + COUNT_SIZE).next_multiple_of(list.alignment.max(COUNT_SIZE));
        self.body.resize(start, 0);
        self.body[start - COUNT_SIZE..].copy_from_slice(&(rows.len() as u32).to_le_bytes());
        self.point(at, start)?;
        let kind = list.kind.as_ref().map(|kind| self.kind(kind)).transpose()?;
        list.inside.as_ref().map(|kind| self.kind(kind)).transpose()?;
        self.lists.push(ListInfo { at: start as u32, count: rows.len() as u32, rest: description(list.hash, list.flags, kind) });
        let places: Vec<usize> = rows
            .iter()
            .map(|row| {
                self.body.extend(&row.data);
                self.body.len() - row.data.len()
            })
            .collect();
        for (place, row) in places.into_iter().zip(rows) {
            row.links.iter().try_for_each(|(offset, link)| self.link(place + offset, link))?;
        }
        Ok(())
    }
}

/// How a file describes a list or a boxed value: a hash, flags, and its type.
fn description(hash: u32, flags: u16, kind: Option<usize>) -> [u8; 8] {
    let mut out = [0; 8];
    out[..4].copy_from_slice(&hash.to_le_bytes());
    out[4..6].copy_from_slice(&flags.to_le_bytes());
    out[6..].copy_from_slice(&kind.map_or(NO_TYPE, |kind| kind as u16).to_le_bytes());
    out
}
