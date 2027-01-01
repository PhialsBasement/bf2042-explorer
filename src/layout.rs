//! The game's list of tables, `layout.toc`, taken apart so that a map of our
//! own can be listed.
//!
//! A table is named twice: among all tables, and in the install package that
//! it comes with. The game looks for no table that is not listed.
use crate::archive::SIGNATURE_SIZE;
use crate::{bytes, Error, Result};

const LIST: u8 = 0x01;
const OBJECT: u8 = 0x02;
const TEXT: u8 = 0x07;
const BLOB: u8 = 0x13;
const KIND: u8 = 0x1f;
const NO_NAME: u8 = 0x80;
/// Deeper than this is a damaged file; the game's goes six deep.
const DEPTH_LIMIT: usize = 32;

const TABLES: &str = "superBundles";
const PACKAGES: &str = "installChunks";
const PACKAGE_TABLES: &str = "superbundles";
const MANIFEST: &str = "installManifest";

/// One value, with all that is needed to write it back unchanged.
#[derive(Clone, Debug, PartialEq)]
struct Node {
    tag: u8,
    name: String,
    content: Content,
}

#[derive(Clone, Debug, PartialEq)]
enum Content {
    Nodes(Vec<Node>),
    /// Text and raw bytes, which say how long they are.
    Sized(Vec<u8>),
    Plain(Vec<u8>),
}

/// Numbers in seven bit pieces, the lowest first.
fn read_number(data: &[u8], at: &mut usize) -> Result<usize> {
    let mut value = 0usize;
    for shift in (0..usize::BITS - 7).step_by(7) {
        let byte = bytes::slice(data, *at, 1)?[0];
        *at += 1;
        value |= usize::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
    }
    Err(Error::new("a size in layout.toc is damaged"))
}

fn write_number(mut value: usize, out: &mut Vec<u8>) {
    while value > 0x7f {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

impl Node {
    fn text(value: &str) -> Node {
        let data = [value.as_bytes(), &[0]].concat();
        Node { tag: NO_NAME | TEXT, name: String::new(), content: Content::Sized(data) }
    }

    /// Read one value; none where a list or object ends.
    fn read(data: &[u8], at: &mut usize, depth: usize) -> Result<Option<Node>> {
        if depth > DEPTH_LIMIT {
            return Err(Error::new("layout.toc is nested too deeply"));
        }
        let tag = bytes::slice(data, *at, 1)?[0];
        *at += 1;
        if tag == 0 {
            return Ok(None);
        }
        let mut name = String::new();
        if tag & NO_NAME == 0 {
            name = bytes::text(data, *at)?.to_owned();
            *at += name.len() + 1;
        }
        let content = match tag & KIND {
            LIST | OBJECT => {
                let size = read_number(data, at)?;
                let end = at.checked_add(size).filter(|end| *end <= data.len());
                let end = end.ok_or_else(|| Error::new("layout.toc ends too early"))?;
                let mut nodes = Vec::new();
                while let Some(node) = Node::read(&data[..end], at, depth + 1)? {
                    nodes.push(node);
                }
                if *at != end {
                    return Err(Error::new("a list in layout.toc has the wrong size"));
                }
                Content::Nodes(nodes)
            }
            TEXT | BLOB => {
                let size = read_number(data, at)?;
                *at += size;
                Content::Sized(bytes::slice(data, *at - size, size)?.to_vec())
            }
            kind => {
                let size = plain_size(kind)?;
                *at += size;
                Content::Plain(bytes::slice(data, *at - size, size)?.to_vec())
            }
        };
        Ok(Some(Node { tag, name, content }))
    }

    fn write(&self, out: &mut Vec<u8>) {
        out.push(self.tag);
        if self.tag & NO_NAME == 0 {
            out.extend(self.name.as_bytes());
            out.push(0);
        }
        match &self.content {
            Content::Plain(data) => out.extend(data),
            Content::Sized(data) => {
                write_number(data.len(), out);
                out.extend(data);
            }
            Content::Nodes(nodes) => {
                let mut inside = Vec::new();
                nodes.iter().for_each(|node| node.write(&mut inside));
                inside.push(0);
                write_number(inside.len(), out);
                out.extend(inside);
            }
        }
    }

    fn nodes(&mut self) -> Result<&mut Vec<Node>> {
        match &mut self.content {
            Content::Nodes(nodes) => Ok(nodes),
            _ => Err(Error::new(format!("{} in layout.toc is no list", self.name))),
        }
    }

    fn child(&mut self, name: &str) -> Result<&mut Node> {
        let found = self.nodes()?.iter_mut().find(|node| node.name == name);
        found.ok_or_else(|| Error::new(format!("layout.toc has no {name}")))
    }

    fn is_text(&self, value: &str) -> bool {
        matches!(&self.content, Content::Sized(data) if data.strip_suffix(&[0]).is_some_and(|text| text.eq_ignore_ascii_case(value.as_bytes())))
    }
}

fn plain_size(kind: u8) -> Result<usize> {
    Ok(match kind {
        0x06 => 1,
        0x08 | 0x0b => 4,
        0x09 | 0x0c => 8,
        0x0f => 16,
        0x10 => 20,
        _ => return Err(Error::new(format!("layout.toc has a value of unknown kind {kind:#x}"))),
    })
}

pub struct Layout {
    signature: Vec<u8>,
    root: Node,
}

impl Layout {
    pub fn parse(raw: &[u8]) -> Result<Layout> {
        let signature = bytes::slice(raw, 0, SIGNATURE_SIZE)?.to_vec();
        let mut at = SIGNATURE_SIZE;
        let root = Node::read(raw, &mut at, 0)?.ok_or_else(|| Error::new("layout.toc is empty"))?;
        if at != raw.len() {
            return Err(Error::new("layout.toc goes on behind its end"));
        }
        Ok(Layout { signature, root })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = self.signature.clone();
        self.root.write(&mut out);
        out
    }

    /// List a table right behind another, in the same install package. Both
    /// are paths below `Data`, without an extension.
    pub fn add_table(&mut self, like: &str, table: &str) -> Result<()> {
        let missing = || Error::new(format!("layout.toc does not list {like}"));
        let tables = self.root.child(TABLES)?.nodes()?;
        let names = |node: &mut Node, wanted: &str| node.child("name").is_ok_and(|name| name.is_text(wanted));
        if tables.iter_mut().any(|node| names(node, table)) {
            return Err(Error::new(format!("layout.toc already lists {table}")));
        }
        let at = tables.iter_mut().position(|node| names(node, like)).ok_or_else(missing)?;
        let mut row = tables[at].clone();
        row.child("name")?.content = Node::text(table).content;
        tables.insert(at + 1, row);

        for package in self.root.child(MANIFEST)?.child(PACKAGES)?.nodes()? {
            let Ok(inside) = package.child(PACKAGE_TABLES).and_then(Node::nodes) else { continue };
            let Some(at) = inside.iter().position(|node| node.is_text(like)) else { continue };
            inside.insert(at + 1, Node::text(table));
            return Ok(());
        }
        Err(missing())
    }
}
