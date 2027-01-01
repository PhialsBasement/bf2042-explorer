//! New archives (.cas), written as they fill, so that none is ever held in
//! memory. Data goes in uncompressed, and equal data only once.
//!
//! A rebuild keeps the archives that it would fill with the same data again.
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};

use crate::archive::{Archive, Location};
use crate::bundle_list::Sum;
use crate::{bytes, Error, Result};

/// The first install chunk the game opens. Tables that are read as it starts
/// can use no other, and it crashes when one of them does.
const HOME: &str = "Win32/installation/initialexperienceinstallpackage";
const NUMBER_LIMIT: u32 = 255;
/// Each install chunk lists its archives here: a version, then the size of
/// every archive from number 0 to 255. Zero means there is none, and the
/// game crashes when a table names an archive that is not listed.
const ARCHIVE_LIST: &str = "cas.digest";
const LIST_VERSION: u32 = 1;
const LIST_SIZE: usize = 4 + 4 * (NUMBER_LIMIT as usize + 1);
pub const BLOCK_SIZE: usize = 0x1_0000;
const BLOCK_HEADER: usize = 8;
/// Every archive the game ships stays below this, in bytes.
const SIZE_LIMIT: usize = 0x1000_0000;
/// A rebuild keeps an archive that has this much that is still wanted, in
/// bytes. Less would use up the free numbers, as each rebuild adds archives.
const WORTH_KEEPING: u64 = SIZE_LIMIT as u64 * 3 / 4;
/// How many files are read at once. Each can be tens of MB.
const READ_TOGETHER: usize = 32;
/// Beside the new archives: what is in them, for the next build.
const RECORD: &str = "archives.record";
const RECORD_VERSION: u32 = 1;

/// Data framed the way the game stores what does not compress.
pub fn store(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(stored_size(data.len()));
    for block in data.chunks(BLOCK_SIZE) {
        let size = block.len() as u32;
        out.extend(size.to_be_bytes());
        // the size's top four bits share a byte with the marker
        out.extend([0x00, 0x70 | (size >> 16) as u8]);
        out.extend((size as u16).to_be_bytes());
        out.extend(block);
    }
    out
}

pub fn stored_size(size: usize) -> usize {
    size + size.div_ceil(BLOCK_SIZE) * BLOCK_HEADER
}

/// Where the block holding this byte starts, once stored.
pub fn stored_start(at: usize) -> usize {
    at / BLOCK_SIZE * (BLOCK_SIZE + BLOCK_HEADER)
}

/// What a new file holds. One on disk is only read when it is stored.
#[derive(Clone, Debug)]
pub enum Data {
    Bytes(Vec<u8>),
    File(PathBuf),
}

impl Data {
    pub fn load(&self) -> Result<Cow<'_, [u8]>> {
        match self {
            Data::Bytes(data) => Ok(Cow::Borrowed(data)),
            Data::File(path) => Ok(Cow::Owned(std::fs::read(path).map_err(|e| Error::new(format!("{}: {e}", path.display())))?)),
        }
    }
}

/// Data that is in an archive.
#[derive(Clone, Copy, Debug)]
pub struct Stored {
    pub place: Location,
    /// What it unpacks to, in bytes.
    pub size: u32,
    /// Of all of it as the archive has it, which is what bundles list.
    pub sum: Sum,
}

impl Stored {
    /// The place of what is behind the first `start` bytes.
    pub fn tail(&self, start: u32) -> Result<Location> {
        if start as usize % BLOCK_SIZE != 0 || start >= self.size {
            return Err(Error::new(format!("{} bytes cannot be cut in two at {start}", self.size)));
        }
        let skipped = stored_start(start as usize) as u32;
        Ok(Location { cas: self.place.cas, offset: self.place.offset + skipped, size: self.place.size - skipped })
    }
}

/// A file on disk as it was when it was last read: its size in bytes, and when
/// it was changed, in nanoseconds.
type Stamp = (u64, u128);

fn stamp(path: &Path) -> Option<Stamp> {
    let facts = std::fs::metadata(path).ok()?;
    Some((facts.len(), facts.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_nanos()))
}

/// One piece of data in an archive: its sum, its place and size there, and
/// what it unpacks to.
type Piece = (Sum, u32, u32, u32);

#[derive(Default, Serialize, Deserialize)]
struct Record {
    version: u32,
    files: BTreeMap<PathBuf, (Stamp, Sum)>,
    /// By the archives' ids, as tables have them.
    archives: BTreeMap<u32, Vec<Piece>>,
}

