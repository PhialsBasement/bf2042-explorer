//! What is seen of a model, in the game's axes: sections of one look each, cleaned, cut and made simpler.
use std::collections::{BTreeMap, HashMap};

use glam::{Quat, Vec2, Vec3};
use meshopt::{SimplifyOptions, VertexDataAdapter};

use crate::grid::{self, Cell, Cut};
use crate::look::{Kind, Look};
use crate::source::Model;

/// Twice the area below which a face is collapsed, in square metres.
const COLLAPSED: f32 = 1e-7;
/// Texture coordinates are kept this near to 0: a 16-bit float is fine enough there.
const FOLD: f32 = 4.0;
/// Simpler levels: the part of the faces that is aimed for, and the most that the surface may move, in metres and as a part of the size.
const SIMPLER: [(f32, f32, f32); 3] = [(0.5, 0.06, 0.008), (0.2, 0.3, 0.025), (0.06, 1.2, 0.08)];
/// A level is worth having when it has at most this part of the faces of the one before.
const WORTH: f32 = 0.75;
/// Faces; a model with fewer is not made simpler.
const SIMPLE_ENOUGH: usize = 40;
/// A normal that is wrong by one unit counts as this many metres of movement.
const NORMAL_WEIGHT: f32 = 0.15;
/// Movement of a picture over the surface counts as this part of movement of the surface.
const PICTURE_WEIGHT: f32 = 0.5;
const ATTRIBUTES: usize = 5;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Corner {
    pub at: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub colour: [u8; 4],
}

impl Corner {
    /// Its bits, to find equal ones.
    fn key(&self) -> [u32; 9] {
        let mut key = [0; 9];
        let values = self.at.iter().chain(&self.normal).chain(&self.uv);
        for (to, value) in key.iter_mut().zip(values) {
            *to = (value + 0.0).to_bits();
        }
        key[8] = u32::from_le_bytes(self.colour);
        key
    }
}

impl Cut for Corner {
    fn at(&self) -> Vec3 {
        self.at.into()
    }

    fn between(&self, other: &Self, part: f32, at: Vec3) -> Self {
        let normal = Vec3::from(self.normal).lerp(other.normal.into(), part).normalize_or(self.normal.into());
        let uv = Vec2::from(self.uv).lerp(other.uv.into(), part);
        let colour = std::array::from_fn(|i| (self.colour[i] as f32 * (1.0 - part) + other.colour[i] as f32 * part).round() as u8);
        Corner { at: at.into(), normal: normal.into(), uv: uv.into(), colour }
    }
}

#[derive(Clone)]
pub struct Section {
    pub look: Look,
    pub corners: Vec<Corner>,
    pub indices: Vec<u32>,
    pub has_colours: bool,
}

#[derive(Clone, Default)]
pub struct Shape {
    pub sections: Vec<Section>,
}

/// Gathers faces, and gives equal corners one number.
struct Builder {
    section: Section,
    known: HashMap<[u32; 9], u32>,
}

fn face_normal(face: &[Corner; 3]) -> Vec3 {
    let [a, b, c] = face.map(|corner| Vec3::from(corner.at));
    (b - a).cross(c - a)
}

impl Builder {
    fn new(look: Look, has_colours: bool) -> Builder {
        Builder { section: Section { look, corners: Vec::new(), indices: Vec::new(), has_colours }, known: HashMap::new() }
    }

    fn add(&mut self, mut face: [Corner; 3]) {
        let normal = face_normal(&face);
        // Written so that a face with a broken number is left out too.
        if !(normal.length() > COLLAPSED) {
            return;
        }
        for corner in &mut face {
            if corner.normal == [0.0; 3] {
                corner.normal = normal.normalize().into();
            }
            let count = self.section.corners.len() as u32;
            let number = *self.known.entry(corner.key()).or_insert(count);
            if number == count {
                self.section.corners.push(*corner);
            }
            self.section.indices.push(number);
        }
    }
}

