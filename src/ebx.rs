//! EBX, the game's data files: typed objects that point at each other.
use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use crate::archive::Guid;
use crate::types::{Field, Type, Types};
use crate::{bytes, Error, Result};

/// Offsets inside a file count from here.
pub const BODY: usize = 0x20;
const DEPTH_LIMIT: usize = 24;
const ARRAY_LIMIT: usize = 1 << 20;
const GUESS_LIMIT: u32 = 4096;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Empty,
    Bool(bool),
    Int(i128),
    Float(f64),
    Text(String),
    /// Another object in this file.
    Object(usize),
    /// An object in another file: that file's id, then the object's.
    Import(Guid, Guid),
    List(Vec<Value>),
    Struct(Vec<(String, Value)>),
    /// Bytes whose type the game does not record.
    Raw(u64),
    Data { at: usize, count: u32 },
}

impl Value {
    pub fn is_empty(&self) -> bool {
        match self {
            Value::Empty => true,
            Value::Text(text) => text.is_empty(),
            Value::List(rows) => rows.is_empty(),
            _ => false,
        }
    }
}

pub struct Object {
    pub kind: Option<&'static Type>,
    pub fields: Vec<(String, Value)>,
}

pub struct Ebx {
    pub guid: Guid,
    body: Vec<u8>,
    kinds: Vec<Guid>,
    objects: Vec<usize>,
    order: HashMap<usize, usize>,
    pointers: HashSet<usize>,
    imports: Vec<(Guid, Guid)>,
    import_offsets: HashSet<usize>,
}

enum Link {
    Target(usize),
    Value(Value),
    None,
}

struct Fixup<'a> {
    data: &'a [u8],
    at: usize,
}

impl Fixup<'_> {
    fn guid(&mut self) -> Result<Guid> {
        self.at += 16;
        bytes::array(self.data, self.at - 16)
    }

    fn count(&mut self) -> Result<usize> {
        self.at += 4;
        let count = bytes::u32_le(self.data, self.at - 4)? as usize;
        if count > self.data.len() {
            return Err(Error::new("EBX count is not plausible"));
        }
        Ok(count)
    }

    fn words(&mut self) -> Result<Vec<usize>> {
        (0..self.count()?)
            .map(|_| {
                self.at += 4;
                Ok(bytes::u32_le(self.data, self.at - 4)? as usize)
            })
            .collect()
    }
}

impl Ebx {
    pub fn parse(raw: &[u8]) -> Result<Ebx> {
        let mark = raw
            .windows(4)
            .position(|w| w == b"EFIX")
            .ok_or_else(|| Error::new("EBX has no fixup block"))?;
        let size = bytes::u32_le(raw, mark + 4)? as usize;
        let mut fix = Fixup { data: bytes::slice(raw, mark + 8, size)?, at: 0 };
        let guid = fix.guid()?;
        let kinds = (0..fix.count()?).map(|_| fix.guid()).collect::<Result<_>>()?;
        let _signatures = fix.words()?;
        let _exported = fix.count()?;
        let objects = fix.words()?;
        let pointers = fix.words()?.into_iter().collect();
        let _resources = fix.words()?;
        let imports = (0..fix.count()?)
            .map(|_| Ok((fix.guid()?, fix.guid()?)))
            .collect::<Result<_>>()?;
        let import_offsets = fix.words()?.into_iter().collect();
        Ok(Ebx {
            guid,
            body: raw.get(BODY..).unwrap_or_default().to_vec(),
            kinds,
            order: objects.iter().enumerate().map(|(i, &at)| (at, i)).collect(),
            objects,
            pointers,
            imports,
            import_offsets,
        })
    }

    /// The type id of the file's main object.
    pub fn main_kind(&self) -> Option<Guid> {
        self.kind_id(*self.objects.first()?)
    }

    pub fn len(&self) -> usize {
        self.objects.len()
    }

