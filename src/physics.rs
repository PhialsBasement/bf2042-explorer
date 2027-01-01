//! Collision: read the game's physics files, add solid meshes, write them.
//!
//! A file is a header, then bodies, meshes and shapes in rows of one size,
//! then the meshes' data. A shape places a mesh, or is a ball or capsule by
//! itself. A level's file also has a tree over all of its shapes, and there
//! many shapes can place the same mesh, each turned its own way.
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;

use glam::{Mat3, Quat, Vec3};
use parry3d::math::Point;
use parry3d::transformation::try_convex_hull;
use parry3d::transformation::vhacd::{VHACDParameters, VHACD};

use crate::boxes::{self, Bounds, NODE_SIZE};
use crate::solid_faces::{edges, Faces};
use crate::{bytes, Error, Result};

/// What nearly all of the game's levels have in their last count.
const LEVEL_EXTRA: u32 = 4;
const MAGIC: u32 = 0x7c7a_2e4a;
const HEADER_SIZE: usize = 0x38;
const COUNTS_AT: usize = 8;
/// Offsets here and below count from where they are written.
const SECTIONS_AT: usize = 0x24;
const BODY_SIZE: usize = 72;
const MESH_SIZE: usize = 64;
const SHAPE_SIZE: usize = 72;
const SHAPES_ALIGNMENT: usize = 16;
/// The tree's box, its node count, where the nodes are, and a zero.
const TREE_HEADER: usize = 36;
const TREE_NODES_AT: usize = 28;
const TREE_TAIL: usize = 8;

// where a mesh's row keeps these
const MESH_COUNTS: usize = 0x18;
const MESH_PARTS: usize = 0x20;
const PART_COUNT: usize = 8;
const PART_POINTS: usize = 0;
/// Only meshes that stop soldiers have this. They slide through one without.
const PART_EDGES: usize = 4;
/// The plane of each face, which only convex pieces have.
const PART_PLANES: usize = 6;
const PART_NODES: usize = 7;
/// Corners are numbered in 16 bits.
const CORNER_LIMIT: usize = 0xffff;
const ALIGNMENT: usize = 8;

// where a shape's row keeps these
const SHAPE_PLACE: usize = 0x10;
const SHAPE_SCALE: usize = 0x1c;
const SHAPE_RADIUS: usize = 0x20;
const SHAPE_KIND: usize = 0x24;
const SHAPE_SURFACE: usize = 0x28;
const SHAPE_PART: usize = 0x34;
const SHAPE_MESH: usize = 0x38;
const SHAPE_GROUP: usize = 0x3c;
const SHAPE_FLAGS: usize = 0x40;

const BALL: u32 = 0;
const CAPSULE: u32 = 1;
const CONVEX: u32 = 3;
const TRIANGLES: u32 = 6;
/// The game's largest convex piece that stops soldiers has 798 faces, but
/// nearly all have fewer than 100.
const CONVEX_FACE_LIMIT: usize = 250;
/// How close points may be when a hull is built, in metres.
const HULL_GRIDS: [f32; 5] = [0.02, 0.05, 0.1, 0.15, 0.2];
/// No solid piece is thinner than this, in metres.
const THINNEST: f32 = 0.02;
const NO_MESH: u32 = u32::MAX;
/// Every shape of a level has these.
const LEVEL_GROUP: u32 = 0x7fff_ffff;
/// And every shape of an object that never moves has this.
const OBJECT_GROUP: u32 = 0;

/// What a shape stops. The game often has a simple shape for soldiers, with
/// the first two codes, and a detailed one for bullets, with the last.
pub type Surface = [u32; 3];
pub const STOPS_NOTHING: u32 = 0x2af2_4804;
/// Stops soldiers, vehicles and bullets alike.
pub const STOPS_ALL: Surface = [0x859f_4b83, 0xe668_6c9c, 0xbd95_7d4a];
pub const STOPS_SOLDIERS: Surface = [0x859f_4b83, 0xe668_6c9c, STOPS_NOTHING];
pub const STOPS_BULLETS: Surface = [STOPS_NOTHING, STOPS_NOTHING, 0xbd95_7d4a];
/// The largest mesh in the game that stops soldiers has 7735 faces.
const SOLDIER_FACE_LIMIT: usize = 7000;
/// The server makes room for this many shapes and meshes when it starts, and
/// writes past the end when a level has more.
const SHAPE_LIMIT: usize = 300_000;
const MESH_LIMIT: usize = 250_000;
/// How far a turn may be from a true one, for values that were rounded.
const TURN_SLACK: f32 = 0.001;

#[derive(Clone, Copy, PartialEq, Debug)]
struct Counts {
    version: u32,
    bodies: u32,
    shapes: u32,
    /// The same number again, but only in a level's file.
    tree_shapes: u32,
    trees: u32,
    meshes: u32,
    compounds: u32,
    extra: u32,
}

impl Counts {
    const NONE: Counts = Counts { version: 2, bodies: 0, shapes: 0, tree_shapes: 0, trees: 0, meshes: 0, compounds: 0, extra: 0 };
}

