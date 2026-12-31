//! Meshes: levels of detail, split into sections by material.
use half::f16;

use crate::archive::Guid;
use crate::store::Store;
use crate::{bytes, Error, Result};

const LODS_AT: usize = 0x20;
const LOD_LIMIT: usize = 6;
const SECTION_SIZE: usize = 0xf0;
const STREAM_LIMIT: usize = 16;
const SKINNED: u32 = 1;
// RenderFormat numbers
pub(crate) const INDEX_16: u32 = 33;
pub(crate) const INDEX_32: u32 = 46;

// what a vertex element is for
const POSITION: u8 = 1;
const BONES: [u8; 2] = [2, 3];
const WEIGHTS: [u8; 2] = [4, 5];
const NORMAL: u8 = 6;
const UV: u8 = 0x21;

#[derive(Debug, Clone, Copy)]
pub struct Element {
    pub usage: u8,
    pub format: u8,
    pub offset: u8,
    pub stream: u8,
}

#[derive(Debug, Clone)]
pub struct Section {
    /// Where the mesh file describes it.
    pub(crate) at: usize,
    /// Empty for the copies that only cast shadows.
    pub name: String,
    pub material: u16,
    pub triangles: usize,
    pub(crate) first_index: usize,
    pub(crate) vertex_offset: usize,
    pub vertices: usize,
    /// Skeleton bone for each number the vertices use.
    pub bones: Vec<u16>,
    pub elements: Vec<Element>,
    pub(crate) strides: Vec<usize>,
}

#[derive(Debug, Clone)]
pub struct Lod {
    /// Where the mesh file describes it.
    pub(crate) at: usize,
    pub sections: Vec<Section>,
    pub(crate) index_size: usize,
    pub(crate) index_bytes: usize,
    pub(crate) vertex_bytes: usize,
    pub chunk: Guid,
}

#[derive(Debug, Clone)]
pub struct Mesh {
    pub name: String,
    pub skinned: bool,
    pub low: [f32; 3],
    pub high: [f32; 3],
    pub lods: Vec<Lod>,
}

/// One section's geometry, ready to draw or export.
#[derive(Debug, Clone, Default)]
pub struct Shape {
    pub name: String,
    pub material: u16,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    /// Up to eight skeleton bones per vertex; weights add up to one.
    pub bones: Vec<[u16; 8]>,
    pub weights: Vec<[f32; 8]>,
    pub indices: Vec<u32>,
}

fn text_at(raw: &[u8], at: u64) -> Result<String> {
    if at == 0 {
        return Ok(String::new());
    }
    bytes::text(raw, at as usize)
}

impl Section {
    /// Where the mesh file describes it.
    pub fn at(&self) -> usize {
        self.at
    }

    fn parse(raw: &[u8], at: usize) -> Result<Section> {
        bytes::slice(raw, at, SECTION_SIZE)?;
        let bones_at = bytes::u64_le(raw, at + 0x10)? as usize;
        let bone_count = if bones_at == 0 { 0 } else { bytes::u16_le(raw, at + 0x18)? as usize };
        let word = |offset| Ok::<usize, Error>(bytes::u32_le(raw, at + offset)? as usize);
        let (elements, streams) = (raw[at + 0xb4] as usize, raw[at + 0xb5] as usize);
        if elements > STREAM_LIMIT || streams > STREAM_LIMIT {
            return Err(Error::new("mesh section has too many vertex streams"));
        }
        Ok(Section {
            at,
            name: text_at(raw, bytes::u64_le(raw, at + 8)?)?,
            material: bytes::u16_le(raw, at + 0x1c)?,
            triangles: word(0x20)?,
            first_index: word(0x24)?,
            vertex_offset: word(0x28)?,
            vertices: word(0x2c)?,
            bones: (0..bone_count)
                .map(|i| bytes::u16_le(raw, bones_at + 2 * i))
                .collect::<Result<_>>()?,
            elements: raw[at + 0x54..][..4 * elements]
                .chunks_exact(4)
                .map(|e| Element { usage: e[0], format: e[1], offset: e[2], stream: e[3] })
                .collect(),
            strides: (0..streams).map(|i| raw[at + 0x94 + 2 * i] as usize).collect(),
        })
    }

