//! Change EBX files: set values, copy objects, and make lists longer.
//!
//! Every pointer and offset in the file is listed, so bytes can go in
//! anywhere and all that moved is corrected. The result has the same layout
//! as the game's own files.
use glam::{Mat3, Vec3};

use crate::archive::Guid;
use crate::ebx_new::{Class, Kind, Link, List, Row, EXPORTED};
use crate::ebx::BODY;
use crate::types::{Type, Types};
use crate::{bytes, Error, Result};

/// The first offset counts from BODY; the block itself starts sooner.
const BODY_PADDING: usize = BODY - 0x14;
const ALIGNMENT: usize = 16;
const GUID_SIZE: usize = 16;
/// An array's rows follow their count.
const COUNT_SIZE: usize = 4;
const POINTER_SIZE: usize = 8;
const TRANSFORM_ROW: usize = 16;

/// What the file says about each list in it: where, how long, and its type.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ListInfo {
    pub at: u32,
    pub count: u32,
    pub rest: [u8; 8],
}

#[derive(Clone)]
pub struct Draft {
    form: [u8; 4],
    guid: Guid,
    /// Offsets count from the start of this.
    body: Vec<u8>,
    kinds: Vec<Guid>,
    signatures: Vec<u32>,
    /// This many of the first objects can be seen from other files.
    exported: u32,
    objects: Vec<u32>,
    pointers: Vec<u32>,
    resources: Vec<u32>,
    imports: Vec<(Guid, Guid)>,
    import_offsets: Vec<u32>,
    type_offsets: Vec<u32>,
    /// Where lists, boxed values and text start, then an unknown word.
    regions: [u32; 4],
    lists: Vec<ListInfo>,
    boxed: Vec<ListInfo>,
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, size: usize) -> Result<&'a [u8]> {
        self.at += size;
        bytes::slice(self.data, self.at - size, size)
    }

    fn word(&mut self) -> Result<u32> {
        bytes::u32_le(self.take(4)?, 0)
    }

    fn guid(&mut self) -> Result<Guid> {
        bytes::array(self.take(GUID_SIZE)?, 0)
    }

    fn many<T>(&mut self, read: impl Fn(&mut Self) -> Result<T>) -> Result<Vec<T>> {
        let count = self.word()? as usize;
        if count > self.data.len() {
            return Err(Error::new("EBX count is not plausible"));
        }
        (0..count).map(|_| read(self)).collect()
    }

    fn block(&mut self, name: &[u8; 4]) -> Result<Reader<'a>> {
        if self.take(4)? != name {
            return Err(Error::new(format!("EBX has no {} block here", String::from_utf8_lossy(name))));
        }
        let size = self.word()? as usize;
        let data = self.take(size)?;
        self.at += size % 2;
        Ok(Reader { data, at: 0 })
    }

    fn list_info(&mut self) -> Result<ListInfo> {
        Ok(ListInfo { at: self.word()?, count: self.word()?, rest: bytes::array(self.take(8)?, 0)? })
    }
}

fn words(out: &mut Vec<u8>, rows: &[u32]) {
    out.extend((rows.len() as u32).to_le_bytes());
    out.extend(rows.iter().flat_map(|w| w.to_le_bytes()));
}

fn block(out: &mut Vec<u8>, name: &[u8; 4], data: &[u8]) {
    if out.len() % 2 != 0 {
        out.push(0);
    }
    out.extend(name);
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
}