impl Section {
    fn faces(&self) -> impl Iterator<Item = [Corner; 3]> + '_ {
        self.indices.chunks_exact(3).map(|face| [0, 1, 2].map(|i| self.corners[face[i] as usize]))
    }

    /// Takes whole numbers off the texture coordinates, the same for faces that hang together as far as that goes.
    fn fold(&self) -> Section {
        let mut builder = Builder::new(self.look.clone(), self.has_colours);
        for mut face in self.faces() {
            let middle = face.iter().map(|c| Vec2::from(c.uv)).sum::<Vec2>() / 3.0;
            let whole = (middle / FOLD).round() * FOLD;
            for corner in &mut face {
                corner.uv = (Vec2::from(corner.uv) - whole).into();
            }
            builder.add(face);
        }
        builder.section
    }
}

impl Shape {
    /// A model of the source, with one section for each look.
    pub fn of(model: &Model, looks: &[Look]) -> Shape {
        let mut builders: Vec<Builder> = Vec::new();
        for mesh in &model.meshes {
            let look = &looks[mesh.shader];
            let index = builders.iter().position(|b| b.section.look == *look && b.section.has_colours == mesh.has_colours).unwrap_or_else(|| {
                builders.push(Builder::new(look.clone(), mesh.has_colours));
                builders.len() - 1
            });
            for face in mesh.indices.chunks_exact(3) {
                builders[index].add([0, 1, 2].map(|i| {
                    let from = &mesh.vertices[face[i] as usize];
                    let [blue, green, red, alpha] = from.colour;
                    let normal = if mesh.has_normals { grid::axes(from.normal.into()).normalize_or_zero() } else { Vec3::ZERO };
                    Corner { at: grid::axes(from.position.into()).into(), normal: normal.into(), uv: from.uv, colour: [red, green, blue, alpha] }
                }));
            }
        }
        Shape::from(builders)
    }

    fn from(builders: Vec<Builder>) -> Shape {
        Shape { sections: builders.into_iter().map(|b| b.section).filter(|s| !s.indices.is_empty()).collect() }
    }

    pub fn all_faces(&self) -> impl Iterator<Item = [Vec3; 3]> + '_ {
        self.sections.iter().flat_map(Section::faces).map(|face| face.map(|corner| Vec3::from(corner.at)))
    }

    pub fn faces(&self) -> usize {
        self.sections.iter().map(|s| s.indices.len() / 3).sum()
    }

    pub fn corners(&self) -> impl Iterator<Item = &Corner> {
        self.sections.iter().flat_map(|s| &s.corners)
    }

    /// The lowest and the highest place along each axis.
    pub fn bounds(&self) -> (Vec3, Vec3) {
        let start = (Vec3::MAX, Vec3::MIN);
        self.corners().fold(start, |(low, high), c| (low.min(c.at.into()), high.max(c.at.into())))
    }

    pub fn moved(&self, turn: Quat, by: Vec3) -> Shape {
        let mut shape = self.clone();
        for corner in shape.sections.iter_mut().flat_map(|s| &mut s.corners) {
            corner.at = (turn * Vec3::from(corner.at) + by).into();
            corner.normal = (turn * Vec3::from(corner.normal)).normalize_or_zero().into();
        }
        shape
    }

    /// Cuts a shape that stands in the world into the squares of the grid, each measured from its pivot.
    pub fn split(&self) -> BTreeMap<Cell, Shape> {
        let mut cells: BTreeMap<Cell, BTreeMap<usize, Builder>> = BTreeMap::new();
        for (number, section) in self.sections.iter().enumerate() {
            for mut face in section.faces() {
                for corner in &mut face {
                    corner.at = grid::round(corner.at.into()).into();
                }
                for (cell, mut polygon) in grid::split(face) {
                    for corner in &mut polygon {
                        corner.at = (Vec3::from(corner.at) - cell.pivot()).into();
                    }
                    let builder = cells.entry(cell).or_default().entry(number).or_insert_with(|| Builder::new(section.look.clone(), section.has_colours));
                    (1..polygon.len() - 1).for_each(|i| builder.add([polygon[0], polygon[i], polygon[i + 1]]));
                }
            }
        }
        let shapes = cells.into_iter().map(|(cell, sections)| (cell, Shape::from(sections.into_values().collect())));
        shapes.filter(|(_, shape)| !shape.sections.is_empty()).collect()
    }

    /// Texture coordinates near 0, as they are written.
    pub fn folded(&self) -> Shape {
        let sections = self.sections.iter().map(Section::fold);
        Shape { sections: sections.filter(|s| !s.indices.is_empty()).collect() }
    }

    /// This shape and simpler ones, the nearest first. `far` is the source's own form for afar, which then is the last.
    pub fn levels(self, far: Option<Shape>, is_cut: bool) -> Vec<Shape> {
        let mut levels = vec![self];
        let wanted = if far.is_some() { &SIMPLER[..2] } else { &SIMPLER[..] };
        for &(part, metres, size_part) in wanted {
            let last = levels.last().expect("there is a first").faces();
            if last < SIMPLE_ENOUGH {
                break;
            }
            let simpler = levels[0].simpler(part, metres, size_part, is_cut);
            if simpler.faces() > 0 && simpler.faces() as f32 <= WORTH * last as f32 {
                levels.push(simpler);
            }
        }
        if let Some(far) = far {
            if levels.len() > 1 && levels[levels.len() - 1].faces() <= far.faces() {
                levels.pop();
            }
            if far.faces() > 0 && far.faces() < levels[0].faces() {
                levels.push(far);
            }
        }
        levels.iter().map(Shape::folded).collect()
    }

    fn simpler(&self, part: f32, metres: f32, size_part: f32, is_cut: bool) -> Shape {
        let (leaves, rest): (Vec<Section>, Vec<Section>) = self.sections.iter().cloned().partition(is_loose_cards);
        let rest = Shape { sections: rest };
        let mut simple = simplify(&rest, part, metres, size_part, is_cut, SimplifyOptions::Prune);
        // Models of many loose faces can only be made simpler when points may join across the edges of pictures.
        if simple.faces() as f32 > WORTH * part.sqrt() * rest.faces() as f32 {
            simple = simplify(&rest, part, metres, size_part, is_cut, SimplifyOptions::Prune | SimplifyOptions::Permissive);
        }
        let mut sections = simple.sections;
        sections.extend(leaves.iter().map(|s| thin(s, part)).filter(|s| !s.indices.is_empty()));
        Shape { sections }
    }
}