impl Record {
    /// Of the build that is in this folder. One that cannot be read only means
    /// that all is built again.
    fn open(folder: &Path) -> Record {
        let record = std::fs::read(folder.join(RECORD)).ok().and_then(|data| postcard::from_bytes::<Record>(&data).ok());
        record.filter(|record| record.version == RECORD_VERSION).unwrap_or_default()
    }

    fn sum_of(&self, path: &Path) -> Option<Sum> {
        let (old, sum) = self.files.get(path)?;
        (stamp(path)? == *old).then_some(*sum)
    }
}

struct Open {
    file: BufWriter<File>,
    cas: u32,
    size: usize,
}

pub struct Archives {
    target: PathBuf,
    /// The ids that no archive of the game has, the next one last, and where
    /// each would be.
    free: Vec<(u32, PathBuf)>,
    open: Option<Open>,
    /// How large each new archive is, by its id.
    sizes: HashMap<u32, usize>,
    /// Where data that was already added is, so it is stored once.
    known: HashMap<Sum, Stored>,
    last: Record,
    record: Record,
}

impl Archives {
    /// For archives below `target`.
    pub fn new(archive: &Archive, target: &Path) -> Result<Archives> {
        let folder = archive.install_chunk(HOME).ok_or_else(|| Error::new("the game has no shared install chunk"))?;
        let all = (1..=NUMBER_LIMIT).rev().map(|number| folder << 8 | number).map(|cas| Ok((cas, archive.cas_inside(cas)?)));
        let mut free = all.collect::<Result<Vec<_>>>()?;
        free.retain(|(_, path)| !archive.root.join(path).exists());
        let record = Record { version: RECORD_VERSION, ..Record::default() };
        Ok(Archives { target: target.to_owned(), free, open: None, sizes: HashMap::new(), known: HashMap::new(), last: Record::default(), record })
    }

