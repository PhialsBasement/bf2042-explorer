//! The tagged format of layout.toc and initfs: named values, lists, maps.
use crate::{bytes, Error, Result};

const DEPTH_LIMIT: usize = 32;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    List(Vec<Value>),
    Map(Vec<(String, Value)>),
    Text(String),
    Blob(Vec<u8>),
    Number(i64),
}

impl Value {
    pub fn get(&self, name: &str) -> Option<&Value> {
        let Value::Map(rows) = self else { return None };
        rows.iter().find(|(key, _)| key == name).map(|(_, v)| v)
    }

    pub fn list(&self) -> &[Value] {
        match self {
            Value::List(rows) => rows,
            _ => &[],
        }
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            Value::Text(text) => Some(text),
            _ => None,
        }
    }

    pub fn blob(&self) -> Option<&[u8]> {
        match self {
            Value::Blob(data) => Some(data),
            _ => None,
        }
    }

    pub fn number(&self) -> Option<i64> {
        match self {
            Value::Number(n) => Some(*n),
            _ => None,
        }
    }
}

pub fn parse(data: &[u8]) -> Result<Value> {
    let mut reader = Reader { data, at: 0 };
    reader
        .entry(0)?
        .map(|(_, value)| value)
        .ok_or_else(|| Error::new("nothing to read"))
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, size: usize) -> Result<&'a [u8]> {
        let out = bytes::slice(self.data, self.at, size)?;
        self.at += size;
        Ok(out)
    }

    fn varint(&mut self) -> Result<usize> {
        let mut out = 0usize;
        for shift in (0..35).step_by(7) {
            let byte = self.take(1)?[0];
            out |= ((byte & 127) as usize) << shift;
            if byte < 128 {
                return Ok(out);
            }
        }
        Err(Error::new("length is too long"))
    }

    /// One named value, or None at the end of a list.
    fn entry(&mut self, depth: usize) -> Result<Option<(String, Value)>> {
        if depth > DEPTH_LIMIT {
            return Err(Error::new("values are nested too deeply"));
        }
        let tag = self.take(1)?[0];
        if tag == 0 {
            return Ok(None);
        }
        let mut name = String::new();
        if tag & 0x80 == 0 {
            name = bytes::text(self.data, self.at)?;
            self.at += name.chars().count() + 1;
        }
        Ok(Some((name, self.value(tag & 0x1f, depth)?)))
    }

    fn value(&mut self, kind: u8, depth: usize) -> Result<Value> {
        Ok(match kind {
            1 | 2 => self.group(kind == 1, depth)?,
            6 => Value::Number(self.take(1)?[0] as i64),
            7 => {
                let size = self.varint()?;
                let raw = self.take(size)?;
                let text = String::from_utf8_lossy(raw);
                Value::Text(text.trim_end_matches('\0').to_owned())
            }
            8 => Value::Number(i32::from_le_bytes(bytes::array(self.take(4)?, 0)?) as i64),
            9 => Value::Number(i64::from_le_bytes(bytes::array(self.take(8)?, 0)?)),
            0x0b => Value::Blob(self.take(4)?.to_vec()),
            0x0c => Value::Blob(self.take(8)?.to_vec()),
            0x0f => Value::Blob(self.take(16)?.to_vec()),
            0x10 => Value::Blob(self.take(20)?.to_vec()),
            0x13 => {
                let size = self.varint()?;
                Value::Blob(self.take(size)?.to_vec())
            }
            _ => return Err(Error::new(format!("unknown value kind {kind:#x}"))),
        })
    }

    fn group(&mut self, is_list: bool, depth: usize) -> Result<Value> {
        let size = self.varint()?;
        let end = self.at + size;
        bytes::slice(self.data, self.at, size)?;
        let mut rows = Vec::new();
        while self.at < end {
            match self.entry(depth + 1)? {
                Some(row) => rows.push(row),
                None => break,
            }
        }
        self.at = end;
        if is_list {
            return Ok(Value::List(rows.into_iter().map(|(_, v)| v).collect()));
        }
        Ok(Value::Map(rows))
    }
}
