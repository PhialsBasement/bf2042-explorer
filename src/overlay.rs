//! Overlays: new versions of files, without touching the originals.
//!
//! New data goes uncompressed into new archives, and copies of the tables
//! that name those files are changed to point at them. All of it is written
//! to the game's Mods folder, where dinput8.dll finds it. The tables' signatures
//! no longer match, which dinput8.dll tells the game to accept.
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rayon::prelude::*;

use crate::archive::{Archive, Bundle, Guid, Location, Toc, SIGNATURE_SIZE};
use crate::bundle_list::{BundleList, Resource};
use crate::{bytes, Error, Result};

/// Every map can read this install chunk.
const HOME: &str = "Win32/installation/everythinginstallpackage";
const ARCHIVE_LIMIT: u32 = 255;
/// Each install chunk lists its archives here: a version, then the size of
/// every archive from number 0 to 255. Zero means there is none, and the
/// game crashes when a table names an archive that is not listed.
const ARCHIVE_LIST: &str = "cas.digest";
const LIST_VERSION: u32 = 1;
const LIST_SIZE: usize = 4 + 4 * (ARCHIVE_LIMIT as usize + 1);
/// Every bundle's name starts with this.
const PLATFORM: &str = "win32/";
const BLOCK_SIZE: usize = 0x1_0000;
const BLOCK_HEADER: usize = 8;
/// Every archive the game ships stays below this.
const ARCHIVE_SIZE_LIMIT: usize = 0x1000_0000;
/// A table keeps this in the size of every bundle.
const BUNDLE_FLAG: u32 = 0x4000_0000;
const BUNDLE_HEADER: usize = 32;
/// Marks a place in a new archive until that archive has its number.
const DRAFT: u32 = 0xffff_0000;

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

/// A file that a bundle does not have yet.
pub enum New {
    Ebx(String),
    Resource(String, Resource),
    /// With the hash of the name of the file it belongs to.
    Chunk(Guid, u32),
}

struct Addition {
    file: New,
    data: Vec<u8>,
    place: Location,
}

#[derive(Default)]
pub struct Overlay {
    chunks: HashMap<Guid, (Location, usize)>,
    /// By resource type and name; an EBX file has no type.
    files: HashMap<(Option<u32>, String), (Location, usize)>,
    /// By the bundle's name, without its platform.
    additions: HashMap<String, Vec<Addition>>,
    archives: Vec<Vec<u8>>,
    /// Where data that was already added is, so it is stored once.
    known: HashMap<Vec<u8>, Location>,
}

impl Overlay {
    fn add(&mut self, data: &[u8]) -> Result<Location> {
        if let Some(place) = self.known.get(data) {
            return Ok(*place);
        }
        let place = self.append(store(data))?;
        self.known.insert(data.to_vec(), place);
        Ok(place)
    }

    /// Put bytes in an archive exactly as they are.
    fn append(&mut self, stored: Vec<u8>) -> Result<Location> {
        if stored.len() >= ARCHIVE_SIZE_LIMIT {
            return Err(Error::new("a file is too large for an archive"));
        }
        if self.archives.last().is_none_or(|a| a.len() + stored.len() >= ARCHIVE_SIZE_LIMIT) {
            self.archives.push(Vec::new());
        }
        let number = self.archives.len() - 1;
        let archive = &mut self.archives[number];
        let place = Location { cas: DRAFT | number as u32, offset: archive.len() as u32, size: stored.len() as u32 };
        archive.extend(stored);
        Ok(place)
    }

    pub fn is_empty(&self) -> bool {
        self.archives.is_empty()
    }

    pub fn chunk(&mut self, guid: Guid, data: &[u8]) -> Result<()> {
        let place = self.add(data)?;
        self.chunks.insert(guid, (place, data.len()));
        Ok(())
    }

    pub fn file(&mut self, resource: Option<u32>, name: &str, data: &[u8]) -> Result<()> {
        let place = self.add(data)?;
        self.files.insert((resource, name.to_owned()), (place, data.len()));
        Ok(())
    }

    /// Put a new file in a bundle, whose name has no platform in front.
    pub fn add_file(&mut self, bundle: &str, file: New, data: Vec<u8>) -> Result<()> {
        let place = self.add(&data)?;
        self.additions.entry(bundle.to_lowercase()).or_default().push(Addition { file, data, place });
        Ok(())
    }

