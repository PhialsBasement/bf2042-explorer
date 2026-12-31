//! A bundle's list of files, taken apart so that files can be added.
use sha1::{Digest, Sha1};

use crate::archive::Guid;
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
    names: Vec<u8>,
    tags: Vec<[u8; TAG_SIZE]>,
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
            chunks: rows(data, chunks_at, chunks)?,
            names: bytes::slice(data, names_at, tail)?.to_vec(),
            tags: tags(bytes::slice(data, tags_at, tags_size)?, chunks)?,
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
        if !self.tags.is_empty() {
            out.extend(TAGS_NAME);
            out.extend(packed_number(self.tags.len() * TAG_SIZE + 1));
            out.extend(self.tags.as_flattened());
            out.push(0);
        }
        let counts = [self.ebx.len() + self.resources.len() + self.chunks.len(), self.ebx.len(), self.resources.len(), self.chunks.len()];
        // a list without files says that its names are nowhere
        let names_place = if counts[0] == 0 { NOWHERE } else { names_at - BASE };
        let tags_place = if self.tags.is_empty() { 0 } else { tags_at - BASE };
        let places = [names_place, tags_place, out.len() - tags_at];
        let size = (out.len() - BASE) as u32;
        out[..4].copy_from_slice(&size.to_be_bytes());
        out[4..8].copy_from_slice(&MAGIC.to_le_bytes());
        for (i, value) in counts.into_iter().chain(places).enumerate() {
            out[8 + 4 * i..12 + 4 * i].copy_from_slice(&(value as u32).to_le_bytes());
        }
        out
    }

    pub fn ebx_count(&self) -> usize {
        self.ebx.len()
    }

    pub fn resource_count(&self) -> usize {
        self.resources.len()
    }

    fn name(&mut self, name: &str, size: usize) -> Named {
        let start = self.names.len() as u32;
        self.names.extend(name.as_bytes());
        self.names.push(0);
        Named { name: start, size: size as u32 }
    }

    /// `stored` is the file as its archive has it, `size` what it unpacks to.
    pub fn add_ebx(&mut self, name: &str, stored: &[u8], size: usize) {
        let row = self.name(name, size);
        self.ebx.push(row);
        self.sums[0].push(Sha1::digest(stored).into());
    }

    pub fn add_resource(&mut self, name: &str, resource: Resource, stored: &[u8], size: usize) {
        let row = self.name(name, size);
        self.resources.push((row, resource));
        self.sums[1].push(Sha1::digest(stored).into());
    }

    /// `owner` is the hash of the name of the mesh or texture it belongs to,
    /// which the game finds it by.
    pub fn add_chunk(&mut self, guid: Guid, owner: u32, stored: &[u8], size: usize) {
        let mut row = [0; CHUNK_SIZE];
        row[..16].copy_from_slice(&guid);
        row[20..].copy_from_slice(&(size as u32).to_le_bytes());
        self.chunks.push(row);
        self.sums[2].push(Sha1::digest(stored).into());
        let tag = [TAG_START, &owner.to_le_bytes(), TAG_END].concat();
        self.tags.push(std::array::from_fn(|i| tag[i]));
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

fn tags(data: &[u8], chunks: usize) -> Result<Vec<[u8; TAG_SIZE]>> {
    if chunks == 0 && data.is_empty() {
        return Ok(Vec::new());
    }
    let start = TAGS_NAME.len() + packed_number(chunks * TAG_SIZE + 1).len();
    let out: Vec<[u8; TAG_SIZE]> = rows(data, start, chunks)?;
    let is_plain = |tag: &[u8; TAG_SIZE]| tag.starts_with(TAG_START) && tag.ends_with(TAG_END);
    if !data.starts_with(TAGS_NAME) || !out.iter().all(is_plain) || data.len() != start + chunks * TAG_SIZE + 1 {
        return Err(Error::new("bundle list has chunk tags of an unknown form"));
    }
    Ok(out)
}
