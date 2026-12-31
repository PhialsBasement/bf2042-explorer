//! Write new mesh files from nothing: rigid models for scenery.
//!
//! A file is a header, its levels of detail, their sections, their names,
//! which sections are drawn when, and where in all that the pointers are.
use glam::Vec3;
use sha1::{Digest, Sha1};

use crate::archive::Guid;
use crate::boxes::Bounds;
use crate::mesh::{Mesh, INDEX_16};
use crate::mesh_write;
use crate::model::Model;
use crate::{bytes, Error, Result};

const HEADER_SIZE: usize = 0xb0;
const LOD_SIZE: usize = 0xa0;
const SECTION_SIZE: usize = 0xf0;
const LOD_LIMIT: usize = 6;
/// Each way of drawing has its own list of sections.
const WAYS: usize = 5;
/// The first list is what is seen, the last two are for shadows.
const SEEN: usize = 0;
const NEAR_SHADOWS: usize = 3;
const FAR_SHADOWS: usize = 4;
const TRIANGLE_LIST: u8 = 3;
/// How the numbers of a section with no name are made up.
const NO_NAME: &str = "";

// what a vertex holds: its use, the format, and a stream of its own for each
const SEEN_ELEMENTS: [(u8, u8, u16); 4] = [(0x01, 0x08, 8), (0x09, 0x08, 8), (0x06, 0x08, 8), (0x21, 0x06, 4)];
const SHADOW_ELEMENTS: [(u8, u8, u16); 1] = [(0x01, 0x08, 8)];
const ELEMENT_LIMIT: usize = 16;

/// One level of detail: what is seen for each material, by its name.
pub struct Level<'a> {
    pub sections: Vec<(&'a str, &'a Model)>,
}

pub struct NewMesh {
    pub file: Vec<u8>,
    /// What the bundle's list says about the file.
    pub meta: [u8; 16],
    pub chunks: Vec<(Guid, Vec<u8>)>,
    pub bounds: Bounds,
}

/// A file with places to fill in later, and a list of where pointers are.
#[derive(Default)]
struct Draft {
    data: Vec<u8>,
    pointers: Vec<u32>,
}

impl Draft {
    fn put(&mut self, at: usize, value: &[u8]) {
        self.data[at..at + value.len()].copy_from_slice(value);
    }

    fn word(&mut self, at: usize, value: usize) {
        self.put(at, &(value as u32).to_le_bytes());
    }

    fn point(&mut self, at: usize, to: usize) {
        self.put(at, &(to as u64).to_le_bytes());
        self.pointers.push(at as u32);
    }

    fn text(&mut self, text: &str) -> usize {
        self.data.extend(text.as_bytes());
        self.data.push(0);
        self.data.len() - text.len() - 1
    }

    fn align(&mut self, alignment: usize) {
        self.data.resize(self.data.len().next_multiple_of(alignment), 0);
    }
}

/// The mesh called `path`. `ids` gives each level's chunk.
pub fn build(path: &str, levels: &[Level], ids: &[Guid]) -> Result<NewMesh> {
    if levels.is_empty() || levels.len() > LOD_LIMIT || ids.len() != levels.len() {
        return Err(Error::new("a mesh has one to six levels of detail"));
    }
    if levels.iter().any(|level| level.sections.is_empty() || level.sections.len() > 100) {
        return Err(Error::new("a level of detail has no sections, or too many"));
    }
    // every level has a section per material, and one for all their shadows
    let shadows: Vec<Model> = levels.iter().map(|level| together(level.sections.iter().map(|(_, model)| *model))).collect();
    let bounds = Bounds::around(shadows.iter().flat_map(|model| model.positions.iter().copied()));
    let mut file = layout(path, levels, ids, bounds);
    let parsed = Mesh::parse(&file.data)?;
    let mut chunks = Vec::new();
    for ((lod, level), (shadow, id)) in parsed.lods.iter().zip(levels).zip(shadows.iter().zip(ids)) {
        let models: Vec<Option<&Model>> = level.sections.iter().map(|(_, m)| Some(*m)).chain([Some(shadow)]).collect();
        chunks.push((*id, mesh_write::rebuild(&mut file.data, lod, &models)?));
    }
    let pointers_at = file.data.len();
    file.data.extend(file.pointers.iter().flat_map(|p| p.to_le_bytes()));
    let mut meta = [0; 16];
    meta[..4].copy_from_slice(&(pointers_at as u32).to_le_bytes());
    meta[8..12].copy_from_slice(&((4 * file.pointers.len()) as u32).to_le_bytes());
    meta[12..14].copy_from_slice(&(HEADER_SIZE as u16).to_le_bytes());
    meta[14..].copy_from_slice(&(SECTION_SIZE as u16).to_le_bytes());
    Ok(NewMesh { file: file.data, meta, chunks, bounds })
}

/// Several models as one.
pub(crate) fn together<'a>(models: impl Iterator<Item = &'a Model>) -> Model {
    let mut out = Model::default();
    for model in models {
        let start = out.positions.len() as u32;
        out.positions.extend(&model.positions);
        out.normals.extend(&model.normals);
        out.uvs.extend(&model.uvs);
        out.influences.extend(model.influences.iter().cloned());
        out.indices.extend(model.indices.iter().map(|i| i + start));
    }
    out
}

fn put_bounds(file: &mut Draft, at: usize, low: Vec3, high: Vec3) {
    file.put(at, bytemuck::bytes_of(&[low.extend(0.0).to_array(), high.extend(0.0).to_array()]));
}