    /// Take over the archives of the build in `old` that are mostly made of
    /// these files as they are now.
    pub fn keep<'a>(&mut self, old: &Path, files: impl Iterator<Item = &'a Path>) -> Result<()> {
        self.last = Record::open(old);
        let wanted: HashSet<Sum> = files.filter_map(|path| self.last.sum_of(path)).collect();
        for (cas, pieces) in std::mem::take(&mut self.last.archives) {
            let useful: u64 = pieces.iter().filter(|piece| wanted.contains(&piece.0)).map(|piece| u64::from(piece.2)).sum();
            let Some(at) = self.free.iter().position(|(free, _)| *free == cas) else { continue };
            if useful < WORTH_KEEPING {
                continue;
            }
            let size = pieces.iter().map(|piece| piece.1 as usize + piece.2 as usize).max().unwrap_or(0);
            let (from, to) = (old.join(&self.free[at].1), self.target.join(&self.free[at].1));
            make_folder_of(&to)?;
            // where the disk cannot give a file two names, all is built again
            if stamp(&from).is_none_or(|(known, _)| known != size as u64) || std::fs::hard_link(&from, &to).is_err() {
                continue;
            }
            self.free.remove(at);
            self.sizes.insert(cas, size);
            for &(sum, offset, packed, size) in &pieces {
                self.known.insert(sum, Stored { place: Location { cas, offset, size: packed }, size, sum });
            }
            self.record.archives.insert(cas, pieces);
        }
        Ok(())
    }

    pub fn add(&mut self, data: &[u8]) -> Result<Stored> {
        let stored = store(data);
        let sum = Sha1::digest(&stored).into();
        self.put(&stored, sum, data.len())
    }

    /// The same for many files, in this order. They are read together, a few at
    /// a time.
    pub fn add_all(&mut self, files: &[&Data]) -> Result<Vec<Stored>> {
        let mut out = Vec::with_capacity(files.len());
        for some in files.chunks(READ_TOGETHER) {
            let read = some.par_iter().map(|data| self.read(data)).collect::<Result<Vec<_>>>()?;
            for (data, read) in some.iter().zip(read) {
                let (sum, stored) = match read {
                    Read::Known(stored) => (stored.sum, stored),
                    Read::New(stored, sum, size) => (sum, self.put(&stored, sum, size).map_err(|e| named(e, data))?),
                };
                out.push(stored);
                if let Data::File(path) = data {
                    self.record.files.extend(stamp(path).map(|stamp| (path.clone(), (stamp, sum))));
                }
            }
        }
        Ok(out)
    }

    fn read(&self, data: &Data) -> Result<Read> {
        if let Data::File(path) = data {
            if let Some(known) = self.last.sum_of(path).and_then(|sum| self.known.get(&sum)) {
                return Ok(Read::Known(*known));
            }
        }
        let data = data.load()?;
        let stored = store(&data);
        let sum = Sha1::digest(&stored).into();
        Ok(Read::New(stored, sum, data.len()))
    }

    fn put(&mut self, stored: &[u8], sum: Sum, size: usize) -> Result<Stored> {
        if let Some(known) = self.known.get(&sum) {
            return Ok(*known);
        }
        let place = self.append(stored)?;
        let new = Stored { place, size: size as u32, sum };
        self.known.insert(sum, new);
        self.record.archives.entry(place.cas).or_default().push((sum, place.offset, place.size, new.size));
        Ok(new)
    }

    /// Put bytes in an archive exactly as they are.
    pub fn append(&mut self, stored: &[u8]) -> Result<Location> {
        if stored.len() >= SIZE_LIMIT {
            return Err(Error::new(format!("{} bytes are too many for an archive, which holds less than {SIZE_LIMIT}", stored.len())));
        }
        let open = match self.open.take() {
            Some(open) if open.size + stored.len() < SIZE_LIMIT => self.open.insert(open),
            full => {
                finish(full)?;
                let next = self.next()?;
                self.open.insert(next)
            }
        };
        // both are below the limit, which fits
        let place = Location { cas: open.cas, offset: open.size as u32, size: stored.len() as u32 };
        open.file.write_all(stored)?;
        open.size += stored.len();
        self.sizes.insert(open.cas, open.size);
        Ok(place)
    }

    fn next(&mut self) -> Result<Open> {
        let (cas, path) = self.free.pop().ok_or_else(|| Error::new("the game has too few free archive numbers"))?;
        let path = self.target.join(path);
        make_folder_of(&path)?;
        Ok(Open { file: BufWriter::new(File::create(path)?), cas, size: 0 })
    }

    /// Write what is left, and the list of all archives with the new ones in.
    pub fn finish(mut self, archive: &Archive) -> Result<()> {
        finish(self.open.take())?;
        let path = Path::new("Data").join(HOME).join(ARCHIVE_LIST);
        let mut list = std::fs::read(archive.root.join(&path))?;
        for (&cas, &size) in &self.sizes {
            list = listed(&list, cas & 0xff, size as u32)?;
        }
        save(&self.target.join(path), &list)?;
        let record = postcard::to_stdvec(&self.record).map_err(|e| Error::new(e.to_string()))?;
        save(&self.target.join(RECORD), &record)
    }
}

enum Read {
    Known(Stored),
    /// As it is to be stored, its sum, and what it unpacks to.
    New(Vec<u8>, Sum, usize),
}

fn named(error: Error, data: &Data) -> Error {
    match data {
        Data::File(path) => Error::new(format!("{}: {error}", path.display())),
        Data::Bytes(_) => error,
    }
}

fn finish(open: Option<Open>) -> Result<()> {
    match open {
        Some(mut open) => Ok(open.file.flush()?),
        None => Ok(()),
    }
}

/// The sizes of an install chunk's archives, by number.
pub fn archive_sizes(list: &[u8]) -> Result<Vec<u32>> {
    if list.len() != LIST_SIZE || bytes::u32_le(list, 0)? != LIST_VERSION {
        return Err(Error::new("the list of archives has an unknown layout"));
    }
    (0..=NUMBER_LIMIT as usize).map(|i| bytes::u32_le(list, 4 + 4 * i)).collect()
}

fn listed(list: &[u8], number: u32, size: u32) -> Result<Vec<u8>> {
    if archive_sizes(list)?[number as usize] != 0 {
        return Err(Error::new(format!("archive {number} is already in use")));
    }
    let mut out = list.to_vec();
    let at = 4 + 4 * number as usize;
    out[at..at + 4].copy_from_slice(&size.to_le_bytes());
    Ok(out)
}

fn make_folder_of(path: &Path) -> Result<()> {
    path.parent().map_or(Ok(()), |folder| Ok(std::fs::create_dir_all(folder)?))
}

pub(crate) fn save(path: &Path, data: &[u8]) -> Result<()> {
    make_folder_of(path)?;
    Ok(std::fs::write(path, data)?)
}