#[derive(Clone)]
struct Mesh {
    row: [u8; MESH_SIZE],
    /// Where each of its parts starts in the data that all meshes share.
    starts: [Option<usize>; PART_COUNT],
}

#[derive(Clone)]
pub struct Physics {
    counts: Counts,
    bodies: Vec<u8>,
    meshes: Vec<Mesh>,
    shapes: Vec<[u8; SHAPE_SIZE]>,
    tree: Option<Tree>,
    data: Vec<u8>,
    /// How many parts of the level the shapes belong to.
    parts: u32,
    /// Whether the tree knows all shapes.
    is_planted: bool,
}

#[derive(Clone)]
struct Tree {
    bounds: Bounds,
    nodes: Vec<u8>,
    tail: Vec<u8>,
}

/// A filled shape without hollows. Its faces point outward.
#[derive(Clone, Debug)]
pub struct Hull {
    pub points: Vec<Vec3>,
    pub faces: Vec<[u16; 3]>,
}

/// A shape around a middle point: a surface, or a filled convex piece.
pub struct Solid {
    kind: u32,
    mesh: Mesh,
    data: Vec<u8>,
    middle: Vec3,
    surface: Surface,
    material: u32,
}

/// Where a shape goes. A scale below 0 mirrors it, as the game does too.
struct Turned {
    turn: Quat,
    scale: f32,
    at: Vec3,
}

impl Turned {
    const HERE: Turned = Turned { turn: Quat::IDENTITY, scale: 1.0, at: Vec3::ZERO };

    fn new(turn: Mat3, at: Vec3) -> Result<Turned> {
        let scale = turn.x_axis.length() * turn.determinant().signum();
        let true_turn = turn * scale.recip();
        let is_true = (true_turn * true_turn.transpose()).abs_diff_eq(Mat3::IDENTITY, TURN_SLACK);
        if !is_true || !at.is_finite() {
            return Err(Error::new("a solid can only be moved, turned, and scaled alike on all sides"));
        }
        Ok(Turned { turn: Quat::from_mat3(&true_turn).normalize(), scale, at })
    }
}

fn vec3(data: &[u8], at: usize) -> Result<Vec3> {
    Ok(Vec3::new(bytes::f32_le(data, at)?, bytes::f32_le(data, at + 4)?, bytes::f32_le(data, at + 8)?))
}

fn put(data: &mut [u8], at: usize, value: &[u8]) {
    data[at..at + value.len()].copy_from_slice(value);
}

/// Where a self-relative offset leads. The game reads it with a sign.
fn follow(data: &[u8], at: usize) -> Result<usize> {
    let step = usize::try_from(bytes::i32_le(data, at)?).map_err(|_| Error::new("an offset in a physics file leads back"))?;
    Ok(at + step)
}

/// The offset written at `from` that leads to `to`.
fn step(from: usize, to: usize) -> Result<[u8; 4]> {
    let step = to.checked_sub(from).and_then(|step| i32::try_from(step).ok());
    Ok(step.ok_or_else(|| Error::new("the collision is too large for one file"))?.to_le_bytes())
}

fn count_of(value: usize) -> Result<u32> {
    u32::try_from(value).map_err(|_| Error::new("the collision has too many parts"))
}