fn layout(path: &str, levels: &[Level], ids: &[Guid], bounds: Bounds) -> Draft {
    let mut file = Draft::default();
    let lods_at = HEADER_SIZE;
    let sections_at = lods_at + LOD_SIZE * levels.len();
    let counts: Vec<usize> = levels.iter().map(|level| level.sections.len() + 1).collect();
    let total: usize = counts.iter().sum();
    file.data.resize(sections_at + SECTION_SIZE * total, 0);

    // names come first, as everything points at them
    let mut names = Vec::new();
    for (i, level) in levels.iter().enumerate() {
        let sections: Vec<usize> = level.sections.iter().map(|(name, _)| file.text(name)).chain([0]).collect();
        let shadow = file.text(NO_NAME);
        let whole = file.text(&format!("Mesh:{path}_lod{i}"));
        names.push((sections, shadow, whole));
    }
    let name = file.text(path);
    file.align(16);
    let mut lists = Vec::new();
    for count in &counts {
        let start = file.data.len();
        // what is seen, then the shadow's section for near and for far
        file.data.extend((0..*count).chain([count - 1]).map(|i| i as u8));
        lists.push(start);
    }
    file.align(16);

    let mut first = 0;
    for (i, level) in levels.iter().enumerate() {
        let lod = lods_at + LOD_SIZE * i;
        let count = counts[i];
        let own = sections_at + SECTION_SIZE * first;
        file.put(lod + 4, &u16::MAX.to_le_bytes());
        file.word(lod + 8, count);
        file.point(lod + 0xc, own);
        let (sections, shadow, whole) = &names[i];
        for k in 0..count {
            let is_shadow = k + 1 == count;
            let text = if is_shadow { *shadow } else { sections[k] };
            let title = if is_shadow { NO_NAME } else { level.sections[k].0 };
            section(&mut file, own + SECTION_SIZE * k, text, title, k, is_shadow, path, bounds);
        }
        // what is seen: all but the last section, which is only for shadows
        for way in 0..WAYS {
            let (from, many) = match way {
                SEEN => (0, count - 1),
                NEAR_SHADOWS => (count - 1, 1),
                FAR_SHADOWS => (count, 1),
                _ => (count - 1, 0),
            };
            file.word(lod + 0x14 + 12 * way, many);
            file.point(lod + 0x18 + 12 * way, lists[i] + from);
        }
        let is_last = i + 1 == levels.len();
        file.word(lod + 0x50, if is_last { 0x8041 } else { 0x8040 });
        file.put(lod + 0x54, &INDEX_16.to_le_bytes());
        file.put(lod + 0x68, &ids[i]);
        file.put(lod + 0x78, &u32::MAX.to_le_bytes());
        file.point(lod + 0x7c, *whole);
        file.point(lod + 0x84, whole + "Mesh:".len());
        let short = path.rfind('/').map_or(0, |slash| slash + 1);
        file.point(lod + 0x8c, whole + "Mesh:".len() + short);
        file.put(lod + 0x94, &bytes::name_hash(&format!("{path}_lod{i}")).to_le_bytes());
        first += count;
    }

    put_bounds(&mut file, 0, bounds.low, bounds.high);
    for i in 0..levels.len() {
        file.point(0x20 + 8 * i, lods_at + LOD_SIZE * i);
    }
    file.point(0x58, name);
    file.point(0x60, name + path.rfind('/').map_or(0, |slash| slash + 1));
    file.put(0x68, &bytes::name_hash(path).to_le_bytes());
    file.data[0x6d] = 5;
    file.put(0x94, &[0x01, 0xff, 0xff, 0x90, 0x1f, 0x7f, 0x00, 0x00]);
    file.put(0x9c, &(levels.len() as u16).to_le_bytes());
    file.put(0x9e, &(total as u16).to_le_bytes());
    let mut before = 0;
    for (i, count) in counts.iter().enumerate() {
        file.put(0xa0 + 2 * i, &(before as u16).to_le_bytes());
        before += count;
    }
    file
}

#[allow(clippy::too_many_arguments)]
fn section(file: &mut Draft, at: usize, text: usize, title: &str, material: usize, is_shadow: bool, path: &str, bounds: Bounds) {
    let elements: &[(u8, u8, u16)] = if is_shadow { &SHADOW_ELEMENTS } else { &SEEN_ELEMENTS };
    file.point(at + 8, text);
    file.put(at + 0x1a, &[0x80, if is_shadow { 0x04 } else { 0x0a }]);
    file.put(at + 0x1c, &(if is_shadow { 0 } else { material as u16 }).to_le_bytes());
    file.data[at + 0x1e] = elements.iter().map(|e| e.2 as u8).sum();
    file.data[at + 0x1f] = TRIANGLE_LIST;
    // how large the texture is on it, in six steps; one where it has none
    file.put(at + 0x3c, bytemuck::bytes_of(&[1f32; 6]));
    for i in 0..ELEMENT_LIMIT {
        let element = elements.get(i).map_or([0, 0, 0xff, 0], |e| [e.0, e.1, 0, i as u8]);
        file.put(at + 0x54 + 4 * i, &element);
        file.put(at + 0x94 + 2 * i, &elements.get(i).map_or(0, |e| e.2).to_le_bytes());
    }
    file.put(at + 0xb4, &[elements.len() as u8, elements.len() as u8]);
    // tells this mesh's materials from all others
    let id = Sha1::digest(format!("{path}/{title}"));
    file.put(at + 0xb8, &id[..8]);
    file.put(at + 0xc0, &bytes::name_hash(title).to_le_bytes());
    put_bounds(file, at + 0xd0, bounds.low, bounds.high);
}
