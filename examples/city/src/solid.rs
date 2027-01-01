//! What stops players and bullets: triangles by surface kind, in the game's axes.
use std::collections::{BTreeMap, HashMap};

use glam::{Mat4, Quat, Vec3, Vec4Swizzles};

use crate::error::{fail, Result};
use crate::grid::{self, Cell};
use crate::source::{Resource, Solid};

/// Twice the area below which a face is collapsed, in square metres.
const COLLAPSED: f32 = 1e-6;
/// Sides of a round shape when it is made of triangles.
const SIDES: usize = 12;

/// Bytes that a face takes in the game's file, about: our writer's 71 MB for the map's 1.72 million.
pub const FACE_BYTES: usize = 41;

#[derive(Clone, Default)]
pub struct Faces(pub Vec<([Vec3; 3], u8)>);

/// A kind, its corners, and three numbers of them for each face.
pub type OfKind = (u8, Vec<[f32; 3]>, Vec<u32>);

impl Faces {
    pub fn add(&mut self, face: [Vec3; 3], kind: u8) {
        let [a, b, c] = face;
        if (b - a).cross(c - a).length() > COLLAPSED {
            self.0.push((face, kind));
        }
    }

    pub fn add_solid(&mut self, solid: &Solid) {
        for (corners, kind) in &solid.faces {
            self.add(corners.map(|c| grid::axes(solid.corners[c as usize].into())), *kind);
        }
    }

    pub fn moved(&self, turn: Quat, by: Vec3) -> Faces {
        Faces(self.0.iter().map(|(face, kind)| (face.map(|corner| turn * corner + by), *kind)).collect())
    }

    /// Cuts what stands in the world into the squares of the grid, each measured from its pivot.
    pub fn split_into(&self, cells: &mut BTreeMap<Cell, Faces>) {
        for (face, kind) in &self.0 {
            for (cell, polygon) in grid::split(face.map(grid::round)) {
                let polygon: Vec<Vec3> = polygon.iter().map(|corner| corner - cell.pivot()).collect();
                let faces = cells.entry(cell).or_default();
                (1..polygon.len() - 1).for_each(|i| faces.add([polygon[0], polygon[i], polygon[i + 1]], *kind));
            }
        }
    }

    pub fn by_kind(&self) -> Vec<OfKind> {
        let mut kinds: BTreeMap<u8, (HashMap<[u32; 3], u32>, Vec<[f32; 3]>, Vec<u32>)> = BTreeMap::new();
        for (face, kind) in &self.0 {
            let (known, corners, indices) = kinds.entry(*kind).or_default();
            for corner in face {
                let at = (corner + Vec3::ZERO).to_array();
                let number = *known.entry(at.map(f32::to_bits)).or_insert_with(|| {
                    corners.push(at);
                    corners.len() as u32 - 1
                });
                indices.push(number);
            }
        }
        kinds.into_iter().map(|(kind, (_, corners, indices))| (kind, corners, indices)).collect()
    }
}

fn word(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(data[at..at + 4].try_into().expect("four bytes"))
}

fn vector(data: &[u8], at: usize) -> Vec3 {
    Vec3::from_array(std::array::from_fn(|axis| f32::from_bits(word(data, at + 4 * axis))))
}

/// The faces of a box, a ball and a rod, around a middle, in the source's axes.
fn add_box(out: &mut Vec<[Vec3; 3]>, middle: Vec3, half: Vec3) {
    for axis in 0..3 {
        for side in [-1.0, 1.0] {
            let out_of = Vec3::from_array(std::array::from_fn(|a| if a == axis { side } else { 0.0 }));
            let along = Vec3::from_array(std::array::from_fn(|a| if a == (axis + 1) % 3 { 1.0 } else { 0.0 }));
            let other = out_of.cross(along);
            let corner = |a: f32, b: f32| middle + (out_of + along * a + other * b) * half;
            out.push([corner(-1.0, -1.0), corner(1.0, -1.0), corner(1.0, 1.0)]);
            out.push([corner(-1.0, -1.0), corner(1.0, 1.0), corner(-1.0, 1.0)]);
        }
    }
}