    /// Write everything below `target`; returns the tables that changed.
    pub fn write(mut self, archive: &Archive, target: &Path) -> Result<Vec<PathBuf>> {
        let changes = archive
            .tables()
            .into_par_iter()
            .map(|path| self.changes(archive, path))
            .collect::<Result<Vec<_>>>()?;
        let mut changes: Vec<Changes> = changes.into_iter().filter(|c| !c.is_empty()).collect();
        if changes.is_empty() {
            return Err(Error::new("no table names any of these files"));
        }
        // a bundle whose files changed size needs a new list, kept as it is
        for bundle in changes.iter_mut().flat_map(|c| &mut c.bundles) {
            if let Some(list) = bundle.new_list.take() {
                bundle.list_place = Some(self.append(list)?);
            }
        }
        let numbers = free_archives(archive, self.archives.len())?;
        let list = Path::new("Data").join(HOME).join(ARCHIVE_LIST);
        let mut sizes = std::fs::read(archive.root.join(&list))?;
        for (&cas, data) in numbers.iter().zip(&self.archives) {
            save(&target.join(archive.cas_inside(cas)?), data)?;
            sizes = listed(&sizes, cas & 0xff, data.len() as u32)?;
        }
        save(&target.join(list), &sizes)?;
        changes
            .into_iter()
            .map(|change| {
                let inside = change.path.strip_prefix(&archive.root).map_err(|e| Error::new(e.to_string()))?.to_owned();
                save(&target.join(&inside), &change.apply(&numbers)?)?;
                Ok(inside)
            })
            .collect()
    }

    /// What has to change in one table.
    fn changes(&self, archive: &Archive, path: PathBuf) -> Result<Changes> {
        let table = Toc::open(&path)?;
        let ours = |(guid, row)| self.chunks.get(&guid).map(|(place, _)| (row, *place));
        let chunks = table.chunk_rows()?.into_iter().filter_map(ours).collect();
        let mut bundles = Vec::new();
        for (number, row) in table.bundles.iter().enumerate() {
            let (mut list, list_place, mut places) = table.bundle_parts(archive, row)?;
            let bundle = Bundle::parse(&list, &places)?;
            let mut resized = Vec::new();
            let additions = row.name.to_lowercase();
            let additions = additions.strip_prefix(PLATFORM).and_then(|name| self.additions.get(name));
            if !self.repoint(&bundle, &mut places, &mut resized)? && additions.is_none() {
                continue;
            }
            for &(at, size) in &resized {
                list[at..at + 4].copy_from_slice(&size.to_le_bytes());
            }
            if let Some(additions) = additions {
                list = extend(&list, &mut places, additions)?;
            }
            // a list inside the table always has to be written again
            let inline = if list_place.is_none() { list.clone() } else { Vec::new() };
            let new_list = (list_place.is_some() && (!resized.is_empty() || additions.is_some())).then_some(list);
            bundles.push(BundleChange { row: table.bundle_row(number), inline, new_list, list_place, places });
        }
        Ok(Changes { path, chunks, bundles })
    }

    /// Point the bundle's places at our files, and note each size that is
    /// different: where the list writes it, and what it is now.
    fn repoint(&self, bundle: &Bundle, places: &mut [Location], resized: &mut Vec<(usize, u32)>) -> Result<bool> {
        let mut is_changed = false;
        for (item, place) in bundle.items.iter().zip(places.iter_mut()) {
            let Some((new, size)) = self.files.get(&(item.resource, item.name.clone())) else { continue };
            if *size != item.size as usize {
                resized.push((item.size_at, *size as u32));
            }
            *place = *new;
            is_changed = true;
        }
        for (chunk, place) in bundle.chunks.iter().zip(places[bundle.items.len()..].iter_mut()) {
            let Some((new, whole)) = self.chunks.get(&chunk.guid) else { continue };
            let (start, end) = (chunk.start as usize, (chunk.start + chunk.size) as usize);
            is_changed = true;
            if start == 0 {
                if *whole != end {
                    resized.push((chunk.size_at, *whole as u32));
                }
                *place = *new;
                continue;
            }
            // the bundle keeps just the low detail end of this chunk
            if start % BLOCK_SIZE != 0 || *whole != end {
                return Err(Error::new("a chunk that is loaded in parts must keep its size"));
            }
            let skipped = stored_start(start) as u32;
            *place = Location { cas: new.cas, offset: new.offset + skipped, size: new.size - skipped };
        }
        Ok(is_changed)
    }
}

/// List files a bundle did not have. Their places go behind the others of
/// the same sort, as in the list.
fn extend(list: &[u8], places: &mut Vec<Location>, additions: &[Addition]) -> Result<Vec<u8>> {
    let mut list = BundleList::parse(list)?;
    for addition in additions {
        let (stored, size) = (store(&addition.data), addition.data.len());
        match &addition.file {
            New::Ebx(name) => {
                places.insert(list.ebx_count(), addition.place);
                list.add_ebx(name, &stored, size);
            }
            New::Resource(name, resource) => {
                places.insert(list.ebx_count() + list.resource_count(), addition.place);
                list.add_resource(name, *resource, &stored, size);
            }
            New::Chunk(guid, owner) => {
                places.push(addition.place);
                list.add_chunk(*guid, *owner, &stored, size);
            }
        }
    }
    Ok(list.to_bytes())
}