impl Physics {
    pub fn parse(raw: &[u8]) -> Result<Physics> {
        let count = |i: usize| bytes::u32_le(raw, COUNTS_AT + 4 * i);
        if bytes::u32_le(raw, 4)? != MAGIC {
            return Err(Error::new("not a physics file"));
        }
        let counts = Counts {
            version: bytes::u32_le(raw, 0)?,
            bodies: count(0)?,
            shapes: count(1)?,
            tree_shapes: count(2)?,
            trees: count(3)?,
            meshes: count(4)?,
            compounds: count(5)?,
            extra: count(6)?,
        };
        if counts.trees > 1 {
            return Err(Error::new("a physics file with several trees is not supported"));
        }
        let mut sections = [0; 5];
        for (i, section) in sections.iter_mut().enumerate() {
            *section = follow(raw, SECTIONS_AT + 4 * i)?;
        }
        let [bodies, meshes, _compounds, shapes, data] = sections;
        let rows = |from: usize, count: u32, size: usize| bytes::slice(raw, from, count as usize * size);
        let mut tree = None;
        let mut start = data;
        let mut end = raw.len();
        if counts.trees == 1 {
            let nodes_size = bytes::u32_le(raw, data + 24)? as usize * NODE_SIZE;
            let nodes_at = match bytes::u32_le(raw, data + TREE_NODES_AT)? {
                0 => raw.len().checked_sub(TREE_TAIL).ok_or_else(|| Error::new("physics file is too short"))?,
                _ => follow(raw, data + TREE_NODES_AT)?,
            };
            let has_nodes = nodes_size > 0;
            tree = Some(Tree {
                bounds: Bounds { low: vec3(raw, data)?, high: vec3(raw, data + 12)? },
                nodes: bytes::slice(raw, nodes_at, nodes_size)?.to_vec(),
                tail: if has_nodes { raw.get(nodes_at + nodes_size..).unwrap_or_default().to_vec() } else { Vec::new() },
            });
            start = data + TREE_HEADER;
            end = if has_nodes { nodes_at } else { raw.len() };
        }
        let data = bytes::slice(raw, start, end.saturating_sub(start))?.to_vec();
        let meshes = (0..counts.meshes as usize)
            .map(|i| Mesh::parse(raw, meshes + i * MESH_SIZE, start..end))
            .collect::<Result<_>>()?;
        let mut out = Physics {
            counts,
            bodies: rows(bodies, counts.bodies, BODY_SIZE)?.to_vec(),
            meshes,
            shapes: rows(shapes, counts.shapes, SHAPE_SIZE)?.as_chunks().0.to_vec(),
            tree,
            data,
            parts: 0,
            is_planted: true,
        };
        for shape in 0..out.shapes.len() {
            out.parts = out.parts.max(out.part(shape)?.saturating_add(1));
        }
        Ok(out)
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        if self.counts.compounds > 0 {
            return Err(Error::new("compound shapes cannot be written yet"));
        }
        if !self.is_planted {
            return Err(Error::new("the tree has to be planted before the collision is written"));
        }
        let c = &self.counts;
        let mut out = Vec::new();
        for word in [c.version, MAGIC, c.bodies, c.shapes, c.tree_shapes, c.trees, c.meshes, c.compounds, c.extra] {
            out.extend(word.to_le_bytes());
        }
        let meshes_at = HEADER_SIZE + self.bodies.len();
        let shapes_at = (meshes_at + self.meshes.len() * MESH_SIZE).next_multiple_of(SHAPES_ALIGNMENT);
        let data_at = shapes_at + self.shapes.len() * SHAPE_SIZE;
        for (i, section) in [HEADER_SIZE, meshes_at, shapes_at, shapes_at, data_at].into_iter().enumerate() {
            out.extend(step(SECTIONS_AT + 4 * i, section)?);
        }
        out.extend(&self.bodies);
        let place = data_at + if self.tree.is_some() { TREE_HEADER } else { 0 };
        for mesh in &self.meshes {
            out.extend(mesh.row_at(out.len(), place)?);
        }
        out.resize(shapes_at, 0);
        out.extend(self.shapes.as_flattened());
        if let Some(tree) = &self.tree {
            let nodes_at = data_at + TREE_NODES_AT;
            out.extend(tree.bounds.low.to_array().into_iter().chain(tree.bounds.high.to_array()).flat_map(f32::to_le_bytes));
            out.extend(count_of(tree.nodes.len() / NODE_SIZE)?.to_le_bytes());
            out.extend(if tree.nodes.is_empty() { [0; 4] } else { step(nodes_at, place + self.data.len())? });
            out.extend([0; 4]);
        }
        out.extend(&self.data);
        if let Some(tree) = &self.tree {
            out.extend(&tree.nodes);
            out.extend(&tree.tail);
        }
        Ok(out)
    }

    pub fn shape_count(&self) -> usize {
        self.shapes.len()
    }

    pub fn mesh_count(&self) -> usize {
        self.meshes.len()
    }

    /// The surfaces in use, which new shapes can be given too.
    pub fn surface(&self, shape: usize) -> Result<Surface> {
        let row = self.shapes.get(shape).ok_or_else(|| Error::new("no such shape"))?;
        Ok(std::array::from_fn(|i| u32::from_le_bytes(std::array::from_fn(|k| row[SHAPE_SURFACE + 4 * i + k]))))
    }

    /// A level's collision with nothing in it.
    pub fn level() -> Physics {
        let tree = Tree { bounds: Bounds { low: Vec3::ZERO, high: Vec3::ZERO }, nodes: Vec::new(), tail: Vec::new() };
        Physics::empty(Counts { trees: 1, extra: LEVEL_EXTRA, ..Counts::NONE }, Some(tree))
    }

    fn empty(counts: Counts, tree: Option<Tree>) -> Physics {
        Physics { counts, bodies: Vec::new(), meshes: Vec::new(), shapes: Vec::new(), tree, data: Vec::new(), parts: 0, is_planted: true }
    }

    /// The collision of one object that never moves, by itself.
    pub fn object(solids: &[Solid]) -> Result<Physics> {
        let mut out = Physics::empty(Counts { bodies: 1, ..Counts::NONE }, None);
        let first_mesh = out.keep_meshes(solids)?;
        for (mesh, solid) in (first_mesh..).zip(solids) {
            out.place(solid, mesh, &Turned::HERE, 0, OBJECT_GROUP);
        }
        // turned no way, no weight to turn, its middle, its mass
        out.bodies.extend([0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0].iter().flat_map(|v| v.to_le_bytes()));
        out.bodies.extend(1u32.to_le_bytes());
        out.bodies.extend([-1.0f32; 3].iter().flat_map(|v| v.to_le_bytes()));
        out.bodies.resize(BODY_SIZE, 0);
        Ok(out)
    }

