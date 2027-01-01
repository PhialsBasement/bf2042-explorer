//! A bundle's list of files, taken apart so that files can be added.
use std::collections::{HashMap, HashSet};

use crate::archive::{Guid, Location};
use crate::archives::Stored;
use crate::overlay::New;
use crate::{bytes, Error, Result};

const HEADER_SIZE: usize = 36;
const MAGIC: u32 = 0x9d79_8ed6;
const SUM_SIZE: usize = 20;
const META_SIZE: usize = 16;
const CHUNK_SIZE: usize = 24;
const NOWHERE: usize = u32::MAX as usize;
/// Offsets in the header count from here.
const BASE: usize = 4;
/// What the list of chunk tags starts with, before its size.
const TAGS_NAME: &[u8] = b"\x01chunkMeta\0";
const TAG_SIZE: usize = 20;
/// A chunk's tag: a hash, then a note that it has no more to say.
const TAG_START: &[u8] = b"\x82\x12\x08h32\0";
const TAG_END: &[u8] = b"\x02meta\0\x01\0\0";

pub type Sum = [u8; SUM_SIZE];

/// What a file that is no EBX has besides its name and data.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Resource {
    pub kind: u32,
    /// What EBX files refer to it by.
    pub id: u64,
    pub meta: [u8; META_SIZE],
}

#[derive(Clone)]
struct Named {
    /// Where its name starts in the names.
    name: u32,
    size: u32,
}

#[derive(Clone, Default)]
pub struct BundleList {
    sums: [Vec<Sum>; 3],
    ebx: Vec<Named>,
    resources: Vec<(Named, Resource)>,
    chunks: Vec<[u8; CHUNK_SIZE]>,
    /// The hash of each chunk's owner, in the order of the chunks.
    owners: Vec<u32>,
    names: Vec<u8>,
}

fn rows<const N: usize>(data: &[u8], at: usize, count: usize) -> Result<Vec<[u8; N]>> {
    let size = count.checked_mul(N).ok_or_else(|| Error::new("bundle list is damaged"))?;
    Ok(bytes::slice(data, at, size)?.as_chunks().0.to_vec())
}