impl Draft {
    pub fn parse(raw: &[u8]) -> Result<Draft> {
        let mut file = Reader { data: raw, at: 0 };
        if file.take(4)? != b"RIFF" {
            return Err(Error::new("not an EBX file"));
        }
        file.word()?;
        let form = bytes::array(file.take(4)?, 0)?;
        let body = file.block(b"EBXD")?.data;
        let mut fix = file.block(b"EFIX")?;
        let mut extra = file.block(b"EBXX")?;
        let guid = fix.guid()?;
        let kinds = fix.many(Reader::guid)?;
        let signatures = fix.many(Reader::word)?;
        let exported = fix.word()?;
        let objects = fix.many(Reader::word)?;
        let pointers = fix.many(Reader::word)?;
        let resources = fix.many(Reader::word)?;
        let imports = fix.many(|r| Ok((r.guid()?, r.guid()?)))?;
        let import_offsets = fix.many(Reader::word)?;
        let type_offsets = fix.many(Reader::word)?;
        let regions = [fix.word()?, fix.word()?, fix.word()?, fix.word()?];
        let (lists, boxed) = (extra.word()?, extra.word()?);
        let mut infos = |count: u32| (0..count).map(|_| extra.list_info()).collect::<Result<Vec<_>>>();
        Ok(Draft {
            form,
            guid,
            body: body.get(BODY_PADDING..).ok_or_else(|| Error::new("EBX has no body"))?.to_vec(),
            kinds,
            signatures,
            exported,
            objects,
            pointers,
            resources,
            imports,
            import_offsets,
            type_offsets,
            regions,
            lists: infos(lists)?,
            boxed: infos(boxed)?,
        })
    }