/// How many metres of the surface one unit of the texture coordinates spans, on average.
fn metres_per_picture(shape: &Shape) -> f32 {
    let (mut surface, mut picture) = (0.0f64, 0.0f64);
    for face in shape.sections.iter().flat_map(Section::faces) {
        let [a, b, c] = face.map(|corner| Vec2::from(corner.uv));
        surface += face_normal(&face).length() as f64;
        picture += (b - a).perp_dot(c - a).abs() as f64;
    }
    const LONGEST: f64 = 64.0;
    (surface / picture.max(f64::EPSILON)).sqrt().min(LONGEST) as f32
}

/// All sections are made simpler together, so that no gap opens where two looks meet.
fn simplify(shape: &Shape, part: f32, metres: f32, size_part: f32, is_cut: bool, options: SimplifyOptions) -> Shape {
    if shape.sections.is_empty() {
        return Shape::default();
    }
    let corners: Vec<Corner> = shape.corners().copied().collect();
    let mut indices = Vec::new();
    let mut starts = vec![0u32];
    for section in &shape.sections {
        let start = starts[starts.len() - 1];
        indices.extend(section.indices.iter().map(|i| i + start));
        starts.push(start + section.corners.len() as u32);
    }
    let (low, high) = shape.bounds();
    let extent = (high - low).max_element();
    let positions: Vec<u8> = corners.iter().flat_map(|c| c.at).flat_map(f32::to_le_bytes).collect();
    let attributes: Vec<f32> = corners.iter().flat_map(|c| c.normal.into_iter().chain(c.uv)).collect();
    let normal_weight = NORMAL_WEIGHT.min(extent / 8.0) / extent;
    let picture_weight = PICTURE_WEIGHT * metres_per_picture(shape) / extent;
    let weights = [normal_weight, normal_weight, normal_weight, picture_weight, picture_weight];
    let locks: Vec<bool> = corners.iter().map(|c| is_cut && Cell::is_on_wall(c.at)).collect();
    let Ok(vertices) = VertexDataAdapter::new(&positions, 12, 0) else { return shape.clone() };
    let target = (indices.len() as f32 * part) as usize / 3 * 3;
    let error = metres.min(size_part * extent);
    let row = ATTRIBUTES * std::mem::size_of::<f32>();
    let kept = meshopt::simplify_with_attributes_and_locks(&indices, &vertices, &attributes, &weights, row, &locks, target, error, SimplifyOptions::ErrorAbsolute | options, None);
    let mut builders: Vec<Builder> = shape.sections.iter().map(|s| Builder::new(s.look.clone(), s.has_colours)).collect();
    for face in kept.chunks_exact(3) {
        let section = starts.partition_point(|start| *start <= face[0]) - 1;
        builders[section].add([0, 1, 2].map(|i| corners[face[i] as usize]));
    }
    Shape::from(builders)
}