/// Numbers in seven bit pieces, the lowest first.
fn packed_number(mut value: usize) -> Vec<u8> {
    let mut out = Vec::new();
    while value > 0x7f {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
    out
}

impl BundleList {
    pub fn parse(data: &[u8]) -> Result<BundleList> {
        let word = |i: usize| bytes::u32_le(data, BASE + 4 * i).map(|w| w as usize);
        if word(0)? != MAGIC as usize || bytes::u32_be(data, 0)? as usize != data.len() - BASE {
            return Err(Error::new("not a bundle list"));
        }
        let (total, ebx, resources, chunks) = (word(1)?, word(2)?, word(3)?, word(4)?);
        if total == 0 && data.len() == HEADER_SIZE {
            return Ok(BundleList::default());
        }
        let (names_at, tags_size) = (BASE + word(5)?, word(7)?);
        // without tags, the names go on to the end
        let tags_at = if tags_size == 0 { data.len() } else { BASE + word(6)? };
        if ebx + resources + chunks != total || total > data.len() {
            return Err(Error::new("bundle list's counts do not add up"));
        }
        let mut sums: Vec<Sum> = rows(data, HEADER_SIZE, total)?;
        let chunk_sums = sums.split_off(ebx + resources);
        let resource_sums = sums.split_off(ebx);
        let ebx_at = HEADER_SIZE + SUM_SIZE * total;
        let resources_at = ebx_at + 8 * ebx;
        let chunks_at = resources_at + (8 + 4 + META_SIZE + 8) * resources;
        let named = |at: usize| Ok::<_, Error>(Named { name: bytes::u32_le(data, at)?, size: bytes::u32_le(data, at + 4)? });
        let tail = tags_at.checked_sub(names_at).ok_or_else(|| Error::new("bundle list has no names"))?;
        Ok(BundleList {
            sums: [sums, resource_sums, chunk_sums],
            ebx: (0..ebx).map(|i| named(ebx_at + 8 * i)).collect::<Result<_>>()?,
            resources: (0..resources)
                .map(|i| {
                    let (kinds, metas) = (resources_at + 8 * resources, resources_at + 12 * resources);
                    let ids = metas + META_SIZE * resources;
                    let resource = Resource {
                        kind: bytes::u32_le(data, kinds + 4 * i)?,
                        meta: bytes::array(data, metas + META_SIZE * i)?,
                        id: bytes::u64_le(data, ids + 8 * i)?,
                    };
                    Ok((named(resources_at + 8 * i)?, resource))
                })
                .collect::<Result<_>>()?,
            owners: owners(bytes::slice(data, tags_at, tags_size)?, &rows(data, chunks_at, chunks)?)?,
            chunks: rows(data, chunks_at, chunks)?,
            names: bytes::slice(data, names_at, tail)?.to_vec(),
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = vec![0; HEADER_SIZE];
        self.sums.iter().for_each(|sums| out.extend(sums.as_flattened()));
        let row = |out: &mut Vec<u8>, file: &Named| [file.name, file.size].iter().for_each(|w| out.extend(w.to_le_bytes()));
        self.ebx.iter().for_each(|file| row(&mut out, file));
        self.resources.iter().for_each(|(file, _)| row(&mut out, file));
        self.resources.iter().for_each(|(_, r)| out.extend(r.kind.to_le_bytes()));
        self.resources.iter().for_each(|(_, r)| out.extend(r.meta));
        self.resources.iter().for_each(|(_, r)| out.extend(r.id.to_le_bytes()));
        out.extend(self.chunks.as_flattened());
        let names_at = out.len();
        out.extend(&self.names);
        let tags_at = out.len();
        if !self.chunks.is_empty() {
            out.extend(TAGS_NAME);
            out.extend(packed_number(self.chunks.len() * TAG_SIZE + 1));
            for chunk in by_id(&self.chunks) {
                out.extend([TAG_START, &self.owners[chunk].to_le_bytes(), TAG_END].concat());
            }
            out.push(0);
        }
        let counts = [self.ebx.len() + self.resources.len() + self.chunks.len(), self.ebx.len(), self.resources.len(), self.chunks.len()];
        // a list without files says that its names are nowhere
        let names_place = if counts[0] == 0 { NOWHERE } else { names_at - BASE };
        let tags_place = if self.chunks.is_empty() { 0 } else { tags_at - BASE };
        let places = [names_place, tags_place, out.len() - tags_at];
        let size = (out.len() - BASE) as u32;
        out[..4].copy_from_slice(&size.to_be_bytes());
        out[4..8].copy_from_slice(&MAGIC.to_le_bytes());
        for (i, value) in counts.into_iter().chain(places).enumerate() {
            out[8 + 4 * i..12 + 4 * i].copy_from_slice(&(value as u32).to_le_bytes());
        }
        out
    }

    fn name(&mut self, name: &str, size: u32) -> Result<Named> {
        let start = u32::try_from(self.names.len()).map_err(|_| Error::new("a bundle has too many names"))?;
        self.names.extend(name.as_bytes());
        self.names.push(0);
        Ok(Named { name: start, size })
    }

    /// `size` is what the file unpacks to, and `sum` is that of the file as its
    /// archive has it.
    pub fn add_ebx(&mut self, name: &str, size: u32, sum: Sum) -> Result<()> {
        let row = self.name(name, size)?;
        self.ebx.push(row);
        self.sums[0].push(sum);
        Ok(())
    }

    pub fn add_resource(&mut self, name: &str, resource: Resource, size: u32, sum: Sum) -> Result<()> {
        let row = self.name(name, size)?;
        self.resources.push((row, resource));
        self.sums[1].push(sum);
        Ok(())
    }

    /// `owner` is the hash of the name of the mesh or texture it belongs to,
    /// which the game finds it by. The bundle has the chunk from `start` on,
    /// but `sum` is always that of the whole chunk.
    pub fn add_chunk(&mut self, guid: Guid, owner: u32, start: u32, size: u32, sum: Sum) {
        let mut row = [0; CHUNK_SIZE];
        row[..16].copy_from_slice(&guid);
        row[16..20].copy_from_slice(&start.to_le_bytes());
        row[20..].copy_from_slice(&size.to_le_bytes());
        self.chunks.push(row);
        self.sums[2].push(sum);
        self.owners.push(owner);
    }

    /// Chunks are tagged with the hash of their owner's name. `new` has the new
    /// hashes by the old ones.
    pub fn retag(&mut self, new: &HashMap<u32, u32>) {
        for owner in &mut self.owners {
            *owner = new.get(owner).copied().unwrap_or(*owner);
        }
    }

    /// The id of each chunk, and the hash of its owner's name.
    pub fn owners(&self) -> impl Iterator<Item = (Guid, u32)> + '_ {
        self.chunks.iter().map(id_of).zip(self.owners.iter().copied())
    }

    /// The names of all files with their types; an EBX file has none.
    fn files(&self) -> impl Iterator<Item = Result<(Option<u32>, String)>> + '_ {
        let ebx = self.ebx.iter().map(|file| (None, file));
        let all = ebx.chain(self.resources.iter().map(|(file, resource)| (Some(resource.kind), file)));
        all.map(|(kind, file)| Ok((kind, bytes::text(&self.names, file.name as usize)?)))
    }

    pub fn resources(&self) -> impl Iterator<Item = &Resource> {
        self.resources.iter().map(|(_, resource)| resource)
    }

    /// The meta and id of a resource, by its name and kind.
    pub fn resource(&self, name: &str, kind: u32) -> Option<Resource> {
        self.resources
            .iter()
            .filter(|(_, r)| r.kind == kind)
            .find(|(file, _)| bytes::text(&self.names, file.name as usize).is_ok_and(|n| n == name))
            .map(|(_, resource)| *resource)
    }
}

/// What a map is to have: files by type and name, and chunks by id. The chunks
/// of those files come with them.
#[derive(Default)]
pub struct Wanted {
    pub files: HashSet<(Option<u32>, String)>,
    pub chunks: HashSet<Guid>,
    /// The bundles that the map has, by the last part of their names.
    pub bundles: HashSet<String>,
}

/// A list together with where its files are, in the same order.
#[derive(Default)]
pub struct Placed {
    pub list: BundleList,
    /// Of the EBX files, the resources and the chunks.
    places: [Vec<Location>; 3],
}

impl Placed {
    pub fn parse(data: &[u8], mut places: Vec<Location>) -> Result<Placed> {
        let list = BundleList::parse(data)?;
        let (ebx, resources) = (list.ebx.len(), list.resources.len());
        if places.len() != ebx + resources + list.chunks.len() {
            return Err(Error::new("a bundle does not place all that it lists"));
        }
        let chunks = places.split_off(ebx + resources);
        let of_resources = places.split_off(ebx);
        Ok(Placed { list, places: [places, of_resources, chunks] })
    }

    /// Where each listed file is, in the list's order.
    pub fn places(&self) -> Vec<Location> {
        self.places.concat()
    }

    /// How many files it lists, without the chunks. They are numbered with the
    /// EBX files first.
    pub fn file_count(&self) -> usize {
        self.list.ebx.len() + self.list.resources.len()
    }

    /// Which of the lists has a file, and where in it.
    fn sort(&self, number: usize) -> (usize, usize) {
        number.checked_sub(self.list.ebx.len()).map_or((0, number), |number| (1, number))
    }

    fn row(&mut self, number: usize) -> &mut Named {
        match self.sort(number) {
            (0, row) => &mut self.list.ebx[row],
            (_, row) => &mut self.list.resources[row].0,
        }
    }

    /// The type, name and place of a file.
    pub fn file(&self, number: usize) -> Result<((Option<u32>, String), Location)> {
        let (sort, row) = self.sort(number);
        let (kind, file) = if sort == 0 { (None, &self.list.ebx[row]) } else { (Some(self.list.resources[row].1.kind), &self.list.resources[row].0) };
        Ok(((kind, bytes::text(&self.list.names, file.name as usize)?), self.places[sort][row]))
    }

    /// Give a file another name of the same length.
    pub fn rename_file(&mut self, number: usize, name: &str) -> Result<()> {
        let start = self.row(number).name as usize;
        let spelled = self.list.names.get_mut(start..start + name.len()).ok_or_else(|| Error::new("a bundle's names are damaged"))?;
        spelled.copy_from_slice(name.as_bytes());
        Ok(())
    }

    /// Put other data in a file's place.
    pub fn replace_file(&mut self, number: usize, stored: Stored) {
        let (sort, row) = self.sort(number);
        self.row(number).size = stored.size;
        self.list.sums[sort][row] = stored.sum;
        self.places[sort][row] = stored.place;
    }

    /// List files that the bundle did not have.
    pub fn add_all<'a>(&mut self, files: impl Iterator<Item = (&'a New, Stored)>) -> Result<()> {
        let mut known = self.list.files().collect::<Result<HashSet<_>>>()?;
        let mut chunks: HashSet<Guid> = self.list.chunks.iter().map(id_of).collect();
        for (file, stored) in files {
            let is_new = match file {
                New::Ebx(name) => known.insert((None, name.clone())),
                New::Resource(name, resource) => known.insert((Some(resource.kind), name.clone())),
                New::Chunk(guid, _) | New::Streamed(guid, ..) => chunks.insert(*guid),
            };
            if !is_new {
                return Err(Error::new(format!("a bundle would have {file} twice")));
            }
            self.add(file, stored)?;
        }
        Ok(())
    }

    fn add(&mut self, file: &New, Stored { place, size, sum }: Stored) -> Result<()> {
        match file {
            New::Ebx(name) => {
                self.places[0].push(place);
                self.list.add_ebx(name, size, sum)?;
            }
            New::Resource(name, resource) => {
                self.places[1].push(place);
                self.list.add_resource(name, *resource, size, sum)?;
            }
            New::Chunk(guid, owner) => {
                self.places[2].push(place);
                self.list.add_chunk(*guid, *owner, 0, size, sum);
            }
            New::Streamed(guid, owner, start) => {
                self.places[2].push(Stored { place, size, sum }.tail(*start)?);
                self.list.add_chunk(*guid, *owner, *start, size - start, sum);
            }
        }
        Ok(())
    }

    /// Take over what is wanted from another bundle and not here yet.
    /// `known` has what was taken before.
    pub fn take(&mut self, from: &Placed, wanted: &Wanted, known: &mut Wanted) -> Result<()> {
        let list = &from.list;
        let name = |file: &Named| bytes::text(&list.names, file.name as usize);
        let mut is_new = |key: (Option<u32>, String)| wanted.files.contains(&key) && known.files.insert(key);
        for (number, file) in list.ebx.iter().enumerate() {
            let name = name(file)?;
            if is_new((None, name.clone())) {
                self.list.add_ebx(&name, file.size, list.sums[0][number])?;
                self.places[0].push(from.places[0][number]);
            }
        }
        for (number, (file, resource)) in list.resources.iter().enumerate() {
            let name = name(file)?;
            if is_new((Some(resource.kind), name.clone())) {
                self.list.add_resource(&name, *resource, file.size, list.sums[1][number])?;
                self.places[1].push(from.places[1][number]);
            }
        }
        let owners: HashSet<u32> = wanted.files.iter().filter(|(kind, _)| kind.is_some()).map(|(_, name)| bytes::name_hash(name)).collect();
        for (number, (guid, owner)) in list.owners().enumerate() {
            if (wanted.chunks.contains(&guid) || owners.contains(&owner)) && known.chunks.insert(guid) {
                self.places[2].push(from.places[2][number]);
                self.list.chunks.push(list.chunks[number]);
                self.list.owners.push(owner);
                self.list.sums[2].push(list.sums[2][number]);
            }
        }
        Ok(())
    }
}

