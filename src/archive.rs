//! The game's archives: tables (.toc), bundles and data files (.cas).
use std::collections::HashMap;
use std::fs::File;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::{bytes, tagged, Error, Result};

/// The signature in front of every table.
pub const SIGNATURE_SIZE: usize = 556;
/// Nothing in the game is close to this; it stops a damaged size.
const SIZE_LIMIT: usize = 1 << 30;
const BLOCK_HEADER: usize = 8;
const INLINE_SIZE_MASK: u32 = 0x3fff_ffff;
pub(crate) const BUNDLE_ROW: usize = 16;

/// Where overlays are kept, inside the game's folder.
pub const MODS: &str = "Mods";

pub type Guid = [u8; 16];

/// Where a file's packed bytes are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Location {
    pub cas: u32,
    pub offset: u32,
    pub size: u32,
}

pub struct Archive {
    pub root: PathBuf,
    folders: HashMap<u32, String>,
    with_mods: bool,
    /// Archives stay open: opening or measuring one for every file inside is
    /// very slow through Wine.
    opened: Mutex<HashMap<u32, Arc<Cas>>>,
}

struct Cas {
    file: File,
    size: u64,
}

impl Archive {
    pub fn open(root: &Path) -> Result<Archive> {
        let raw = std::fs::read(root.join("Data/layout.toc"))?;
        let layout = tagged::parse(bytes::slice(&raw, SIGNATURE_SIZE, raw.len().saturating_sub(SIGNATURE_SIZE))?)?;
        let chunks = layout
            .get("installManifest")
            .and_then(|m| m.get("installChunks"))
            .ok_or_else(|| Error::new("layout.toc lists no install chunks"))?;
        let mut folders = HashMap::new();
        for chunk in chunks.list() {
            let index = chunk.get("persistentIndex").and_then(|v| v.number());
            let folder = chunk.get("installBundle").and_then(|v| v.text());
            if let (Some(index), Some(folder)) = (index, folder) {
                folders.insert(index as u32, folder.to_owned());
            }
        }
        Ok(Archive { root: root.to_owned(), folders, with_mods: false, opened: Mutex::default() })
    }

    /// See the game the way it sees itself with overlays on.
    pub fn with_mods(mut self) -> Archive {
        self.with_mods = true;
        self
    }

    /// The overlay's copy of a file, when overlays are on and it has one.
    fn pick(&self, inside: &Path) -> PathBuf {
        let changed = self.root.join(MODS).join(inside);
        if self.with_mods && changed.exists() {
            return changed;
        }
        self.root.join(inside)
    }

    /// The number of an install chunk, from its folder.
    pub fn install_chunk(&self, folder: &str) -> Option<u32> {
        self.folders.iter().find(|(_, name)| *name == folder).map(|(&number, _)| number)
    }

    /// Every table once, taking the patched copy where one exists.
    pub fn tables(&self) -> Vec<PathBuf> {
        let mut chosen = std::collections::BTreeMap::new();
        for part in ["Data", "Patch"] {
            let base = self.root.join(part).join("Win32");
            let mut found = Vec::new();
            find_tables(&base, &mut found);
            for path in found {
                if let Ok(name) = path.strip_prefix(&base) {
                    chosen.insert(name.to_owned(), self.pick(&Path::new(part).join("Win32").join(name)));
                }
            }
        }
        chosen.into_values().collect()
    }

    /// An archive's path inside the game's folder.
    pub fn cas_inside(&self, cas: u32) -> Result<PathBuf> {
        let folder = self
            .folders
            .get(&(cas >> 8 & 0xff))
            .ok_or_else(|| Error::new(format!("no install chunk for {cas:#x}")))?;
        let part = if cas >> 16 & 1 == 1 { "Patch" } else { "Data" };
        Ok(Path::new(part).join(folder).join(format!("cas_{:02}.cas", cas & 0xff)))
    }