/// A number for each corner that is the same for all that hang together.
fn pieces(section: &Section) -> Vec<u32> {
    let mut parents: Vec<u32> = (0..section.corners.len() as u32).collect();
    fn find(parents: &mut [u32], mut of: u32) -> u32 {
        while parents[of as usize] != of {
            parents[of as usize] = parents[parents[of as usize] as usize];
            of = parents[of as usize];
        }
        of
    }
    let mut by_place: HashMap<[u32; 3], u32> = HashMap::new();
    for (number, corner) in section.corners.iter().enumerate() {
        let first = *by_place.entry(corner.at.map(f32::to_bits)).or_insert(number as u32);
        let (a, b) = (find(&mut parents, number as u32), find(&mut parents, first));
        parents[a as usize] = b;
    }
    for face in section.indices.chunks_exact(3) {
        for other in &face[1..] {
            let (a, b) = (find(&mut parents, face[0]), find(&mut parents, *other));
            parents[a as usize] = b;
        }
    }
    (0..parents.len() as u32).map(|corner| find(&mut parents, corner)).collect()
}

/// Whether it is many flat cards, such as leaves and grass. Joining the points of those only loses them. Rows of posts have
/// holes in their picture too, but each post is a body.
fn is_loose_cards(section: &Section) -> bool {
    const MANY: usize = 16;
    const FLATTEST_BODY: f32 = 0.005;
    if section.look.kind != Kind::Cutout {
        return section.look.kind == Kind::Leaves;
    }
    // six times what each piece holds, and its surface
    let mut sizes: HashMap<u32, (Vec3, f32, f32)> = HashMap::new();
    let piece = pieces(section);
    for face in section.indices.chunks_exact(3) {
        let first = Vec3::from(section.corners[face[0] as usize].at);
        let (start, volume, surface) = sizes.entry(piece[face[0] as usize]).or_insert((first, 0.0, 0.0));
        let [a, b, c] = [0, 1, 2].map(|i| Vec3::from(section.corners[face[i] as usize].at) - *start);
        *volume += a.dot(b.cross(c));
        *surface += (b - a).cross(c - a).length() / 2.0;
    }
    let volume: f32 = sizes.values().map(|size| size.1.abs() / 6.0).sum();
    let as_dice: f32 = sizes.values().map(|size| size.2.powf(1.5)).sum();
    sizes.len() >= MANY && volume < FLATTEST_BODY * as_dice
}