    /// A file made from nothing; see `ebx_new`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_parts(
        guid: Guid,
        body: Vec<u8>,
        (kinds, signatures): (Vec<Guid>, Vec<u32>),
        (exported, objects): (u32, Vec<u32>),
        (pointers, resources): (Vec<u32>, Vec<u32>),
        (imports, import_offsets): (Vec<(Guid, Guid)>, Vec<u32>),
        regions: [u32; 4],
        (lists, boxed, type_offsets): (Vec<ListInfo>, Vec<ListInfo>, Vec<u32>),
    ) -> Draft {
        Draft {
            form: *b"EBX\0",
            guid,
            body,
            kinds,
            signatures,
            exported,
            objects,
            pointers,
            resources,
            imports,
            import_offsets,
            type_offsets,
            regions,
            lists,
            boxed,
        }
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut fix = self.guid.to_vec();
        fix.extend((self.kinds.len() as u32).to_le_bytes());
        fix.extend(self.kinds.as_flattened());
        words(&mut fix, &self.signatures);
        fix.extend(self.exported.to_le_bytes());
        words(&mut fix, &self.objects);
        words(&mut fix, &self.pointers);
        words(&mut fix, &self.resources);
        fix.extend((self.imports.len() as u32).to_le_bytes());
        fix.extend(self.imports.iter().flat_map(|(file, object)| [*file, *object]).flatten());
        words(&mut fix, &self.import_offsets);
        words(&mut fix, &self.type_offsets);
        fix.extend(self.regions.iter().flat_map(|w| w.to_le_bytes()));

        let mut extra = Vec::new();
        extra.extend((self.lists.len() as u32).to_le_bytes());
        extra.extend((self.boxed.len() as u32).to_le_bytes());
        for info in self.lists.iter().chain(&self.boxed) {
            extra.extend(info.at.to_le_bytes());
            extra.extend(info.count.to_le_bytes());
            extra.extend(info.rest);
        }

        let mut out = b"RIFF\0\0\0\0".to_vec();
        out.extend(self.form);
        block(&mut out, b"EBXD", &[&[0; BODY_PADDING], self.body.as_slice()].concat());
        block(&mut out, b"EFIX", &fix);
        block(&mut out, b"EBXX", &extra);
        let size = out.len() as u32 - 8;
        out[4..8].copy_from_slice(&size.to_le_bytes());
        out
    }

    /// Every type in the file, by its id, and its signature.
    pub fn types(&self) -> impl Iterator<Item = (Guid, u32)> + '_ {
        self.kinds.iter().copied().zip(self.signatures.iter().copied())
    }

    /// How the file describes the list whose rows start here.
    pub fn list_description(&self, start: usize) -> Option<(u32, [u8; 8])> {
        self.lists.iter().find(|l| l.at as usize == start).map(|l| (l.count, l.rest))
    }

    pub fn len(&self) -> usize {
        self.objects.len()
    }

    pub fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }

    /// Where an object starts.
    pub fn at(&self, object: usize) -> Result<usize> {
        self.objects.get(object).map(|&at| at as usize).ok_or_else(|| Error::new("no such object"))
    }

    pub fn kind(&self, object: usize) -> Option<&'static Type> {
        let number = bytes::u64_le(&self.body, self.at(object).ok()?).ok()?;
        Types::get().by_guid(self.kinds.get(number as usize)?)
    }

    /// Where an object keeps one of its fields.
    pub fn field(&self, object: usize, name: &str) -> Result<usize> {
        let at = self.at(object)?;
        let kind = self.kind(object).ok_or_else(|| Error::new("object has no known type"))?;
        let fields = Types::get().fields(kind);
        let found = fields.iter().find(|f| f.name == name && f.offset > 0);
        Ok(at + found.ok_or_else(|| Error::new(format!("{} has no {name}", kind.name)))?.offset)
    }

    pub fn read(&self, at: usize, size: usize) -> Result<&[u8]> {
        bytes::slice(&self.body, at, size)
    }

    /// Plain values only; pointers have calls of their own.
    pub fn put(&mut self, at: usize, data: &[u8]) -> Result<()> {
        bytes::slice(&self.body, at, data.len())?;
        self.body[at..at + data.len()].copy_from_slice(data);
        Ok(())
    }

    pub fn put_transform(&mut self, at: usize, turn: Mat3, place: Vec3) -> Result<()> {
        for (row, value) in [turn.x_axis, turn.y_axis, turn.z_axis, place].into_iter().enumerate() {
            self.put(at + row * TRANSFORM_ROW, bytemuck::bytes_of(&value.to_array()))?;
        }
        Ok(())
    }

    pub fn transform(&self, at: usize) -> Result<(Mat3, Vec3)> {
        let row = |i: usize| {
            let at = at + i * TRANSFORM_ROW;
            Ok::<_, Error>(Vec3::new(
                bytes::f32_le(&self.body, at)?,
                bytes::f32_le(&self.body, at + 4)?,
                bytes::f32_le(&self.body, at + 8)?,
            ))
        };
        Ok((Mat3::from_cols(row(0)?, row(1)?, row(2)?), row(3)?))
    }

    /// The signature of an object's type, as this file has it.
    pub fn signature(&self, object: usize) -> Result<u32> {
        let number = bytes::u64_le(&self.body, self.at(object)?)? as usize;
        self.signatures.get(number).copied().ok_or_else(|| Error::new("an object has no type"))
    }

    /// A type by its number in this file, and that type's signature.
    pub fn type_at(&self, number: usize) -> Option<(Guid, u32)> {
        Some((*self.kinds.get(number)?, *self.signatures.get(number)?))
    }

    /// Whether a type's number in this file is written here.
    pub fn is_type_at(&self, at: usize) -> bool {
        self.type_offsets.contains(&(at as u32))
    }

    /// How many types the file names. Those that are only values have no
    /// signature and come last.
    pub fn type_count(&self) -> usize {
        self.kinds.len()
    }

    /// The ids of all types that the file names, also of those that are values.
    pub fn type_ids(&self) -> &[Guid] {
        &self.kinds
    }

    pub fn type_guid(&self, number: usize) -> Option<Guid> {
        self.kinds.get(number).copied()
    }

    pub fn resource_at(&self, at: usize) -> bool {
        self.resources.binary_search(&(at as u32)).is_ok()
    }

    pub fn text(&self, at: usize) -> Result<String> {
        bytes::text(&self.body, at)
    }

    /// What a pointer points at.
    pub fn target(&self, at: usize) -> Option<usize> {
        self.pointers.binary_search(&(at as u32)).ok()?;
        at.checked_add_signed(bytes::i32_le(&self.body, at).ok()? as isize)
    }

    /// Make the pointer at one place lead to another.
    pub fn point(&mut self, at: usize, to: usize) -> Result<()> {
        self.unlink(at)?;
        self.write_step(at, to)?;
        insert_sorted(&mut self.pointers, at as u32);
        Ok(())
    }

    /// Make a reference lead to an object in another file.
    pub fn import(&mut self, at: usize, file: Guid, object: Guid) -> Result<()> {
        self.unlink(at)?;
        let known = self.imports.iter().position(|row| *row == (file, object));
        let number = known.unwrap_or_else(|| {
            self.imports.push((file, object));
            self.imports.len() - 1
        });
        self.put(at, &((number as u64) << 1 | 1).to_le_bytes())?;
        insert_sorted(&mut self.import_offsets, at as u32);
        Ok(())
    }

    /// Clear a reference.
    pub fn unlink(&mut self, at: usize) -> Result<()> {
        self.put(at, &[0; POINTER_SIZE])?;
        self.pointers.retain(|&row| row != at as u32);
        self.import_offsets.retain(|&row| row != at as u32);
        Ok(())
    }

    fn write_step(&mut self, at: usize, to: usize) -> Result<()> {
        let step = i32::try_from(to as i64 - at as i64).map_err(|_| Error::new("EBX is too large"))?;
        self.put(at, &step.to_le_bytes())
    }

    /// Open a gap of whole 16 byte rows; everything behind it moves.
    fn open(&mut self, at: usize, size: usize) -> Result<()> {
        if size % ALIGNMENT != 0 || at > self.body.len() {
            return Err(Error::new("EBX cannot grow there"));
        }
        let links: Vec<(usize, usize)> =
            self.pointers.iter().filter_map(|&p| Some((p as usize, self.target(p as usize)?))).collect();
        self.body.splice(at..at, std::iter::repeat_n(0, size));
        let moved = |old: usize| if old >= at { old + size } else { old };
        let shift = |rows: &mut [u32]| rows.iter_mut().for_each(|row| *row = moved(*row as usize) as u32);
        shift(&mut self.objects);
        shift(&mut self.pointers);
        shift(&mut self.resources);
        shift(&mut self.import_offsets);
        shift(&mut self.type_offsets);
        shift(&mut self.regions[..3]);
        for info in self.lists.iter_mut().chain(&mut self.boxed) {
            info.at = moved(info.at as usize) as u32;
        }
        for (from, to) in links {
            self.write_step(moved(from), moved(to))?;
        }
        Ok(())
    }

    /// The rows of the list a field points at: where, and how many.
    pub fn list(&self, field: usize) -> Result<(usize, usize)> {
        let start = self.target(field).ok_or_else(|| Error::new("the field holds no list"))?;
        let count = start.checked_sub(COUNT_SIZE).ok_or_else(|| Error::new("the list has no count"))?;
        Ok((start, bytes::u32_le(&self.body, count)? as usize))
    }

    /// Add empty rows to the end of a list; returns where they start.
    /// The list must not be empty, as all empty ones share one place.
    pub fn grow(&mut self, field: usize, extra: usize, row_size: usize) -> Result<usize> {
        let count = self.list(field)?.1;
        self.grow_at(field, count, extra, row_size)
    }

    /// Add empty rows in front of row number `before`. Rows that have to move
    /// must be of whole 16 byte pieces.
    pub fn grow_at(&mut self, field: usize, before: usize, extra: usize, row_size: usize) -> Result<usize> {
        let (start, count) = self.list(field)?;
        if count == 0 {
            return Err(Error::new("an empty list cannot grow in place"));
        }
        if before > count || (before < count && !(extra * row_size).is_multiple_of(ALIGNMENT)) {
            return Err(Error::new("a list cannot grow there"));
        }
        let place = start + before * row_size;
        self.open(place, (extra * row_size).next_multiple_of(ALIGNMENT))?;
        let total = (count + extra) as u32;
        self.put(start - COUNT_SIZE, &total.to_le_bytes())?;
        for info in self.lists.iter_mut().filter(|l| l.at as usize == start) {
            info.count = total;
        }
        Ok(place)
    }

    /// Take rows out of a list. The space they had stays behind, unused.
    pub fn keep_rows(&mut self, field: usize, row_size: usize, keep: &dyn Fn(&Draft, usize) -> bool) -> Result<()> {
        let (start, count) = self.list(field)?;
        let kept: Vec<usize> = (0..count).map(|row| start + row * row_size).filter(|&at| keep(self, at)).collect();
        if kept.len() == count {
            return Ok(());
        }
        let old = self.clone();
        let end = start + count * row_size;
        self.put(start, &vec![0; end - start])?;
        let inside = |at: &u32| (start..end).contains(&(*at as usize));
        for rows in [&mut self.pointers, &mut self.import_offsets, &mut self.resources, &mut self.type_offsets] {
            rows.retain(|at| !inside(at));
        }
        for (row, from) in kept.iter().copied().enumerate() {
            let to = start + row * row_size;
            self.put(to, old.read(from, row_size)?)?;
            let moved = |rows: &[u32]| -> Vec<u32> {
                rows.iter().filter(|&&at| (from..from + row_size).contains(&(at as usize))).map(|at| at - from as u32 + to as u32).collect()
            };
            for at in moved(&old.pointers) {
                let place = at as usize - to + from;
                let target = old.target(place).ok_or_else(|| Error::new("a pointer leads nowhere"))?;
                self.point(at as usize, target)?;
            }
            for (rows, known) in [(&mut self.import_offsets, &old.import_offsets), (&mut self.resources, &old.resources), (&mut self.type_offsets, &old.type_offsets)] {
                moved(known).into_iter().for_each(|at| insert_sorted(rows, at));
            }
        }
        let total = kept.len() as u32;
        self.put(start - COUNT_SIZE, &total.to_le_bytes())?;
        self.lists.iter_mut().filter(|l| l.at as usize == start).for_each(|info| info.count = total);
        Ok(())
    }

    /// Clear all references to files that `is_there` does not have, and forget
    /// files that nothing refers to any more.
    pub fn forget_files(&mut self, is_there: &dyn Fn(&Guid) -> bool) -> Result<()> {
        for at in self.references() {
            if self.imported(at).is_some_and(|(file, _)| !is_there(&file)) {
                self.unlink(at)?;
            }
        }
        let old = std::mem::take(&mut self.imports);
        let places = self.references();
        let used = places.iter().map(|&at| {
            let number = (bytes::u64_le(&self.body, at)? >> 1) as usize;
            old.get(number).copied().ok_or_else(|| Error::new("a reference to a file that is not listed"))
        });
        let used = used.collect::<Result<Vec<_>>>()?;
        self.imports = used.clone();
        self.imports.sort();
        self.imports.dedup();
        for (at, import) in places.into_iter().zip(used) {
            let number = self.imports.binary_search(&import).map_err(|_| Error::new("a file was lost"))?;
            self.put(at, &((number as u64) << 1 | 1).to_le_bytes())?;
        }
        Ok(())
    }

    /// The files that this one needs, by id.
    pub fn needs(&self) -> impl Iterator<Item = &(Guid, Guid)> {
        self.imports.iter()
    }

    /// The number of a type, which is added when the file has not had it yet.
    pub fn type_number(&mut self, kind: &Kind) -> Result<usize> {
        let guid = kind.guid()?;
        if let Some(known) = self.kinds.iter().position(|k| *k == guid) {
            return Ok(known);
        }
        self.kinds.push(guid);
        self.signatures.push(kind.signature);
        Ok(self.kinds.len() - 1)
    }

    /// Fill in what in some bytes leads elsewhere. `at` is where they are.
    fn follow(&mut self, at: usize, links: &[(usize, Link)]) -> Result<()> {
        let mut links: Vec<_> = links.to_vec();
        links.sort_by_key(|(offset, _)| *offset);
        // lists move what is behind them, but never what is in front
        for (offset, link) in links {
            let at = at + offset;
            match link {
                Link::Object(number) => self.point(at, self.at(number)?)?,
                Link::Import(file, object) => self.import(at, file, object)?,
                Link::Empty => self.point(at, self.empty_place()?)?,
                Link::Text(text) => {
                    let place = self.body.len();
                    self.body.extend(bytes::from_text(&text));
                    self.body.push(0);
                    self.point(at, place)?;
                }
                Link::Rows(list, rows) if rows.is_empty() => {
                    let _ = list;
                    self.point(at, self.empty_place()?)?;
                }
                Link::Rows(list, rows) => self.new_list(at, &list, &rows)?,
                Link::Type(_) | Link::Boxed(_) => return Err(Error::new("a value with its type cannot be added to a file that exists")),
                Link::Resource(_) => return Err(Error::new("a resource cannot be added to a file that exists")),
            }
        }
        Ok(())
    }

    /// Where all the lists with nothing in them are.
    pub fn empty_place(&self) -> Result<usize> {
        let place = self.regions[0] as usize + ALIGNMENT;
        let count = place - COUNT_SIZE;
        if bytes::u32_le(&self.body, count)? != 0 || self.lists.iter().any(|l| l.at as usize == place) {
            return Err(Error::new("the file has no empty list where one should be"));
        }
        Ok(place)
    }

    /// Give a field a new list.
    pub fn new_list(&mut self, field: usize, list: &List, rows: &[Row]) -> Result<()> {
        let data: Vec<u8> = rows.iter().flat_map(|row| row.data.iter().copied()).collect();
        let kind = list.kind.as_ref().map(|kind| self.type_number(kind)).transpose()?;
        list.inside.as_ref().map(|kind| self.type_number(kind)).transpose()?;
        // behind all lists, on a whole row, so that nothing else has to move
        let gap = (self.regions[1] as usize).next_multiple_of(ALIGNMENT);
        if field >= gap {
            return Err(Error::new("a list's field must be in front of it"));
        }
        self.open(gap, (ALIGNMENT + data.len()).next_multiple_of(ALIGNMENT))?;
        let place = gap + ALIGNMENT;
        self.put(place - COUNT_SIZE, &(rows.len() as u32).to_le_bytes())?;
        self.put(place, &data)?;
        let mut rest = [0; 8];
        rest[..4].copy_from_slice(&list.hash.to_le_bytes());
        rest[4..6].copy_from_slice(&list.flags.to_le_bytes());
        rest[6..].copy_from_slice(&kind.map_or(u16::MAX, |k| k as u16).to_le_bytes());
        let number = self.lists.partition_point(|l| (l.at as usize) < place);
        self.lists.insert(number, ListInfo { at: place as u32, count: rows.len() as u32, rest });
        self.point(field, place)?;
        let mut at = place;
        for row in rows {
            self.follow(at, &row.links)?;
            at += row.data.len();
        }
        Ok(())
    }

    /// Write a row that a list was made longer for.
    pub fn put_row(&mut self, at: usize, row: &Row) -> Result<()> {
        self.put(at, &row.data)?;
        self.follow(at, &row.links)
    }

    /// The number that a new object with this id gets. Behind its main object a
    /// file has its objects by id, as the game searches them.
    fn number_for(&self, guid: &Guid) -> Result<usize> {
        let exported = self.exported as usize;
        if exported == 0 {
            return Err(Error::new("the file has no object to add one behind"));
        }
        if self.number_of(guid).is_some() {
            return Err(Error::new("the file has an object with this id"));
        }
        Ok((1..exported).find(|&object| self.object_guid(object).is_some_and(|known| known > *guid)).unwrap_or(exported))
    }

    /// Where there is room for a new object with this number, and its id.
    fn gap_for(&self, number: usize) -> Result<usize> {
        if number < self.exported as usize {
            return Ok(self.at(number)? - GUID_SIZE);
        }
        let last = number - 1;
        Ok((self.at(last)? + self.size(last)?).next_multiple_of(ALIGNMENT))
    }

    /// The number of the object with an id.
    pub fn number_of(&self, guid: &Guid) -> Option<usize> {
        (0..self.exported as usize).find(|&object| self.object_guid(object) == Some(*guid))
    }

    /// Add an object that other files can see. Returns its number; the
    /// objects behind it move up by one.
    pub fn insert(&mut self, class: &Class, guid: Guid, row: &Row) -> Result<usize> {
        let kind = self.type_number(&class.kind)?;
        let number = self.number_for(&guid)?;
        let gap = self.gap_for(number)?;
        self.open(gap, (GUID_SIZE + class.size).next_multiple_of(ALIGNMENT))?;
        let place = gap + GUID_SIZE;
        self.put(gap, &guid)?;
        self.put(place, &row.data)?;
        self.put(place, &(kind as u64).to_le_bytes())?;
        self.put(place + 16, &EXPORTED.to_le_bytes())?;
        self.objects.insert(number, place as u32);
        self.exported += 1;
        self.follow(place, &row.links)?;
        Ok(number)
    }

    /// Every place that refers to another file.
    pub fn references(&self) -> Vec<usize> {
        self.import_offsets.iter().map(|&at| at as usize).collect()
    }

    /// What a reference to another file leads to.
    pub fn imported(&self, at: usize) -> Option<(Guid, Guid)> {
        self.import_offsets.binary_search(&(at as u32)).ok()?;
        self.imports.get((bytes::u64_le(&self.body, at).ok()? >> 1) as usize).copied()
    }

    pub fn guid(&self) -> Guid {
        self.guid
    }

    /// Let this be a file of its own, such as a second copy of one.
    pub fn set_guid(&mut self, guid: Guid) {
        self.guid = guid;
    }

    /// The file's layout as text, for finding out how the game lays files out.
    pub fn layout(&self) -> String {
        let name = |guid: &Guid| Types::get().by_guid(guid).map_or(bytes::hex(guid), |kind| format!("{}({})", kind.name, kind.size));
        let info = |list: &ListInfo| format!("{}x{} {}", list.at, list.count, bytes::hex(&list.rest));
        format!(
            "types {:?}\nobjects {:?} exported {}\npointers {:?}\nresources {:?}\nimports {} at {:?}\ntype places {:?}\nregions {:?} body {}\nlists {:?}\nboxed {:?}",
            self.kinds.iter().map(name).collect::<Vec<_>>(),
            self.objects.iter().zip(0..).map(|(at, object)| format!("{at}:{}", self.kind(object).map_or("?", |kind| &kind.name))).collect::<Vec<_>>(),
            self.exported,
            self.pointers.iter().map(|&at| format!("{at}>{}", self.target(at as usize).unwrap_or(0))).collect::<Vec<_>>(),
            self.resources, self.imports.len(), self.import_offsets, self.type_offsets, self.regions, self.body.len(),
            self.lists.iter().map(info).collect::<Vec<_>>(),
            self.boxed.iter().map(info).collect::<Vec<_>>(),
        )
    }

    /// The parts in which two files differ, for tests.
    pub fn differences(&self, other: &Draft) -> Vec<&'static str> {
        let parts = [
            ("types", self.kinds != other.kinds),
            ("signatures", self.signatures != other.signatures),
            ("exported", self.exported != other.exported),
            ("objects", self.objects != other.objects),
            ("pointers", self.pointers != other.pointers),
            ("resources", self.resources != other.resources),
            ("imports", self.imports != other.imports),
            ("import places", self.import_offsets != other.import_offsets),
            ("type places", self.type_offsets != other.type_offsets),
            ("regions", self.regions != other.regions),
            ("lists", self.lists != other.lists),
            ("boxed", self.boxed != other.boxed),
            ("body size", self.body.len() != other.body.len()),
            ("body", self.body != other.body),
        ];
        parts.into_iter().filter(|(_, differs)| *differs).map(|(name, _)| name).collect()
    }

    /// How a boxed value is described: one that has its type with it.
    pub fn boxed_description(&self, start: usize) -> Option<(u32, [u8; 8])> {
        self.boxed.iter().find(|value| value.at as usize == start).map(|value| (value.count, value.rest))
    }

    /// Where the boxed values and the text start.
    pub fn regions(&self) -> (usize, usize) {
        (self.regions[1] as usize, self.regions[2] as usize)
    }

    pub fn boxed_starts(&self) -> impl Iterator<Item = usize> + '_ {
        self.boxed.iter().map(|value| value.at as usize)
    }

    /// Where every list with something in it starts.
    pub fn list_starts(&self) -> impl Iterator<Item = usize> + '_ {
        self.lists.iter().map(|list| list.at as usize)
    }

    /// Where the list behind this one starts, or whatever follows all lists.
    pub fn behind_list(&self, start: usize) -> usize {
        let next = self.lists.iter().map(|list| list.at as usize).filter(|&at| at > start).min();
        next.unwrap_or(self.regions[1] as usize)
    }

    /// Bytes an object takes, without the id in front of the next one. The
    /// type data leaves out the end of some types.
    pub fn size(&self, object: usize) -> Result<usize> {
        let at = self.at(object)?;
        let next = self.objects.get(object + 1).copied().unwrap_or(self.regions[0]) as usize;
        let id = if object + 1 < self.exported as usize { GUID_SIZE } else { 0 };
        next.checked_sub(at + id).ok_or_else(|| Error::new("objects are out of order"))
    }

    pub fn object_guid(&self, object: usize) -> Option<Guid> {
        let at = self.at(object).ok()?.checked_sub(GUID_SIZE)?;
        (object < self.exported as usize).then(|| bytes::array(&self.body, at).ok()).flatten()
    }

    /// Copy an exported object, under an id of its own. The copy refers to
    /// all that the first one does. Its number is returned; the objects
    /// behind it move up by one.
    pub fn copy(&mut self, object: usize, guid: Guid) -> Result<usize> {
        if object >= self.exported as usize {
            return Err(Error::new("only exported objects can be copied"));
        }
        let (from, size) = (self.at(object)?, self.size(object)?);
        let number = self.number_for(&guid)?;
        let gap = self.gap_for(number)?;
        let place = gap + GUID_SIZE;
        let data = self.read(from, size)?.to_vec();
        // objects start on whole rows, so the gap has to be of whole rows too
        self.open(gap, GUID_SIZE + size.next_multiple_of(ALIGNMENT))?;
        let from = self.at(object)?;
        self.put(gap, &guid)?;
        self.put(place, &data)?;
        self.objects.insert(number, place as u32);
        self.exported += 1;
        let inside = |row: &&u32| (from..from + size).contains(&(**row as usize));
        let pointers: Vec<u32> = self.pointers.iter().filter(inside).copied().collect();
        for old in pointers {
            let to = self.target(old as usize).ok_or_else(|| Error::new("a pointer leads nowhere"))?;
            let new = place + old as usize - from;
            self.write_step(new, to)?;
            insert_sorted(&mut self.pointers, new as u32);
        }
        for rows in [&mut self.import_offsets, &mut self.resources, &mut self.type_offsets] {
            let copies: Vec<u32> = rows.iter().filter(inside).map(|old| old - from as u32 + place as u32).collect();
            copies.into_iter().for_each(|row| insert_sorted(rows, row));
        }
        Ok(number)
    }
}

fn insert_sorted(rows: &mut Vec<u32>, row: u32) {
    if let Err(place) = rows.binary_search(&row) {
        rows.insert(place, row);
    }
}