    /// Every stream is its own run of bytes, one after another.
    pub(crate) fn stream_start(&self, stream: usize) -> usize {
        self.vertex_offset + self.strides[..stream].iter().sum::<usize>() * self.vertices
    }

    /// One element of every vertex, as up to four numbers.
    fn read(&self, data: &[u8], usage: u8) -> Option<Vec<[f32; 4]>> {
        let element = self.elements.iter().find(|e| e.usage == usage)?;
        let stride = *self.strides.get(element.stream as usize)?;
        let start = self.stream_start(element.stream as usize) + element.offset as usize;
        let size = element_size(element.format)?;
        (0..self.vertices)
            .map(|i| Some(decode(element.format, data.get(start + i * stride..)?.get(..size)?)))
            .collect()
    }

    fn shape(&self, lod: &Lod, data: &[u8]) -> Result<Shape> {
        let end = self.stream_start(self.strides.len());
        let index_end = (self.first_index + 3 * self.triangles) * lod.index_size;
        if end > lod.vertex_bytes || index_end > lod.index_bytes {
            return Err(Error::new("mesh section runs past its buffers"));
        }
        let start = lod.vertex_bytes + self.first_index * lod.index_size;
        let indices: Vec<u32> = bytes::slice(data, start, 3 * self.triangles * lod.index_size)?
            .chunks_exact(lod.index_size)
            .map(|b| b.iter().rev().fold(0, |n, &byte| n << 8 | byte as u32))
            .collect();
        if indices.iter().any(|&i| i as usize >= self.vertices) {
            return Err(Error::new("mesh triangle names a missing vertex"));
        }
        let positions: Vec<[f32; 3]> = self
            .read(data, POSITION)
            .ok_or_else(|| Error::new("mesh section has no positions"))?
            .into_iter()
            .map(|[x, y, z, _]| [x, y, z])
            .collect();
        let normals = match self.read(data, NORMAL) {
            Some(rows) => rows.into_iter().map(|[x, y, z, _]| [x, y, z]).collect(),
            None => smooth_normals(&positions, &indices),
        };
        let uvs = self.read(data, UV).unwrap_or_default();
        let (bones, weights) = self.skin(data).unwrap_or_default();
        Ok(Shape {
            name: self.name.clone(),
            material: self.material,
            positions,
            normals,
            uvs: uvs.into_iter().map(|[u, v, ..]| [u, v]).collect(),
            bones,
            weights,
            indices,
        })
    }

    #[allow(clippy::type_complexity)]
    fn skin(&self, data: &[u8]) -> Option<(Vec<[u16; 8]>, Vec<[f32; 8]>)> {
        let mut bones = vec![[0; 8]; self.vertices];
        let mut weights = vec![[0.0; 8]; self.vertices];
        self.elements.iter().find(|e| e.usage == BONES[0])?;
        for half in 0..2 {
            let Some(rows) = self.read(data, BONES[half]) else { break };
            // rigid parts name one bone and leave the weights out
            let amounts = self
                .read(data, WEIGHTS[half])
                .unwrap_or_else(|| vec![[1.0, 0.0, 0.0, 0.0]; self.vertices]);
            for (v, (row, amount)) in rows.iter().zip(amounts).enumerate() {
                for k in 0..4 {
                    let bone = self.bones.get(row[k] as usize);
                    bones[v][4 * half + k] = bone.copied().unwrap_or(row[k] as u16);
                    weights[v][4 * half + k] = amount[k];
                }
            }
        }
        for row in &mut weights {
            let total: f32 = row.iter().sum();
            if total > 0.0 {
                row.iter_mut().for_each(|w| *w /= total);
            }
        }
        Some((bones, weights))
    }
}

fn element_size(format: u8) -> Option<usize> {
    Some(match format {
        1 => 4,
        2 => 8,
        3 => 12,
        4 => 16,
        6 => 4,
        7 => 6,
        8 => 8,
        0x0c | 0x0d => 4,
        0x17 => 8,
        _ => return None,
    })
}