/// Loose cards cannot be joined: some are taken out, and the others grow so that the crown stays as dense.
fn thin(section: &Section, part: f32) -> Section {
    const MOST_GROWTH: f32 = 1.8;
    let piece = pieces(section);
    let mut middles: BTreeMap<u32, (Vec3, f32)> = BTreeMap::new();
    for (corner, piece) in section.corners.iter().zip(&piece) {
        let middle = middles.entry(*piece).or_insert((Vec3::ZERO, 0.0));
        middle.0 += Vec3::from(corner.at);
        middle.1 += 1.0;
    }
    // Every n-th piece stays, and the pieces are in the model's own order, in which neighbours follow each other.
    let (mut due, mut kept) = (0.5, HashMap::new());
    for (piece, (sum, count)) in middles {
        due += part;
        if due >= 1.0 {
            due -= 1.0;
            kept.insert(piece, sum / count);
        }
    }
    let growth = (1.0 / part).sqrt().min(MOST_GROWTH);
    let mut builder = Builder::new(section.look.clone(), section.has_colours);
    for face in section.indices.chunks_exact(3) {
        let Some(middle) = kept.get(&piece[face[0] as usize]) else { continue };
        builder.add([0, 1, 2].map(|i| {
            let mut corner = section.corners[face[i] as usize];
            let grown = *middle + (Vec3::from(corner.at) - *middle) * growth;
            corner.at = grown.clamp(Vec3::splat(-grid::REACH), Vec3::splat(grid::REACH)).into();
            corner
        }));
    }
    builder.section
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(kind: Kind) -> Look {
        Look { kind, colour: None, normal: None, shine: None, glow: None }
    }

    /// A flat square of 2 * cells * cells faces, `metres` wide, with one picture for each metre.
    fn floor(cells: usize, metres: f32) -> Shape {
        let mut builder = Builder::new(look(Kind::Solid), false);
        let corner = |x: usize, z: usize| {
            let at = [x as f32 * metres / cells as f32, 0.0, z as f32 * metres / cells as f32];
            Corner { at, normal: [0.0, 1.0, 0.0], uv: [at[0], at[2]], colour: [255; 4] }
        };
        for (x, z) in (0..cells * cells).map(|i| (i % cells, i / cells)) {
            builder.add([corner(x, z), corner(x, z + 1), corner(x + 1, z + 1)]);
            builder.add([corner(x, z), corner(x + 1, z + 1), corner(x + 1, z)]);
        }
        Shape::from(vec![builder])
    }

    #[test]
    fn a_collapsed_face_is_left_out() {
        let mut builder = Builder::new(look(Kind::Solid), false);
        let corner = |x: f32| Corner { at: [x, 0.0, 0.0], normal: [0.0, 1.0, 0.0], uv: [0.0; 2], colour: [0; 4] };
        builder.add([corner(0.0), corner(1.0), corner(2.0)]);
        assert!(builder.section.indices.is_empty());
    }

    #[test]
    fn large_texture_coordinates_lose_whole_numbers_only() {
        let far_off = 1000.0;
        let mut shape = floor(1, 1.0);
        shape.sections[0].corners.iter_mut().for_each(|c| c.uv[0] += far_off);
        let folded = shape.folded();
        for (before, after) in shape.corners().zip(folded.corners()) {
            let taken = before.uv[0] - after.uv[0];
            assert_eq!(taken.fract(), 0.0);
            assert!(after.uv[0].abs() <= FOLD);
        }
    }

    /// Grass lost most of its cards a few metres away.
    #[test]
    fn a_simpler_level_of_grass_covers_as_much() {
        let (cards, half) = (64, 0.5);
        let mut builder = Builder::new(look(Kind::Cutout), false);
        for x in (0..cards).map(|number| number as f32) {
            let corner = |z: f32, y: f32| Corner { at: [x, y, z], normal: [1.0, 0.0, 0.0], uv: [z, y], colour: [255; 4] };
            builder.add([corner(-half, 0.0), corner(half, 0.0), corner(half, 1.0)]);
            builder.add([corner(-half, 0.0), corner(half, 1.0), corner(-half, 1.0)]);
        }
        let surface = |shape: &Shape| shape.sections.iter().flat_map(Section::faces).map(|face| face_normal(&face).length()).sum::<f32>();
        let levels = Shape::from(vec![builder]).levels(None, false);
        let kept = surface(&levels[1]) / surface(&levels[0]);
        assert!((0.9..1.1).contains(&kept), "the second level covers {kept} of the first");
    }

    #[test]
    fn simpler_levels_keep_the_points_on_the_walls_between_squares() {
        let wide = floor(64, 64.0).moved(Quat::IDENTITY, Vec3::ZERO);
        let square = wide.split().into_values().next().expect("one square");
        let on_wall = |shape: &Shape| {
            let mut points: Vec<[i32; 3]> = shape.corners().filter(|c| Cell::is_on_wall(c.at)).map(|c| c.at.map(|v| (v / grid::STEP) as i32)).collect();
            points.sort_unstable();
            points.dedup();
            points
        };
        let levels = square.levels(None, true);
        assert!(levels.len() > 1);
        assert_eq!(on_wall(&levels[0]), on_wall(&levels[1]));
    }
}