    /// Store the solids' data once. Returns the first new mesh's number.
    fn keep_meshes(&mut self, solids: &[Solid]) -> Result<u32> {
        if self.meshes.len() + solids.len() > MESH_LIMIT {
            return Err(Error::new(format!("a level has room for {MESH_LIMIT} solids")));
        }
        let first = self.counts.meshes;
        for solid in solids {
            self.align_data();
            self.meshes.push(solid.mesh.moved(self.data.len()));
            self.data.extend(&solid.data);
        }
        self.counts.meshes = count_of(self.meshes.len())?;
        Ok(first)
    }

    /// Trees have to be aligned in the file, where a level's data follows a
    /// header that is not.
    fn align_data(&mut self) {
        let before = if self.tree.is_some() { TREE_HEADER } else { 0 };
        self.data.resize((before + self.data.len()).next_multiple_of(ALIGNMENT) - before, 0);
    }

    /// Put a mesh somewhere, as one shape.
    fn place(&mut self, solid: &Solid, mesh: u32, place: &Turned, part: u32, group: u32) {
        let at = place.turn * (solid.middle * place.scale) + place.at;
        let [soldiers, vehicles, bullets] = solid.surface;
        let words = [solid.kind, soldiers, vehicles, bullets, part, mesh, group, solid.material];
        let mut row = [0; SHAPE_SIZE];
        put(&mut row, 0, bytemuck::bytes_of(&place.turn.to_array()));
        put(&mut row, SHAPE_PLACE, bytemuck::bytes_of(&at.to_array()));
        put(&mut row, SHAPE_SCALE, &place.scale.to_le_bytes());
        put(&mut row, SHAPE_KIND, bytemuck::bytes_of(&words));
        self.shapes.push(row);
        self.counts.shapes += 1;
    }

    /// Put an object made of these solids in every place, as one part of the
    /// level each. The solids are stored once. Returns the first new part's
    /// number. `plant` has to follow, once, after the last object.
    pub fn add_copies(&mut self, solids: &[Solid], places: &[(Mat3, Vec3)]) -> Result<u32> {
        if self.tree.is_none() {
            return Err(Error::new("this file is not a level's"));
        }
        if solids.is_empty() || places.is_empty() {
            return Err(Error::new("there is no solid or no place to add"));
        }
        let shapes = solids.len().saturating_mul(places.len()).saturating_add(self.shapes.len());
        if shapes > SHAPE_LIMIT {
            return Err(Error::new(format!("{shapes} solid shapes are too many: a level has room for {SHAPE_LIMIT}")));
        }
        let places = places.iter().map(|&(turn, at)| Turned::new(turn, at)).collect::<Result<Vec<_>>>()?;
        let first_mesh = self.keep_meshes(solids)?;
        let first_part = self.parts;
        for (part, place) in (first_part..).zip(&places) {
            for (mesh, solid) in (first_mesh..).zip(solids) {
                self.place(solid, mesh, place, part, LEVEL_GROUP);
            }
        }
        self.parts += count_of(places.len())?;
        self.counts.tree_shapes = self.counts.shapes;
        self.is_planted = false;
        Ok(first_part)
    }

    /// Build the tree over all shapes. It goes by the order of the shapes, so
    /// that changes too; their parts keep saying which is which.
    pub fn plant(&mut self) -> Result<()> {
        let all = (0..self.shapes.len()).map(|i| self.shape_bounds(i)).collect::<Result<Vec<_>>>()?;
        let order = boxes::order(&all);
        self.shapes = order.iter().map(|&i| self.shapes[i]).collect();
        let sorted: Vec<Bounds> = order.iter().map(|&i| all[i]).collect();
        let (bounds, nodes) = boxes::build(&sorted);
        self.align_data();
        // the game's files end at once where there are no nodes
        let tail = if nodes.is_empty() { Vec::new() } else { vec![0; TREE_TAIL] };
        self.tree = Some(Tree { bounds, nodes, tail });
        self.is_planted = true;
        Ok(())
    }

    /// The box around a shape, in the level.
    pub fn shape_bounds(&self, shape: usize) -> Result<Bounds> {
        let row = self.shapes.get(shape).ok_or_else(|| Error::new("no such shape"))?;
        let turn = Quat::from_array(std::array::from_fn(|i| bytes::f32_le(row, 4 * i).unwrap_or(0.0)));
        let place = vec3(row, SHAPE_PLACE)?;
        let (scale, radius) = (bytes::f32_le(row, SHAPE_SCALE)?, bytes::f32_le(row, SHAPE_RADIUS)?);
        let around = |reach: Vec3| Bounds { low: place - reach, high: place + reach };
        match bytes::u32_le(row, SHAPE_KIND)? {
            BALL => return Ok(around(Vec3::splat(radius))),
            // a capsule lies along its x axis, `scale` to either side
            CAPSULE => return Ok(around((turn * Vec3::X * scale).abs() + radius)),
            _ => {}
        }
        let number = bytes::u32_le(row, SHAPE_MESH)?;
        let mesh = (number != NO_MESH).then(|| self.meshes.get(number as usize)).flatten();
        let points = mesh.ok_or_else(|| Error::new("a shape has no mesh"))?.points(&self.data)?;
        Ok(Bounds::around(points.into_iter().map(|p| turn * (p * scale) + place)))
    }