fn id_of(chunk: &[u8; CHUNK_SIZE]) -> Guid {
    std::array::from_fn(|i| chunk[i])
}

/// The numbers of chunks in the order of their ids. Chunks are listed by where
/// they are in the archives, but their tags are in this order.
fn by_id(chunks: &[[u8; CHUNK_SIZE]]) -> Vec<usize> {
    let mut out: Vec<usize> = (0..chunks.len()).collect();
    out.sort_by_key(|&number| id_of(&chunks[number]));
    out
}

/// The hash of each chunk's owner, from the list's tags.
fn owners(data: &[u8], chunks: &[[u8; CHUNK_SIZE]]) -> Result<Vec<u32>> {
    if chunks.is_empty() && data.is_empty() {
        return Ok(Vec::new());
    }
    let start = TAGS_NAME.len() + packed_number(chunks.len() * TAG_SIZE + 1).len();
    let tags: Vec<[u8; TAG_SIZE]> = rows(data, start, chunks.len())?;
    let is_plain = |tag: &[u8; TAG_SIZE]| tag.starts_with(TAG_START) && tag.ends_with(TAG_END);
    if !data.starts_with(TAGS_NAME) || !tags.iter().all(is_plain) || data.len() != start + chunks.len() * TAG_SIZE + 1 {
        return Err(Error::new("bundle list has chunk tags of an unknown form"));
    }
    let mut out = vec![0; chunks.len()];
    for (tag, chunk) in tags.iter().zip(by_id(chunks)) {
        out[chunk] = bytes::u32_le(tag, TAG_START.len())?;
    }
    Ok(out)
}