struct BundleChange {
    /// Where the table describes the bundle.
    row: usize,
    /// The bundle's list, when the table itself holds it.
    inline: Vec<u8>,
    new_list: Option<Vec<u8>>,
    list_place: Option<Location>,
    places: Vec<Location>,
}

struct Changes {
    path: PathBuf,
    /// Where the table places a chunk, and its new place.
    chunks: Vec<(usize, Location)>,
    bundles: Vec<BundleChange>,
}

impl Changes {
    fn is_empty(&self) -> bool {
        self.chunks.is_empty() && self.bundles.is_empty()
    }

    /// The whole table with everything changed. `numbers` are the archives'.
    fn apply(&self, numbers: &[u32]) -> Result<Vec<u8>> {
        let settle = |place: &Location| {
            let cas = if place.cas & DRAFT == DRAFT { numbers[(place.cas & !DRAFT) as usize] } else { place.cas };
            Location { cas, ..*place }
        };
        let mut raw = std::fs::read(&self.path)?;
        for (row, place) in &self.chunks {
            let place = settle(place);
            put(&mut raw, SIGNATURE_SIZE + row, &[place.cas, place.offset, place.size]);
        }
        for bundle in &self.bundles {
            let places: Vec<_> = bundle.list_place.iter().chain(&bundle.places).map(settle).collect();
            let data = contents(&bundle.inline, &places);
            let at = (raw.len() - SIGNATURE_SIZE) as u64;
            let entry = SIGNATURE_SIZE + bundle.row;
            put(&mut raw, entry + 4, &[data.len() as u32 | BUNDLE_FLAG, (at >> 32) as u32, at as u32]);
            raw.extend(data);
        }
        Ok(raw)
    }
}

/// A bundle's part of the table: a header, places, flags, inline names.
fn contents(inline: &[u8], places: &[Location]) -> Vec<u8> {
    // each place here names its archive, which its flag announces
    let flags_at = (BUNDLE_HEADER + 12 * places.len()) as u32;
    let inline_at = if inline.is_empty() { 0 } else { flags_at + places.len() as u32 };
    let start = BUNDLE_HEADER as u32;
    let head = [inline_at, inline.len() as u32, flags_at, places.len() as u32, start, start, start, 0];
    let mut out: Vec<u8> = head.iter().flat_map(|w| w.to_be_bytes()).collect();
    out.extend(places.iter().flat_map(|p| [p.cas, p.offset, p.size]).flat_map(u32::to_be_bytes));
    out.extend(std::iter::repeat_n(1u8, places.len()));
    out.extend(inline);
    out
}

/// The sizes of an install chunk's archives, by number.
pub fn archive_sizes(list: &[u8]) -> Result<Vec<u32>> {
    if list.len() != LIST_SIZE || bytes::u32_le(list, 0)? != LIST_VERSION {
        return Err(Error::new("the list of archives has an unknown layout"));
    }
    (0..=ARCHIVE_LIMIT as usize).map(|i| bytes::u32_le(list, 4 + 4 * i)).collect()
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

fn put(raw: &mut [u8], at: usize, words: &[u32]) {
    for (i, word) in words.iter().enumerate() {
        raw[at + 4 * i..at + 4 * i + 4].copy_from_slice(&word.to_be_bytes());
    }
}

fn save(path: &Path, data: &[u8]) -> Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::write(path, data)?;
    Ok(())
}

/// The first numbers no archive of the game has.
fn free_archives(archive: &Archive, count: usize) -> Result<Vec<u32>> {
    let folder = archive.install_chunk(HOME).ok_or_else(|| Error::new("the game has no shared install chunk"))?;
    let mut out = Vec::new();
    for number in 1..=ARCHIVE_LIMIT {
        let cas = folder << 8 | number;
        if out.len() < count && !archive.root.join(archive.cas_inside(cas)?).exists() {
            out.push(cas);
        }
    }
    if out.len() < count {
        return Err(Error::new("the game has too few free archive numbers"));
    }
    Ok(out)
}

/// Tells a texture where its second and third mip start once stored.
pub fn texture_header(raw: &[u8]) -> Result<Vec<u8>> {
    let mut out = raw.to_vec();
    let mips = crate::texture::Texture::parse(raw)?.mips;
    let whole: usize = mips.iter().sum();
    for (word, count) in [(0, 1), (1, 2)] {
        let at: usize = mips.iter().take(count).sum();
        let start = if at < whole { stored_start(at) } else { 0 };
        bytes::slice(&out, 4 * word, 4)?;
        out[4 * word..4 * word + 4].copy_from_slice(&(start as u32).to_le_bytes());
    }
    Ok(out)
}