    /// The level's tree, checked against the shapes: how many of them stick
    /// out of the box their place in the tree gives them, by `slack` metres.
    pub fn misplaced(&self, slack: f32) -> Result<usize> {
        let Some(tree) = &self.tree else { return Ok(0) };
        let leaves = boxes::leaves(tree.bounds, &tree.nodes)?;
        let mut count = 0;
        for (i, leaf) in leaves.iter().enumerate() {
            count += usize::from(!leaf.holds(&self.shape_bounds(i)?, slack));
        }
        Ok(count)
    }

    /// The triangles of a shape that has them and stops soldiers, and how
    /// sharp the game says their edges are.
    pub fn edges_of(&self, shape: usize) -> Result<Option<(Vec<Vec3>, Vec<[u16; 3]>, Vec<f32>)>> {
        let row = self.shapes.get(shape).ok_or_else(|| Error::new("no such shape"))?;
        let mesh = self.meshes.get(bytes::u32_le(row, SHAPE_MESH)? as usize);
        let Some((mesh, start)) = mesh.and_then(|m| Some((m, m.starts[PART_EDGES]?))) else { return Ok(None) };
        let corners = bytes::u16_le(&mesh.row, MESH_COUNTS + 2)? as usize;
        if corners != 3 * bytes::u16_le(&mesh.row, MESH_COUNTS + 4)? as usize {
            return Ok(None); // it has faces with more than three sides
        }
        let indices = mesh.starts[3].ok_or_else(|| Error::new("a physics mesh has no corners"))?;
        let faces: Vec<u16> = (0..corners).map(|i| bytes::u16_le(&self.data, indices + 2 * i)).collect::<Result<_>>()?;
        let sharp = (0..corners).map(|i| bytes::f32_le(&self.data, start + 4 * i)).collect::<Result<_>>()?;
        Ok(Some((mesh.points(&self.data)?, faces.as_chunks().0.to_vec(), sharp)))
    }

    /// Which part of the level a shape belongs to.
    pub fn part(&self, shape: usize) -> Result<u32> {
        bytes::u32_le(self.shapes.get(shape).ok_or_else(|| Error::new("no such shape"))?, SHAPE_PART)
    }

    pub fn group_and_flags(&self, shape: usize) -> Result<(u32, u32)> {
        let row = self.shapes.get(shape).ok_or_else(|| Error::new("no such shape"))?;
        Ok((bytes::u32_le(row, SHAPE_GROUP)?, bytes::u32_le(row, SHAPE_FLAGS)?))
    }
}

impl Mesh {
    /// The row at `at`, whose parts have to be `within` the shared data.
    fn parse(raw: &[u8], at: usize, within: Range<usize>) -> Result<Mesh> {
        let mut starts = [None; PART_COUNT];
        for (i, start) in starts.iter_mut().enumerate() {
            let place = at + MESH_PARTS + 4 * i;
            if bytes::u32_le(raw, place)? == 0 {
                continue;
            }
            let part = follow(raw, place)?;
            if part < within.start || part > within.end {
                return Err(Error::new("a physics mesh's data is out of place"));
            }
            *start = Some(part - within.start);
        }
        Ok(Mesh { row: bytes::array(raw, at)?, starts })
    }

    /// The same mesh, once its data starts at `by` in the shared data.
    fn moved(&self, by: usize) -> Mesh {
        Mesh { row: self.row, starts: self.starts.map(|start| start.map(|s| s + by)) }
    }

    /// Its row, once the row is at `at` and the shared data at `place`.
    fn row_at(&self, at: usize, place: usize) -> Result<[u8; MESH_SIZE]> {
        let mut row = self.row;
        for (i, start) in self.starts.iter().enumerate() {
            let to_part = match start {
                Some(start) => step(at + MESH_PARTS + 4 * i, place + start)?,
                None => [0; 4],
            };
            put(&mut row, MESH_PARTS + 4 * i, &to_part);
        }
        Ok(row)
    }

    fn points(&self, data: &[u8]) -> Result<Vec<Vec3>> {
        let count = bytes::u16_le(&self.row, MESH_COUNTS)? as usize;
        let start = self.starts[PART_POINTS].ok_or_else(|| Error::new("a physics mesh has no points"))?;
        (0..count).map(|i| vec3(data, start + 12 * i)).collect()
    }
}