    fn cas(&self, cas: u32) -> Result<Arc<Cas>> {
        let mut opened = self.opened.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(known) = opened.get(&cas) {
            return Ok(known.clone());
        }
        let path = self.pick(&self.cas_inside(cas)?);
        let file = File::open(&path).map_err(|e| Error::new(format!("{}: {e}", path.display())))?;
        let size = file.metadata()?.len();
        Ok(opened.entry(cas).or_insert(Arc::new(Cas { file, size })).clone())
    }

    pub fn read_packed(&self, at: Location) -> Result<Vec<u8>> {
        let cas = self.cas(at.cas)?;
        if at.offset as u64 + at.size as u64 > cas.size {
            return Err(Error::new(format!("{} is too short", self.cas_inside(at.cas)?.display())));
        }
        let mut out = vec![0; at.size as usize];
        read_exact_at(&cas.file, &mut out, at.offset as u64)?;
        Ok(out)
    }

    pub fn read(&self, at: Location) -> Result<Vec<u8>> {
        inflate(&self.read_packed(at)?)
    }
}

/// Read from a place in a file that other threads are reading too.
#[cfg(unix)]
fn read_exact_at(file: &File, out: &mut [u8], offset: u64) -> std::io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, out, offset)
}

#[cfg(windows)]
fn read_exact_at(file: &File, out: &mut [u8], offset: u64) -> std::io::Result<()> {
    let mut done = 0;
    while done < out.len() {
        match std::os::windows::fs::FileExt::seek_read(file, &mut out[done..], offset + done as u64)? {
            0 => return Err(std::io::ErrorKind::UnexpectedEof.into()),
            count => done += count,
        }
    }
    Ok(())
}

fn find_tables(folder: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rows) = std::fs::read_dir(folder) else { return };
    for path in rows.flatten().map(|row| row.path()) {
        if path.is_dir() {
            find_tables(&path, out);
        } else if path.extension().is_some_and(|e| e == "toc") {
            out.push(path);
        }
    }
}

/// One block of a stored file.
struct Block {
    /// Unpacked size.
    want: usize,
    code: u8,
    /// Where its packed bytes are.
    body: Range<usize>,
}

impl Block {
    fn all(raw: &[u8]) -> Result<Vec<Block>> {
        let mut out = Vec::new();
        let mut at = 0;
        while at + BLOCK_HEADER <= raw.len() {
            let kind = bytes::u16_be(raw, at + 4)?;
            let size = bytes::u16_be(raw, at + 6)? as usize | (kind as usize & 15) << 16;
            let body = at + BLOCK_HEADER..at + BLOCK_HEADER + size;
            bytes::slice(raw, body.start, size)?;
            let want = bytes::u32_be(raw, at)? as usize & 0xff_ffff;
            out.push(Block { want, code: (kind >> 8 & 0x7f) as u8, body: body.clone() });
            at = body.end;
        }
        Ok(out)
    }

    fn unpack_onto(&self, body: &[u8], out: &mut Vec<u8>) -> Result<()> {
        match self.code {
            0 => out.extend_from_slice(body),
            0x11 | 0x15 | 0x19 => unpack(body, self.want, out)?,
            code => return Err(Error::new(format!("unknown compression {code:#x}"))),
        }
        Ok(())
    }
}

/// Undo the block framing around every stored file.
pub fn inflate(raw: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    for block in Block::all(raw)? {
        if out.len() + block.want > SIZE_LIMIT {
            return Err(Error::new("file is implausibly large"));
        }
        block.unpack_onto(&raw[block.body.clone()], &mut out)?;
    }
    Ok(out)
}

fn unpack(body: &[u8], want: usize, out: &mut Vec<u8>) -> Result<()> {
    let start = out.len();
    out.resize(start + want, 0);
    let got = oozextract::Extractor::new()
        .read_from_slice(body, &mut out[start..])
        .map_err(|e| Error::new(format!("Oodle: {e:?}")))?;
    if got != want {
        return Err(Error::new(format!("Oodle gave {got} of {want} bytes")));
    }
    Ok(())
}

/// One superbundle's table: its bundles and its loose chunks.
pub struct Toc {
    data: Vec<u8>,
    head: [u32; 15],
    pub bundles: Vec<BundleRef>,
}

