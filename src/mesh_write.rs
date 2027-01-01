//! Rebuild a mesh's levels of detail around new geometry, of any size.
use glam::Vec3;
use half::f16;

use crate::mesh::{Lod, Mesh, Section, INDEX_16, INDEX_32};
use crate::model::Model;
use crate::{Error, Result};

const WEIGHTS_PER_VERTEX: usize = 4;
/// More vertices than this need larger indices.
const INDEX_16_LIMIT: usize = 0x1_0000;
const ALIGNMENT: usize = 16;

// where a level's description keeps these
const LOD_INDEX_FORMAT: usize = 84;
const LOD_INDEX_BYTES: usize = 88;
const LOD_VERTEX_BYTES: usize = 92;
// and a section's
const SECTION_TRIANGLES: usize = 0x20;
const SECTION_FIRST_INDEX: usize = 0x24;
const SECTION_VERTEX_OFFSET: usize = 0x28;
const SECTION_VERTICES: usize = 0x2c;
const SECTION_BOUNDS: usize = 0xd0;

struct Vertex {
    position: [f32; 3],
    normal: [f32; 3],
    /// The last number is which way the texture's other axis runs.
    tangent: [f32; 4],
    uv: [f32; 2],
    bones: [u16; WEIGHTS_PER_VERTEX],
    weights: [u8; WEIGHTS_PER_VERTEX],
}

/// Changes `raw`, the mesh file, and returns the level's new chunk. `models`
/// has one entry per section; None empties a section.
pub fn rebuild(raw: &mut [u8], lod: &Lod, models: &[Option<&Model>]) -> Result<Vec<u8>> {
    if models.len() != lod.sections.len() {
        return Err(Error::new("the new geometry does not match the mesh's sections"));
    }
    let most = models.iter().flatten().map(|m| m.positions.len()).max().unwrap_or(0);
    let (format, index_size) = if most > INDEX_16_LIMIT { (INDEX_32, 4) } else { (INDEX_16, 2) };
    let (mut vertices, mut indices) = (Vec::new(), Vec::new());
    for (section, model) in lod.sections.iter().zip(models) {
        put(raw, section.at + SECTION_FIRST_INDEX, indices.len() / index_size);
        put(raw, section.at + SECTION_VERTEX_OFFSET, vertices.len());
        let (count, triangles) = match model {
            Some(model) => {
                add_vertices(section, model, &mut vertices)?;
                indices.extend(model.indices.iter().flat_map(|i| i.to_le_bytes()[..index_size].to_vec()));
                (model.positions.len(), model.indices.len() / 3)
            }
            // one triangle without an area, as a section is never empty
            None => {
                vertices.resize(vertices.len() + section.strides.iter().sum::<usize>(), 0);
                indices.resize(indices.len() + 3 * index_size, 0);
                (1, 1)
            }
        };
        put(raw, section.at + SECTION_VERTICES, count);
        put(raw, section.at + SECTION_TRIANGLES, triangles);
    }
    vertices.resize(vertices.len().next_multiple_of(ALIGNMENT), 0);
    raw[lod.at + LOD_INDEX_FORMAT..][..4].copy_from_slice(&format.to_le_bytes());
    put(raw, lod.at + LOD_INDEX_BYTES, indices.len());
    put(raw, lod.at + LOD_VERTEX_BYTES, vertices.len());
    vertices.extend(indices);
    vertices.resize(vertices.len().next_multiple_of(ALIGNMENT), 0);
    Ok(vertices)
}

/// Say how large the whole mesh is, which decides when it is drawn. For
/// meshes that do not bend.
pub fn put_bounds(raw: &mut [u8], mesh: &Mesh, low: Vec3, high: Vec3) {
    let mut write = |at: usize| {
        raw[at..at + 12].copy_from_slice(bytemuck::bytes_of(&low.to_array()));
        raw[at + 16..at + 28].copy_from_slice(bytemuck::bytes_of(&high.to_array()));
    };
    write(0);
    mesh.lods.iter().flat_map(|lod| &lod.sections).for_each(|section| write(section.at + SECTION_BOUNDS));
}

fn put(raw: &mut [u8], at: usize, value: usize) {
    raw[at..at + 4].copy_from_slice(&(value as u32).to_le_bytes());
}

/// Every stream is its own run of bytes, one after another.
fn add_vertices(section: &Section, model: &Model, out: &mut Vec<u8>) -> Result<()> {
    let rows = vertices_of(model)?;
    let first = out.len();
    let starts: Vec<usize> = section
        .strides
        .iter()
        .scan(first, |at, stride| Some(std::mem::replace(at, *at + stride * rows.len())))
        .collect();
    out.resize(first + section.strides.iter().sum::<usize>() * rows.len(), 0);
    for element in &section.elements {
        let stream = element.stream as usize;
        for (i, row) in rows.iter().enumerate() {
            let value = encode(element.usage, element.format, row)?;
            let at = starts[stream] + element.offset as usize + i * section.strides[stream];
            out[at..at + value.len()].copy_from_slice(&value);
        }
    }
    Ok(())
}