impl Solid {
    /// Triangles that things cannot pass, open or closed. They stop bullets,
    /// and whatever moves through them, from both sides; but what stands or
    /// lies on them is only held by their front, the side from which their
    /// corners run counter-clockwise. Each material becomes a solid of its
    /// own, and so does what is too much for one.
    pub fn divide(points: &[Vec3], triangles: &[[u32; 3]], materials: &[u32], surface: Surface) -> Result<Vec<Solid>> {
        let faces = Faces::tidy(points, triangles, materials)?;
        let mut by_material: BTreeMap<u32, Vec<[u32; 3]>> = BTreeMap::new();
        for (triangle, material) in faces.triangles.iter().zip(&faces.materials) {
            by_material.entry(*material).or_default().push(*triangle);
        }
        let limit = if surface[0] == STOPS_NOTHING { CORNER_LIMIT / 3 } else { SOLDIER_FACE_LIMIT };
        let mut out = Vec::new();
        for (material, triangles) in by_material {
            let around: Vec<Bounds> = triangles.iter().map(|t| Bounds::around(t.map(|i| faces.points[i as usize]))).collect();
            for part in boxes::divide(&around, limit) {
                let part: Vec<[u32; 3]> = part.iter().map(|&i| triangles[i]).collect();
                out.push(Solid::new(&faces.points, &part, surface, material)?);
            }
        }
        Ok(out)
    }

    /// The corners of at most `CORNER_LIMIT / 3` triangles fit in 16 bits.
    fn new(points: &[Vec3], triangles: &[[u32; 3]], surface: Surface, material: u32) -> Result<Solid> {
        if triangles.is_empty() || 3 * triangles.len() > CORNER_LIMIT {
            return Err(Error::new("a solid has no faces or too many"));
        }
        // number only the points in use
        let mut numbers = HashMap::new();
        let mut used = Vec::new();
        let whole = Bounds::around(triangles.iter().flatten().map(|&i| points[i as usize]));
        let middle = (whole.low + whole.high) / 2.0;
        let mut corner = |i: u32| {
            *numbers.entry(i).or_insert_with(|| {
                used.push(points[i as usize] - middle);
                used.len() as u16 - 1
            })
        };
        let faces: Vec<[u16; 3]> = triangles.iter().map(|t| t.map(&mut corner)).collect();
        let around: Vec<Bounds> = faces.iter().map(|f| Bounds::around(f.map(|i| used[i as usize]))).collect();
        // the tree goes by the order of the faces
        let order = boxes::order(&around);
        let faces: Vec<[u16; 3]> = order.iter().map(|&i| faces[i]).collect();
        let sorted: Vec<Bounds> = order.iter().map(|&i| around[i]).collect();
        let (bounds, nodes) = boxes::build(&sorted);
        let edges = (surface[0] != STOPS_NOTHING).then(|| edges(&used, &faces).into_iter().flat_map(f32::to_le_bytes).collect());
        let starts: Vec<u16> = (0..=faces.len() as u16).map(|i| 3 * i).collect();
        let (mesh, data) = Mesh::of(&used, faces.as_flattened(), &starts, bounds, edges, (PART_NODES, nodes));
        Ok(Solid { kind: TRIANGLES, mesh, data, middle, surface, material })
    }

    /// A filled piece. Nearly everything that stops soldiers is made of these.
    pub fn convex(hull: &Hull, surface: Surface, material: u32) -> Result<Solid> {
        let is_inside = |i: &u16| (*i as usize) < hull.points.len();
        if hull.faces.len() < 4 || hull.faces.len() > CONVEX_FACE_LIMIT || !hull.faces.iter().flatten().all(is_inside) {
            return Err(Error::new("a convex piece has too few or too many faces"));
        }
        let whole = Bounds::around(hull.points.iter().copied());
        let middle = (whole.low + whole.high) / 2.0;
        if !middle.is_finite() {
            return Err(Error::new("a point is not a number"));
        }
        let points: Vec<Vec3> = hull.points.iter().map(|p| *p - middle).collect();
        let starts: Vec<u16> = (0..=hull.faces.len() as u16).map(|i| 3 * i).collect();
        let (mesh, data) = Mesh::convex(&points, hull.faces.as_flattened(), &starts);
        Ok(Solid { kind: CONVEX, mesh, data, middle, surface, material })
    }

    /// What it is made of. The asset beside the collision lists this too.
    pub fn material(&self) -> u32 {
        self.material
    }
}

/// Cut a closed model into filled pieces that together follow its form.
pub fn hulls(points: &[Vec3], triangles: &[[u32; 3]]) -> Result<Vec<Hull>> {
    let is_inside = |i: &u32| (*i as usize) < points.len();
    if triangles.is_empty() || !triangles.iter().flatten().all(is_inside) || points.iter().any(|p| !p.is_finite()) {
        return Err(Error::new("the solid shape is damaged"));
    }
    let Faces { points, triangles, .. } = Faces::tidy(points, triangles, &vec![0; triangles.len()])?;
    if triangles.is_empty() {
        return Err(Error::new("the solid shape has no faces"));
    }
    let is_whole = is_convex(&points, &triangles);
    let points: Vec<Point<f32>> = points.iter().map(|p| Point::new(p.x, p.y, p.z)).collect();
    if is_whole {
        return Ok(vec![Hull::around(&points)]);
    }
    let settings = VHACDParameters { resolution: 128, concavity: 0.005, max_convex_hulls: 64, ..Default::default() };
    let cut = VHACD::decompose(&settings, &points, &triangles, true);
    let pieces = cut.compute_primitive_intersections(&points, &triangles);
    Ok(pieces.iter().filter(|piece| piece.len() >= 4).map(|piece| Hull::around(piece)).collect())
}