#[derive(Debug, Clone)]
pub struct BundleRef {
    pub name: String,
    pub size: u32,
    pub offset: u64,
}

impl Toc {
    pub fn open(path: &Path) -> Result<Toc> {
        Toc::parse(std::fs::read(path)?)
    }

    pub fn parse(mut data: Vec<u8>) -> Result<Toc> {
        if data.len() < SIGNATURE_SIZE + 60 {
            return Err(Error::new("table is too short"));
        }
        data.drain(..SIGNATURE_SIZE);
        let mut head = [0; 15];
        for (i, word) in head.iter_mut().enumerate() {
            *word = bytes::u32_be(&data, 4 * i)?;
        }
        let mut toc = Toc { data, head, bundles: Vec::new() };
        for i in 0..toc.head[2] as usize {
            let at = toc.bundle_row(i);
            toc.bundles.push(BundleRef {
                name: toc.name(bytes::u32_be(&toc.data, at)?)?,
                size: bytes::u32_be(&toc.data, at + 4)?,
                offset: bytes::u64_be(&toc.data, at + 8)?,
            });
        }
        Ok(toc)
    }

    /// Bundle names are Huffman coded; `bit` is where one starts.
    fn name(&self, mut bit: u32) -> Result<String> {
        let (words, tree) = (self.head[8] as usize, self.head[14] as usize);
        let top = (self.head[13] / 2) as i32 - 1;
        let mut out = String::new();
        loop {
            let mut node = top;
            while node >= 0 {
                let word = bytes::u32_be(&self.data, words + 4 * (bit as usize >> 5))?;
                let side = (word >> (bit & 31) & 1) as usize;
                bit += 1;
                node = bytes::i32_be(&self.data, tree + 4 * (node as usize * 2 + side))?;
            }
            if node == -1 {
                return Ok(out);
            }
            let letter = char::from_u32((-1 - node) as u32);
            out.push(letter.ok_or_else(|| Error::new("bundle name is damaged"))?);
        }
    }

    /// The chunks the table itself lists.
    pub fn chunks(&self) -> Result<Vec<(Guid, Location)>> {
        self.chunk_rows()?.into_iter().map(|(guid, row)| Ok((guid, location(&self.data, row)?))).collect()
    }

    /// Each chunk, and where in the table its place is written.
    pub fn chunk_rows(&self) -> Result<Vec<(Guid, usize)>> {
        (0..self.head[5] as usize)
            .map(|i| {
                let at = self.head[4] as usize + 20 * i;
                let mut guid: Guid = bytes::array(&self.data, at)?;
                guid.reverse();
                let word = bytes::u32_be(&self.data, at + 16)? as usize & 0xff_ffff;
                Ok((guid, self.head[6] as usize + 4 * word))
            })
            .collect()
    }

    /// Where the table keeps a bundle's name, size and offset.
    pub fn bundle_row(&self, number: usize) -> usize {
        self.head[1] as usize + BUNDLE_ROW * number
    }

    /// A bundle's names, when they are kept in the table, and its places.
    pub fn contents(&self, of: &BundleRef) -> Result<(Vec<u8>, Vec<Location>)> {
        let size = (of.size & INLINE_SIZE_MASK) as usize;
        let data = bytes::slice(&self.data, of.offset as usize, size)?;
        let inline = bytes::slice(data, bytes::u32_be(data, 0)? as usize, bytes::u32_be(data, 4)? as usize)?;
        let places = places(data)?;
        if inline.is_empty() && places.is_empty() {
            return Err(Error::new("bundle has no contents"));
        }
        Ok((inline.to_vec(), places))
    }

    pub fn bundle(&self, archive: &Archive, of: &BundleRef) -> Result<Bundle> {
        let (list, _, places) = self.bundle_parts(archive, of)?;
        Bundle::parse(&list, &places)
    }