fn vertices_of(model: &Model) -> Result<Vec<Vertex>> {
    let tangents = tangents(model);
    (0..model.positions.len())
        .map(|i| {
            let mut row = model.influences[i].clone();
            row.sort_by(|a, b| b.1.total_cmp(&a.1));
            row.truncate(WEIGHTS_PER_VERTEX);
            // the game keeps the heaviest last, and unused places first
            row.reverse();
            let heaviest = row.last().ok_or_else(|| Error::new("a vertex follows no bone"))?.0;
            let total: f32 = row.iter().map(|r| r.1).sum();
            let mut out = Vertex {
                position: model.positions[i].into(),
                normal: model.normals[i].into(),
                tangent: tangents[i],
                uv: model.uvs[i].into(),
                bones: [heaviest as u16; WEIGHTS_PER_VERTEX],
                weights: [0; WEIGHTS_PER_VERTEX],
            };
            let first = WEIGHTS_PER_VERTEX - row.len();
            let mut left = 255u8;
            for (slot, (bone, weight)) in row.iter().enumerate() {
                let share = if slot + 1 == row.len() { left } else { ((weight / total * 255.0).round() as u8).min(left) };
                out.bones[first + slot] = *bone as u16;
                out.weights[first + slot] = share;
                left -= share;
            }
            Ok(out)
        })
        .collect()
}

/// The game's tangent runs against the texture's u axis.
fn tangents(model: &Model) -> Vec<[f32; 4]> {
    let mut sums = vec![(Vec3::ZERO, Vec3::ZERO); model.positions.len()];
    for face in model.indices.chunks_exact(3) {
        let [a, b, c] = [0, 1, 2].map(|k| face[k] as usize);
        let (e1, e2) = (model.positions[b] - model.positions[a], model.positions[c] - model.positions[a]);
        let (d1, d2) = (model.uvs[b] - model.uvs[a], model.uvs[c] - model.uvs[a]);
        let area = d1.perp_dot(d2);
        if area.abs() < 1e-12 {
            continue;
        }
        let (u, v) = ((e1 * d2.y - e2 * d1.y) / area, (e2 * d1.x - e1 * d2.x) / area);
        for i in [a, b, c] {
            sums[i].0 += u;
            sums[i].1 += v;
        }
    }
    let rows = model.normals.iter().zip(sums);
    rows.map(|(&n, (u, v))| {
        let flat = -(u - n * n.dot(u));
        let tangent = flat.normalize_or(n.any_orthonormal_vector());
        let side = if n.cross(tangent).dot(v) < 0.0 { -1.0 } else { 1.0 };
        [tangent.x, tangent.y, tangent.z, side]
    })
    .collect()
}

fn encode(usage: u8, format: u8, row: &Vertex) -> Result<Vec<u8>> {
    let halves = |rows: &[f32]| rows.iter().flat_map(|&v| f16::from_f32(v).to_le_bytes()).collect();
    let [x, y, z] = row.position;
    let [nx, ny, nz] = row.normal;
    let heaviest = row.bones[WEIGHTS_PER_VERTEX - 1];
    let bones = |rows: [u16; 4]| rows.iter().flat_map(|b| b.to_le_bytes()).collect();
    let floats = |rows: &[f32]| rows.iter().flat_map(|v| v.to_le_bytes()).collect();
    // what players see of themselves has finer points, and both
    // directions of the picture, which run against it
    let [tx, ty, tz, side] = row.tangent;
    let other = Vec3::from(row.normal).cross(Vec3::new(tx, ty, tz)) * -side;
    Ok(match (usage, format) {
        (0x01, 0x08) => halves(&[x, y, z, 1.0]),
        (0x01, 0x03) => floats(&[x, y, z]),
        (0x07, 0x08) => halves(&[tx, ty, tz, 1.0]),
        (0x08, 0x08) => halves(&[other.x, other.y, other.z, 1.0]),
        (0x21 | 0x22, 0x02) => floats(&row.uv),
        (0x02, 0x17) => bones(row.bones),
        (0x03, 0x17) => bones([heaviest; 4]),
        (0x04, 0x0d) => row.weights.to_vec(),
        (0x05, 0x0d) => vec![0; 4],
        (0x06, 0x08) => halves(&[nx, ny, nz, 1.0]),
        (0x09, 0x08) => halves(&row.tangent),
        (0x1e, 0x0d) => vec![0, 0, 0, 255],
        (0x21 | 0x22, 0x06) => halves(&row.uv),
        _ => return Err(Error::new(format!("cannot write vertex element {usage:#x} as {format:#x}"))),
    })
}