/// Whether no point is in front of any face, so that nothing has to be cut.
fn is_convex(points: &[Vec3], triangles: &[[u32; 3]]) -> bool {
    triangles.iter().all(|face| {
        let [a, b, c] = face.map(|i| points[i as usize]);
        let way = (b - a).cross(c - a).normalize_or_zero();
        way == Vec3::ZERO || points.iter().all(|point| way.dot(*point - a) < THINNEST)
    }) && points.len() <= CONVEX_FACE_LIMIT
}

impl Hull {
    /// The library can fail on points that nearly touch or line up, so they
    /// are put on a grid, a coarser one each time, until the result is right
    /// and simple enough.
    fn around(points: &[Point<f32>]) -> Hull {
        for grid in HULL_GRIDS {
            let places: BTreeSet<[i32; 3]> = points.iter().map(|p| [p.x, p.y, p.z].map(|v| (v / grid).round() as i32)).collect();
            let tidy: Vec<Point<f32>> = places.iter().map(|p| Point::from(p.map(|v| v as f32 * grid))).collect();
            let Ok((corners, faces)) = try_convex_hull(&tidy) else { continue };
            let hull = Hull {
                points: corners.iter().map(|p| Vec3::new(p.x, p.y, p.z)).collect(),
                faces: faces.iter().map(|f| f.map(|i| i as u16)).collect(),
            };
            let reach = tidy.iter().map(|p| hull.distance(Vec3::new(p.x, p.y, p.z))).fold(0.0, f32::max);
            let middle = hull.points.iter().sum::<Vec3>() / hull.points.len().max(1) as f32;
            // a flat one has two sides and nothing in between
            let is_filled = hull.distance(middle) < -THINNEST / 4.0;
            if is_filled && reach < grid && (4..=CONVEX_FACE_LIMIT).contains(&hull.faces.len()) {
                return hull;
            }
        }
        Hull::boxed(points)
    }

    /// A box around points that are too thin for anything else.
    fn boxed(points: &[Point<f32>]) -> Hull {
        let all = Bounds::around(points.iter().map(|p| Vec3::new(p.x, p.y, p.z)));
        let more = (Vec3::splat(THINNEST) - (all.high - all.low)).max(Vec3::ZERO) / 2.0;
        let (low, high) = (all.low - more, all.high + more);
        let corner = |i: usize| Vec3::new([low.x, high.x][i & 1], [low.y, high.y][i >> 1 & 1], [low.z, high.z][i >> 2]);
        const FACES: [[u16; 3]; 12] = [[0, 2, 1], [1, 2, 3], [4, 5, 6], [5, 7, 6], [0, 1, 4], [1, 5, 4], [2, 6, 3], [3, 6, 7], [0, 4, 2], [2, 4, 6], [1, 3, 5], [3, 7, 5]];
        Hull { points: (0..8).map(corner).collect(), faces: FACES.to_vec() }
    }

    /// How far a point is in front of the nearest face; below 0 is inside.
    pub fn distance(&self, point: Vec3) -> f32 {
        let from = |face: &[u16; 3]| {
            let [a, b, c] = face.map(|i| self.points[i as usize]);
            (b - a).cross(c - a).normalize_or_zero().dot(point - a)
        };
        self.faces.iter().map(from).fold(f32::NEG_INFINITY, f32::max)
    }
}

/// A direction in two numbers: folded onto an octahedron, seen from above.
fn packed_direction(way: Vec3) -> [i16; 2] {
    let way = way / way.abs().element_sum().max(f32::MIN_POSITIVE);
    let side = |v: f32| if v >= 0.0 { 1.0 } else { -1.0 };
    let (x, y) = match way.z < 0.0 {
        true => ((1.0 - way.y.abs()) * side(way.x), (1.0 - way.x.abs()) * side(way.y)),
        false => (way.x, way.y),
    };
    [x, y].map(|v| (v * i16::MAX as f32).round() as i16)
}

/// A face's direction, packed, and how far its plane is from the middle.
fn plane(ring: &[Vec3]) -> [u8; 8] {
    let sum: Vec3 = (0..ring.len()).map(|i| (ring[i] - ring[0]).cross(ring[(i + 1) % ring.len()] - ring[0])).sum();
    let way = sum.normalize_or_zero();
    let [x, y] = packed_direction(way).map(i16::to_le_bytes);
    let far = (-way.dot(ring[0])).to_le_bytes();
    [x[0], x[1], y[0], y[1], far[0], far[1], far[2], far[3]]
}

impl Mesh {
    /// Faces may have any number of sides here: `face_starts` says where each
    /// one's corners begin, and then where the last one's end.
    fn convex(points: &[Vec3], corners: &[u16], face_starts: &[u16]) -> (Mesh, Vec<u8>) {
        let ring = |ends: &[u16]| corners[ends[0] as usize..ends[1] as usize].iter().map(|&i| points[i as usize]).collect::<Vec<_>>();
        let planes = face_starts.windows(2).flat_map(|ends| plane(&ring(ends))).collect();
        let no_box = Bounds { low: Vec3::ZERO, high: Vec3::ZERO };
        Mesh::of(points, corners, face_starts, no_box, None, (PART_PLANES, planes))
    }