fn decode(format: u8, b: &[u8]) -> [f32; 4] {
    let mut out = [0.0; 4];
    for (i, value) in out.iter_mut().enumerate() {
        *value = match format {
            1..=4 if i < format as usize => f32::from_le_bytes([b[4 * i], b[4 * i + 1], b[4 * i + 2], b[4 * i + 3]]),
            6..=8 if i < format as usize - 4 => f16::from_le_bytes([b[2 * i], b[2 * i + 1]]).to_f32(),
            0x0c => b[i] as f32,
            0x0d => b[i] as f32 / 255.0,
            0x17 => u16::from_le_bytes([b[2 * i], b[2 * i + 1]]) as f32,
            _ => 0.0,
        };
    }
    out
}

fn smooth_normals(positions: &[[f32; 3]], indices: &[u32]) -> Vec<[f32; 3]> {
    use glam::Vec3;
    let mut sums = vec![Vec3::ZERO; positions.len()];
    for face in indices.chunks_exact(3) {
        let [a, b, c] = [0, 1, 2].map(|k| Vec3::from(positions[face[k] as usize]));
        let normal = (b - a).cross(c - a);
        face.iter().for_each(|&i| sums[i as usize] += normal);
    }
    sums.into_iter().map(|n| n.normalize_or_zero().into()).collect()
}

impl Lod {
    fn parse(raw: &[u8], at: usize) -> Result<Lod> {
        let count = bytes::u32_le(raw, at + 8)? as usize;
        let sections = bytes::u64_le(raw, at + 12)? as usize;
        Ok(Lod {
            at,
            sections: (0..count)
                .map(|i| Section::parse(raw, sections + SECTION_SIZE * i))
                .collect::<Result<_>>()?,
            index_size: if bytes::u32_le(raw, at + 84)? == INDEX_16 { 2 } else { 4 },
            index_bytes: bytes::u32_le(raw, at + 88)? as usize,
            vertex_bytes: bytes::u32_le(raw, at + 92)? as usize,
            chunk: bytes::array(raw, at + 104)?,
        })
    }

    /// The sections that draw.
    pub fn shapes(&self, store: &Store) -> Result<Vec<Shape>> {
        let data = store
            .chunk(&self.chunk)?
            .ok_or_else(|| Error::new("this level of detail is not installed"))?;
        self.shapes_in(&data)
    }

    /// The same, from a chunk already in memory.
    pub fn shapes_in(&self, data: &[u8]) -> Result<Vec<Shape>> {
        self.sections
            .iter()
            .filter(|s| !s.name.is_empty() && s.triangles > 0)
            .map(|s| s.shape(self, data))
            .collect()
    }
}

/// The bones that really move these shapes.
pub fn bones_used(shapes: &[Shape]) -> std::collections::HashSet<usize> {
    let rows = shapes.iter().flat_map(|s| s.bones.iter().zip(&s.weights));
    rows.flat_map(|(bones, weights)| bones.iter().zip(weights))
        .filter(|(_, weight)| **weight > 0.0)
        .map(|(bone, _)| *bone as usize)
        .collect()
}

impl Mesh {
    pub fn parse(raw: &[u8]) -> Result<Mesh> {
        let float = |i: usize| bytes::f32_le(raw, 4 * i);
        let mut starts = Vec::new();
        for i in 0..LOD_LIMIT {
            let at = bytes::u64_le(raw, LODS_AT + 8 * i)? as usize;
            if at != 0 {
                starts.push(at);
            }
        }
        let first = *starts.first().ok_or_else(|| Error::new("mesh has no levels of detail"))?;
        Ok(Mesh {
            name: text_at(raw, bytes::u64_le(raw, 0x58)?)?,
            skinned: bytes::u32_le(raw, first)? == SKINNED,
            low: [float(0)?, float(1)?, float(2)?],
            high: [float(4)?, float(5)?, float(6)?],
            lods: starts.iter().map(|&at| Lod::parse(raw, at)).collect::<Result<_>>()?,
        })
    }
}