    /// The bundle's list, where it is unless the table holds it, and the
    /// places of the files it lists.
    pub fn bundle_parts(&self, archive: &Archive, of: &BundleRef) -> Result<(Vec<u8>, Option<Location>, Vec<Location>)> {
        let (inline, mut places) = self.contents(of)?;
        if !inline.is_empty() {
            return Ok((inline, None, places));
        }
        let place = places.remove(0);
        Ok((archive.read_packed(place)?, Some(place), places))
    }
}

fn location(data: &[u8], at: usize) -> Result<Location> {
    Ok(Location {
        cas: bytes::u32_be(data, at)?,
        offset: bytes::u32_be(data, at + 4)?,
        size: bytes::u32_be(data, at + 8)?,
    })
}

/// A flag per file says whether a new data file number comes first.
fn places(data: &[u8]) -> Result<Vec<Location>> {
    let flags = bytes::u32_be(data, 8)? as usize;
    let count = bytes::u32_be(data, 12)? as usize;
    let mut at = bytes::u32_be(data, 16)? as usize;
    let mut cas = 0;
    let mut out = Vec::new();
    for &flag in bytes::slice(data, flags, count)? {
        if flag != 0 {
            cas = bytes::u32_be(data, at)?;
            at += 4;
        }
        out.push(Location {
            cas,
            offset: bytes::u32_be(data, at)?,
            size: bytes::u32_be(data, at + 4)?,
        });
        at += 8;
    }
    Ok(out)
}

pub struct Item {
    /// None for EBX, else the resource type.
    pub resource: Option<u32>,
    pub name: String,
    pub size: u32,
    pub place: Location,
    /// Where the bundle's list writes this size.
    pub size_at: usize,
}

pub struct ChunkItem {
    pub guid: Guid,
    /// Where this copy starts inside the whole chunk.
    pub start: u32,
    pub size: u32,
    pub place: Location,
    /// Where the bundle's list writes this size.
    pub size_at: usize,
}

pub struct Bundle {
    pub items: Vec<Item>,
    pub chunks: Vec<ChunkItem>,
}

impl Bundle {
    pub fn parse(data: &[u8], places: &[Location]) -> Result<Bundle> {
        const BASE: usize = 4;
        let word = |i: usize| Ok::<usize, Error>(bytes::u32_le(data, BASE + 4 * i)? as usize);
        let (total, ebx, res, chunk, strings) = (word(1)?, word(2)?, word(3)?, word(4)?, word(5)?);
        if ebx + res + chunk > places.len() {
            return Err(Error::new("bundle lists more files than it places"));
        }
        // a header, then a checksum per file
        let ebx_at = BASE + 32 + 20 * total;
        let res_at = ebx_at + 8 * ebx;
        // name, type, 16 bytes of meta and an 8 byte id each
        let chunk_at = res_at + 36 * res;
        let named = |at: usize| {
            let start = BASE + strings + bytes::u32_le(data, at)? as usize;
            Ok::<_, Error>((bytes::text(data, start)?, bytes::u32_le(data, at + 4)?))
        };
        let mut items = Vec::with_capacity(ebx + res);
        for i in 0..ebx {
            let (name, size) = named(ebx_at + 8 * i)?;
            items.push(Item { resource: None, name, size, place: places[i], size_at: ebx_at + 8 * i + 4 });
        }
        for i in 0..res {
            let (name, size) = named(res_at + 8 * i)?;
            let kind = bytes::u32_le(data, res_at + 8 * res + 4 * i)?;
            let (place, size_at) = (places[ebx + i], res_at + 8 * i + 4);
            items.push(Item { resource: Some(kind), name, size, place, size_at });
        }
        let chunks = (0..chunk)
            .map(|i| {
                let at = chunk_at + 24 * i;
                Ok(ChunkItem {
                    guid: bytes::array(data, at)?,
                    start: bytes::u32_le(data, at + 16)?,
                    size: bytes::u32_le(data, at + 20)?,
                    place: places[ebx + res + i],
                    size_at: at + 20,
                })
            })
            .collect::<Result<_>>()?;
        Ok(Bundle { items, chunks })
    }
}