    /// `last` is the part that ends the data: the planes, or the tree's nodes.
    fn of(points: &[Vec3], corners: &[u16], face_starts: &[u16], bounds: Bounds, edges: Option<Vec<u8>>, last: (usize, Vec<u8>)) -> (Mesh, Vec<u8>) {
        // for every point, the corners that use it
        let mut users: Vec<Vec<u16>> = vec![Vec::new(); points.len()];
        for (corner, &point) in corners.iter().enumerate() {
            users[point as usize].push(corner as u16);
        }
        let mut firsts = vec![0u16];
        firsts.extend(users.iter().scan(0, |sum, row| {
            *sum += row.len() as u16;
            Some(*sum)
        }));

        let mut data: Vec<u8> = points.iter().flat_map(|p| p.to_array()).flat_map(f32::to_le_bytes).collect();
        let mut starts = [None; PART_COUNT];
        starts[PART_POINTS] = Some(0);
        let mut add = |part: usize, rows: Vec<u8>, alignment: usize| {
            data.resize(data.len().next_multiple_of(alignment), 0);
            starts[part] = Some(data.len());
            data.extend(rows);
        };
        let words = |rows: &[u16]| rows.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>();
        add(1, words(&firsts), 2);
        add(2, words(&users.concat()), 2);
        add(3, words(corners), 2);
        if let Some(edges) = edges {
            add(PART_EDGES, edges, 4);
        }
        add(5, words(face_starts), 2);
        let (part, rows) = last;
        let node_count = if part == PART_NODES { rows.len() / NODE_SIZE } else { 0 };
        if !rows.is_empty() {
            add(part, rows, if part == PART_NODES { NODE_SIZE } else { 4 });
        }
        data.resize(data.len().next_multiple_of(ALIGNMENT), 0);

        let mut row = [0; MESH_SIZE];
        put(&mut row, 0, bytemuck::bytes_of(&[bounds.low.to_array(), bounds.high.to_array()]));
        let counts = [points.len(), corners.len(), face_starts.len() - 1, node_count].map(|n| n as u16);
        put(&mut row, MESH_COUNTS, bytemuck::bytes_of(&counts));
        (Mesh { row, starts }, data)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::store::Store;

    const LEVEL: &str = "season01/game/levels/mp_ridge/world/staticmodelgroup.physics";
    /// Directions are packed by rounding, which can go either way.
    const ROUNDING: i32 = 2;

    #[test]
    fn the_games_convex_pieces_can_be_made_again() {
        let Ok(store) = Store::open(&|_| {}) else { return };
        let file = store.find(LEVEL, "physics").unwrap();
        let level = Physics::parse(&store.read(&store.index.entries[file]).unwrap()).unwrap();
        let (mut all, mut same, mut planes, mut near) = (0, 0, 0, 0);
        for mesh in level.shapes.iter().filter(|s| s[SHAPE_KIND] == CONVEX as u8).map(|s| bytes::u32_le(s, SHAPE_MESH).unwrap()).collect::<HashSet<_>>() {
            let old = &level.meshes[mesh as usize];
            let count = |i: usize| bytes::u16_le(&old.row, MESH_COUNTS + 2 * i).unwrap() as usize;
            let part = |i: usize, size: usize| &level.data[old.starts[i].unwrap()..][..size];
            let numbers = |i: usize, many: usize| part(i, 2 * many).chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>();
            let (new, data) = Mesh::convex(&old.points(&level.data).unwrap(), &numbers(3, count(1)), &numbers(5, count(2) + 1));
            let sizes = [(1, 2 * count(0) + 2), (2, 2 * count(1)), (3, 2 * count(1)), (5, 2 * count(2) + 2)];
            let is_same = sizes.iter().all(|&(i, size)| data[new.starts[i].unwrap()..][..size] == *part(i, size));
            all += 1;
            same += usize::from(is_same && new.row[..MESH_PARTS] == old.row[..MESH_PARTS]);
            if old.starts[PART_PLANES].is_none() {
                continue;
            }
            for (a, b) in data[new.starts[PART_PLANES].unwrap()..].chunks(8).zip(part(PART_PLANES, 8 * count(2)).chunks(8)) {
                let ways = |d: &[u8]| [0, 2].map(|i| i16::from_le_bytes([d[i], d[i + 1]]) as i32);
                let far = |d: &[u8]| bytes::f32_le(d, 4).unwrap();
                planes += 1;
                let is_near = ways(a).iter().zip(ways(b)).all(|(a, b)| (a - b).abs() <= ROUNDING);
                near += usize::from(is_near && (far(a) - far(b)).abs() < 0.001);
            }
        }
        println!("{same} of {all} the same to the byte but for planes; {near} of {planes} planes the same");
        assert!(all > 500 && same * 100 > all * 99, "pieces");
        assert!(near * 100 > planes * 99, "planes");
    }
}