/// A rod along y with round ends; one without length is a ball.
fn add_rod(out: &mut Vec<[Vec3; 3]>, middle: Vec3, radius: f32, length: f32) {
    let rings = SIDES / 2;
    let point = |ring: usize, side: usize| {
        let down = std::f32::consts::PI * ring as f32 / rings as f32;
        let around = std::f32::consts::TAU * side as f32 / SIDES as f32;
        let end = if ring <= rings / 2 { 0.5 } else { -0.5 };
        middle + Vec3::new(down.sin() * around.sin(), down.cos(), down.sin() * around.cos()) * radius + Vec3::Y * (end * length)
    };
    for ring in 0..rings {
        for side in 0..SIDES {
            let (a, b, c, d) = (point(ring, side), point(ring + 1, side), point(ring + 1, side + 1), point(ring, side + 1));
            out.push([a, b, c]);
            out.push([a, c, d]);
        }
    }
}

/// The collision inside a jointed model (`.wft`), which the C readers leave out. In the source's axes until it is added.
pub fn read_jointed(file: &[u8]) -> Result<Faces> {
    const COLLISION: usize = 0xEC;
    const COMPOSITE: u8 = 12;
    const SPHERE: u8 = 0;
    const CAPSULE: u8 = 1;
    const BOX: u8 = 3;
    const MESH: u8 = 4;
    const PART_BYTES: usize = 0xE0;
    const MATRIX_BYTES: usize = 64;
    let resource = Resource::open(file)?;
    let Some(whole) = resource.root(COLLISION + 4).and_then(|root| resource.at(word(root, COLLISION), 0xA0)) else {
        return Ok(Faces::default());
    };
    if whole[4] != COMPOSITE {
        return fail("its collision is no list of parts");
    }
    let count = u16::from_le_bytes([whole[0x90], whole[0x91]]) as usize;
    let (Some(parts), Some(matrices)) = (resource.at(word(whole, 0x80), 4 * count), resource.at(word(whole, 0x84), MATRIX_BYTES * count)) else {
        return fail("the parts of its collision are not in the file");
    };
    // A box does not say its kind: it gets that of the model's first part that does.
    const UNKNOWN: u8 = u8::MAX;
    let mut faces = Faces::default();
    for number in 0..count {
        let pointer = word(parts, 4 * number);
        let Some(part) = resource.at(pointer, PART_BYTES) else { continue };
        let column = |c: usize| vector(matrices, MATRIX_BYTES * number + 16 * c);
        let matrix = Mat4::from_cols(column(0).extend(0.0), column(1).extend(0.0), column(2).extend(0.0), column(3).extend(1.0));
        let mut found: Vec<[Vec3; 3]> = Vec::new();
        let mut kinds = vec![UNKNOWN];
        match part[4] {
            BOX => add_box(&mut found, vector(part, 0xA0), vector(part, 0xD0) / 2.0),
            SPHERE => {
                add_rod(&mut found, vector(part, 0x30), vector(part, 0x80).x, 0.0);
                kinds = vec![part[0x90]];
            }
            CAPSULE => {
                add_rod(&mut found, vector(part, 0x30), vector(part, 0x80).x, vector(part, 0x90).x);
                kinds = vec![part[0xD0]];
            }
            MESH => (found, kinds) = read_mesh(&resource, part)?,
            other => return fail(format!("a part of its collision has the unknown form {other}")),
        }
        for (i, face) in found.iter().enumerate() {
            faces.add(face.map(|corner| grid::axes((matrix * corner.extend(1.0)).xyz())), kinds[i % kinds.len()]);
        }
    }
    let known = faces.0.iter().map(|(_, kind)| *kind).find(|kind| *kind != UNKNOWN).unwrap_or(0);
    faces.0.iter_mut().filter(|(_, kind)| *kind == UNKNOWN).for_each(|(_, kind)| *kind = known);
    Ok(faces)
}