    pub fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }

    fn kind_id(&self, at: usize) -> Option<Guid> {
        let index = bytes::u64_le(&self.body, at).ok()?;
        self.kinds.get(usize::try_from(index).ok()?).copied()
    }

    pub fn kind(&self, object: usize) -> Option<&'static Type> {
        let at = *self.objects.get(object)?;
        Types::get().by_guid(&self.kind_id(at)?)
    }

    pub fn object(&self, index: usize) -> Object {
        let kind = self.kind(index);
        let fields = match (kind, self.objects.get(index)) {
            (Some(kind), Some(&at)) => self.fields(kind, at, 0),
            _ => Vec::new(),
        };
        Object { kind, fields }
    }

    /// The files this one refers to.
    pub fn imports(&self) -> &[(Guid, Guid)] {
        &self.imports
    }

    /// Raw rows of an array the exe leaves untyped, by field offset.
    pub fn rows(&self, object: usize, field: usize, size: usize) -> Result<Vec<&[u8]>> {
        let at = self.objects.get(object).ok_or_else(|| Error::new("no such object"))? + field;
        let Link::Target(start) = self.link(at) else { return Ok(Vec::new()) };
        let count = self.count_before(start).unwrap_or(0) as usize;
        (0..count).map(|i| bytes::slice(&self.body, start + i * size, size)).collect()
    }

    fn count_before(&self, start: usize) -> Option<u32> {
        bytes::u32_le(&self.body, start.checked_sub(4)?).ok()
    }

    fn link(&self, at: usize) -> Link {
        if self.import_offsets.contains(&at) {
            let import = bytes::u64_le(&self.body, at)
                .ok()
                .and_then(|word| self.imports.get((word >> 1) as usize));
            return match import {
                Some(&(file, object)) => Link::Value(Value::Import(file, object)),
                None => Link::None,
            };
        }
        if !self.pointers.contains(&at) {
            return Link::None;
        }
        let Ok(step) = bytes::i32_le(&self.body, at) else { return Link::None };
        match at.checked_add_signed(step as isize) {
            Some(to) => match self.order.get(&to) {
                Some(&object) => Link::Value(Value::Object(object)),
                None => Link::Target(to),
            },
            None => Link::None,
        }
    }

    fn fields(&self, of: &Type, at: usize, depth: usize) -> Vec<(String, Value)> {
        if depth > DEPTH_LIMIT {
            return Vec::new();
        }
        Types::get()
            .fields(of)
            .into_iter()
            // the exe keeps a blank row for every field it stripped
            .filter(|f| f.hash != "00000000" && !(f.kind.is_empty() && f.offset == 0))
            .filter(|f| at + f.offset + 8 <= self.body.len())
            .map(|f| (f.name.clone(), self.field(f, at + f.offset, depth)))
            .collect()
    }

    fn field(&self, field: &Field, at: usize, depth: usize) -> Value {
        if field.kind.is_empty() {
            return self.untyped(at);
        }
        if field.array {
            return self.array(&field.kind, at, depth);
        }
        self.value(&field.kind, at, depth)
    }

    fn array(&self, kind: &str, at: usize, depth: usize) -> Value {
        let Link::Target(start) = self.link(at) else { return Value::List(Vec::new()) };
        let count = self.count_before(start).unwrap_or(0) as usize;
        let step = width(kind);
        if count > ARRAY_LIMIT || start + count * step > self.body.len() {
            return Value::Data { at: start, count: count as u32 };
        }
        Value::List((0..count).map(|i| self.value(kind, start + i * step, depth + 1)).collect())
    }

    fn value(&self, kind: &str, at: usize, depth: usize) -> Value {
        if let Some(value) = self.plain(kind, at) {
            return value;
        }
        if kind == "CString" {
            return match self.link(at) {
                Link::Target(to) => Value::Text(bytes::text(&self.body, to).unwrap_or_default()),
                _ => Value::Text(String::new()),
            };
        }
        if let Some(found) = Types::get().by_name(kind) {
            if found.is_enum() {
                let number = bytes::i32_le(&self.body, at).unwrap_or(0);
                return match found.label(number) {
                    Some(label) => Value::Text(label.to_owned()),
                    None => Value::Int(number as i128),
                };
            }
            if found.is_struct() {
                return Value::Struct(self.fields(found, at, depth + 1));
            }
        }
        if let "Vec2" | "Vec3" | "Vec4" = kind {
            let count = (kind.as_bytes()[3] - b'0') as usize;
            return Value::List(
                (0..count)
                    .map(|i| Value::Float(bytes::f32_le(&self.body, at + 4 * i).unwrap_or(0.0) as f64))
                    .collect(),
            );
        }
        self.reference(at)
    }

    fn reference(&self, at: usize) -> Value {
        match self.link(at) {
            Link::Value(value) => value,
            Link::Target(to) => Value::Data { at: to, count: self.count_before(to).unwrap_or(0) },
            Link::None => match bytes::u64_le(&self.body, at) {
                Ok(0) | Err(_) => Value::Empty,
                Ok(raw) => Value::Raw(raw),
            },
        }
    }

    /// A list of references looks the same however its type was stripped.
    fn untyped(&self, at: usize) -> Value {
        let Link::Target(start) = self.link(at) else { return self.reference(at) };
        let count = self.count_before(start).unwrap_or(0);
        let is_list = (1..GUESS_LIMIT).contains(&count)
            && (0..count as usize).all(|i| {
                let row = start + 8 * i;
                self.pointers.contains(&row) || self.import_offsets.contains(&row)
            });
        if !is_list {
            return Value::Data { at: start, count };
        }
        Value::List((0..count as usize).map(|i| self.reference(start + 8 * i)).collect())
    }

    fn plain(&self, kind: &str, at: usize) -> Option<Value> {
        let b = &self.body;
        let value = match kind {
            "Boolean" => bytes::array::<1>(b, at).map(|v| Value::Bool(v[0] != 0)),
            "Int8" => bytes::array::<1>(b, at).map(|v| Value::Int(v[0] as i8 as i128)),
            "UInt8" => bytes::array::<1>(b, at).map(|v| Value::Int(v[0] as i128)),
            "Int16" => bytes::u16_le(b, at).map(|v| Value::Int(v as i16 as i128)),
            "UInt16" => bytes::u16_le(b, at).map(|v| Value::Int(v as i128)),
            "Int32" => bytes::i32_le(b, at).map(|v| Value::Int(v as i128)),
            "UInt32" => bytes::u32_le(b, at).map(|v| Value::Int(v as i128)),
            "Int64" => bytes::u64_le(b, at).map(|v| Value::Int(v as i64 as i128)),
            "UInt64" => bytes::u64_le(b, at).map(|v| Value::Int(v as i128)),
            "Float32" => bytes::f32_le(b, at).map(|v| Value::Float(v as f64)),
            "Float64" => bytes::u64_le(b, at).map(|v| Value::Float(f64::from_bits(v))),
            _ => return None,
        };
        Some(value.unwrap_or(Value::Empty))
    }

    pub fn object_name(&self, index: usize) -> String {
        let kind = self.kind(index).map_or("?", |k| k.name.as_str());
        format!("#{index} {kind}")
    }

    /// The whole file as text; `resolve` names the files it refers to.
    pub fn to_text(&self, resolve: &dyn Fn(&Guid) -> Option<String>) -> String {
        let mut out = String::new();
        for index in 0..self.len() {
            let _ = writeln!(out, "{}", self.object_name(index));
            for (name, value) in self.object(index).fields {
                if !value.is_empty() {
                    let _ = writeln!(out, "    {name} = {}", self.show(&value, resolve));
                }
            }
        }
        out
    }

    pub fn show(&self, value: &Value, resolve: &dyn Fn(&Guid) -> Option<String>) -> String {
        match value {
            Value::Empty => "none".to_owned(),
            Value::Bool(v) => v.to_string(),
            Value::Int(v) => v.to_string(),
            Value::Float(v) => format!("{}", (v * 1e4).round() / 1e4),
            Value::Text(v) => v.clone(),
            Value::Object(i) => format!("-> {}", self.object_name(*i)),
            Value::Import(file, object) => {
                resolve(file).unwrap_or_else(|| format!("{}/{}", bytes::hex(file), bytes::hex(object)))
            }
            Value::List(rows) => {
                let rows: Vec<_> = rows.iter().map(|v| self.show(v, resolve)).collect();
                format!("[{}]", rows.join(", "))
            }
            Value::Struct(rows) => {
                let rows: Vec<_> = rows.iter().map(|(n, v)| format!("{n}: {}", self.show(v, resolve))).collect();
                format!("{{{}}}", rows.join(", "))
            }
            Value::Raw(v) => format!("raw {v:#x}"),
            Value::Data { at, count } => format!("data at {at:#x}, count {count}"),
        }
    }
}

/// Bytes one array row of this type takes.
fn width(kind: &str) -> usize {
    match kind {
        "Boolean" | "Int8" | "UInt8" => 1,
        "Int16" | "UInt16" => 2,
        "Int32" | "UInt32" | "Float32" => 4,
        _ => match Types::get().by_name(kind) {
            Some(found) if found.is_enum() => 4,
            Some(found) if found.is_struct() => found.size.max(1),
            _ => 8,
        },
    }
}