/// A mesh part: its faces, and a kind for each.
fn read_mesh(resource: &Resource, part: &[u8]) -> Result<(Vec<[Vec3; 3]>, Vec<u8>)> {
    const POLYGON: usize = 32;
    const CORNER: usize = 6;
    const MOST: usize = 1 << 16;
    let (step, origin) = (vector(part, 0x90), vector(part, 0xA0));
    let (corner_count, polygon_count, kind_count) = (word(part, 0xC8) as usize, word(part, 0xCC) as usize, part[0xD8] as usize);
    if corner_count > MOST || polygon_count > MOST {
        return fail("a part of its collision is too large");
    }
    let corners = resource.at(word(part, 0xB0), CORNER * corner_count);
    let (Some(corners), Some(polygons)) = (corners, resource.at(word(part, 0x8C), POLYGON * polygon_count)) else {
        return fail("a mesh of its collision is not in the file");
    };
    let list = resource.at(word(part, 0xD0), 4 * kind_count);
    let corner = |number: usize| {
        let packed: Option<&[u8]> = corners.get(CORNER * number..CORNER * (number + 1));
        packed.map(|p| Vec3::from_array(std::array::from_fn(|a| i16::from_le_bytes([p[2 * a], p[2 * a + 1]]) as f32)) * step + origin)
    };
    let (mut faces, mut kinds) = (Vec::new(), Vec::new());
    for polygon in polygons.chunks_exact(POLYGON) {
        let numbers: [usize; 4] = std::array::from_fn(|k| u16::from_le_bytes([polygon[16 + 2 * k], polygon[17 + 2 * k]]) as usize);
        let kind = list.and_then(|l| l.get(4 * polygon[12] as usize)).copied().unwrap_or(0);
        // The fourth corner is 0 in a triangle.
        for last in 2..if numbers[3] != 0 { 4 } else { 3 } {
            let (Some(a), Some(b), Some(c)) = (corner(numbers[0]), corner(numbers[last - 1]), corner(numbers[last])) else {
                return fail("a face of its collision has no corner");
            };
            faces.push([a, b, c]);
            kinds.push(kind);
        }
    }
    Ok((faces, kinds))
}

/// The names of the source's surface kinds: the lines of `materials.dat` that start with a large letter.
pub fn kinds(text: &str) -> Vec<String> {
    let lines = text.lines().filter(|line| line.starts_with(|c: char| c.is_ascii_uppercase()));
    let mut names: Vec<String> = lines.filter_map(|line| line.split_whitespace().next()).map(str::to_string).collect();
    // A file may name a kind by any byte.
    let first = names.first().cloned().unwrap_or_default();
    names.resize(u8::MAX as usize + 1, first);
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Six times the room that closed faces which look outwards take up.
    fn room(faces: &[[Vec3; 3]]) -> f32 {
        faces.iter().map(|[a, b, c]| a.dot(b.cross(*c))).sum::<f32>() / 6.0
    }

    #[test]
    fn a_box_is_closed_and_looks_outwards() {
        let mut faces = Vec::new();
        add_box(&mut faces, Vec3::new(3.0, 4.0, 5.0), Vec3::new(1.0, 2.0, 3.0));
        assert!((room(&faces) - 48.0).abs() < 1e-3);
    }

    #[test]
    fn a_rod_is_as_long_as_its_length_and_both_ends() {
        let (radius, length) = (0.5, 2.0);
        let mut faces = Vec::new();
        add_rod(&mut faces, Vec3::ZERO, radius, length);
        let top = faces.iter().flatten().map(|p| p.y).fold(f32::MIN, f32::max);
        assert!((top - (length / 2.0 + radius)).abs() < 1e-5);
        assert!(room(&faces) > 0.0, "it looks outwards");
    }
}
