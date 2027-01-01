//! The meshes that bots find their way on, as NavPower has
//! them: flat convex areas that know their neighbours, and
//! a tree to find the area at a place.
use glam::Vec3;

use crate::archive::Guid;
use crate::ebx_new::{self, Class, Link, List, NewFile, Row};
use crate::{Error, Result};

/// A flat and convex place to stand on.
pub struct Area {
    /// In the order that makes its normal point up.
    pub corners: Vec<Vec3>,
    /// The area behind the side from each corner to the next.
    /// It has the same two corners.
    pub beside: Vec<Option<usize>>,
}

const HEAD_SIZE: usize = 388;
const AREA_SIZE: usize = 72;
const SIDE_SIZE: usize = 32;
const VERSION: u32 = 46;
/// Areas are named by where they start, counted from here.
const COUNTED_FROM: usize = 48;
const SIDES_LIMIT: usize = 127;

const SCALE: f32 = 1.8;

/// Who a mesh is for.
#[derive(Clone, Copy)]
pub struct Kind {
    /// The game's number for it.
    pub layer: u32,
    /// What all stock meshes of this kind say, in metres: a
    /// square, its radius, a step, and how tall it is.
    pub sizes: [f32; 4],
    /// How each sort of leap is used. Nearly all stock
    /// meshes of this kind have the same.
    leaps: &'static [LeapUse],
}

/// Who may use it, if it goes both ways, its two limits,
/// what it costs, and a distance.
type LeapUse = (u32, u32, u32, u32, f32, f32);

pub const SOLDIER: Kind = Kind {
    layer: 0,
    sizes: [0.22, 0.3, 0.2, 1.8],
    leaps: &[(1, 1, 8, 8, 5.0, 0.1), (1, 1, 8, 8, 10.0, 0.1), (1, 0, 1, 0, 5.0, 0.1), (1, 0, 1, 0, 10.0, 0.1), (1, 0, 1, 0, 1.0, 0.1), (1, 0, 1, 0, 1.0, 0.1)],
};
pub const VEHICLE: Kind = Kind {
    layer: 1,
    sizes: [0.28, 2.5, 0.4, 2.5],
    leaps: &[(2, 0, 1, 0, 3.0, 0.1), (2, 0, 1, 0, 5.0, 0.1)],
};
pub const LARGE_VEHICLE: Kind = Kind {
    layer: 5,
    sizes: [0.6, 4.5, 0.6, 3.7],
    leaps: &[(0x20, 0, 1, 0, 3.0, 0.1), (0x20, 0, 1, 0, 5.0, 0.1)],
};

pub const AIRCRAFT: Kind = Kind {
    layer: 2,
    sizes: [4.0, 12.0, 15.0, 200.0],
    leaps: &[(4, 1, u32::MAX, u32::MAX, 2.0, 0.1)],
};

/// A way over a gap, a wall or a ledge, from the higher
/// place to the lower one.
#[derive(Clone)]
pub struct Leap {
    pub from: Landing,
    pub to: Landing,
    /// Whether one can climb back up.
    pub both_ways: bool,
    /// Its sort, as a number in the list of its kind.
    pub sort: u32,
}

/// Part of the outer side of an area.
#[derive(Clone)]
pub struct Landing {
    pub area: usize,
    pub side: usize,
    /// From 0 at the side's first corner to 1 at its second.
    pub start: f32,
    pub end: f32,
}

const LEAP_USE_SIZE: u32 = 56;
/// A landing holds its end, its start, its side, and
/// whether one can leave from it.
const PARTS_OF_SIDE: f32 = 2047.0;
const START_AT: u32 = 11;
const SIDE_AT: u32 = 22;
const CAN_LEAVE: u32 = 1 << 30;
const LAYER_AT: u32 = 11;
/// At the end of each head, in all of the game's files.
const BUILD: [u32; 32] = [
    0x7ed6_14bf, 0x668e_dc2d, 0x4957_ef83, 0x8f69_ff61, 0x1ed1_cd61, 0x7216_9c9d, 0xf01d_e672, 0x774a_4f84,
    0x39e8_d702, 0xc9cb_532c, 0x7433_1e12, 0xd5f4_0c9e, 0xa4d4_9fd4, 0xcf35_7e59, 0xccf4_2232, 0x2d90_d3cf,
    0x758f_d348, 0x2a1d_d9e6, 0x2bf7_c0e5, 0x4487_8178, 0x0050_5f0e, 0xbe8d_61d4, 0x0715_057b, 0x1f82_333b,
    0xda92_7018, 0xb1ce_5464, 0x1569_3e85, 0x046a_46f8, 0xd90e_7396, 0x6867_2f16, 0x4a4a_f7d4, 0x7668_57d0,
];
/// Of an area: in no island yet, and both its costs are 1.
const NO_ISLAND: u32 = 0x3ffff << 7;
const COSTS: u32 = 0x0011_0000;
/// Of a side: nothing stands on it.
const FREE_SIDE: u32 = 0xfffc_0000;
/// Of the tree: a leaf, and where a branch has its axis.
const LEAF: u32 = 1 << 31;
const AXIS_AT: u32 = 28;
/// So that rounding leaves no corner outside of the tree.
const MARGIN: f32 = 0.001;

fn normal_of([a, b, c]: [Vec3; 3]) -> Vec3 {
    (b - a).cross(c - a)
}

/// The middle of an area by its surface.
fn middle(corners: &[Vec3]) -> Vec3 {
    let mut whole = 0.0;
    let mut sum = Vec3::ZERO;
    for pair in corners[1..].windows(2) {
        let surface = normal_of([corners[0], pair[0], pair[1]]).length();
        whole += surface;
        sum += surface * (corners[0] + pair[0] + pair[1]) / 3.0;
    }
    if whole > f32::EPSILON { sum / whole } else { corners.iter().sum::<Vec3>() / corners.len() as f32 }
}

/// It makes the largest triangle with the first two.
fn farthest_corner(corners: &[Vec3]) -> usize {
    let surface = |corner: usize| normal_of([corners[0], corners[1], corners[corner]]).length();
    (2..corners.len()).fold(2, |best, corner| if surface(corner) > surface(best) { corner } else { best })
}

fn check(areas: &[Area]) -> Result<()> {
    for (number, area) in areas.iter().enumerate() {
        let sides = area.corners.len();
        if !(3..=SIDES_LIMIT).contains(&sides) || area.beside.len() != sides || !area.corners.iter().all(|corner| corner.is_finite()) {
            return Err(Error::new(format!("area {number} of a navmesh has {sides} corners and {} sides", area.beside.len())));
        }
        if area.beside.iter().flatten().any(|&other| other >= areas.len() || other == number) {
            return Err(Error::new(format!("area {number} of a navmesh has a neighbour that is not there")));
        }
        // the game would go round between the two forever
        let mut others: Vec<usize> = area.beside.iter().flatten().copied().collect();
        others.sort_unstable();
        if others.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(Error::new(format!("area {number} of a navmesh shares two sides with another one")));
        }
    }
    Ok(())
}

/// Where areas are, as the lowest and the highest corner.
fn reach_of(areas: &[Area], numbers: &[usize]) -> (Vec3, Vec3) {
    let corners = numbers.iter().flat_map(|&number| &areas[number].corners);
    corners.fold((Vec3::MAX, Vec3::MIN), |(low, high), corner| (low.min(*corner), high.max(*corner)))
}

/// Add the tree of some areas: a leaf, or two halves.
fn add_tree(areas: &[Area], starts: &[usize], middles: &[Vec3], numbers: &mut [usize], out: &mut Vec<u8>) {
    if let [only] = numbers {
        out.extend((LEAF | (starts[*only] - COUNTED_FROM) as u32).to_le_bytes());
        return;
    }
    let (low, high) = numbers.iter().fold((Vec3::MAX, Vec3::MIN), |(low, high), &number| (low.min(middles[number]), high.max(middles[number])));
    let size = high - low;
    let axis = (0..3).fold(0, |best, axis| if size[axis] > size[best] { axis } else { best });
    let half = numbers.len() / 2;
    numbers.select_nth_unstable_by(half, |&a, &b| middles[a][axis].total_cmp(&middles[b][axis]));
    let (left, right) = numbers.split_at_mut(half);

    let branch = out.len();
    out.extend([0; 4]);
    out.extend((reach_of(areas, left).1[axis] + MARGIN).to_le_bytes());
    out.extend((reach_of(areas, right).0[axis] - MARGIN).to_le_bytes());
    add_tree(areas, starts, middles, left, out);
    let to_right = (out.len() - branch) as u32;
    out[branch..branch + 4].copy_from_slice(&((axis as u32) << AXIS_AT | to_right).to_le_bytes());
    add_tree(areas, starts, middles, right, out);
}

fn check_leaps(kind: &Kind, areas: &[Area], leaps: &[Leap]) -> Result<()> {
    let is_fine = |at: &Landing| {
        let is_outer = areas.get(at.area).and_then(|area| area.beside.get(at.side)).is_some_and(Option::is_none);
        is_outer && (0.0..=1.0).contains(&at.start) && (0.0..=1.0).contains(&at.end) && at.start < at.end
    };
    match leaps.iter().position(|leap| leap.sort as usize >= kind.leaps.len() || !is_fine(&leap.from) || !is_fine(&leap.to)) {
        Some(number) => Err(Error::new(format!("leap {number} of a navmesh leads nowhere"))),
        None => Ok(()),
    }
}

/// The ways between areas, and how each sort is used.
fn leap_records(kind: &Kind, starts: &[usize], leaps: &[Leap]) -> (Vec<u8>, Vec<u8>) {
    let mut out: Vec<u32> = Vec::with_capacity(6 * leaps.len());
    for (number, leap) in leaps.iter().enumerate() {
        for (at, can_leave) in [(&leap.from, true), (&leap.to, leap.both_ways)] {
            let part = |along: f32| (along * PARTS_OF_SIDE) as u32;
            let side = (at.side as u32) << SIDE_AT | part(at.start) << START_AT | part(at.end);
            out.extend([(starts[at.area] - HEAD_SIZE) as u32, side | if can_leave { CAN_LEAVE } else { 0 }]);
        }
        out.extend([leap.sort, number as u32]);
    }
    let uses: Vec<u32> = kind.leaps.iter().flat_map(|&(who, both, one, other, cost, distance)| {
        [who, 1, 0, 0, both, 0, one, other, cost.to_bits(), distance.to_bits(), 3.0_f32.to_bits(), 0, 0, 0]
    }).collect();
    (bytemuck::cast_slice(&out).to_vec(), bytemuck::cast_slice(&uses).to_vec())
}

/// The mesh as the game loads it.
pub fn write(kind: &Kind, areas: &[Area], leaps: &[Leap]) -> Result<Vec<u8>> {
    check(areas)?;
    check_leaps(kind, areas, leaps)?;
    if areas.is_empty() {
        return Err(Error::new("a navmesh has no areas"));
    }
    let mut starts = Vec::with_capacity(areas.len());
    let mut end = HEAD_SIZE;
    for area in areas {
        starts.push(end);
        end += AREA_SIZE + SIDE_SIZE * area.corners.len();
    }
    if end >= 1 << AXIS_AT {
        return Err(Error::new("a navmesh is too large"));
    }
    let middles: Vec<Vec3> = areas.iter().map(|area| middle(&area.corners)).collect();

    let mut body = Vec::with_capacity(end - HEAD_SIZE);
    for (area, middle) in areas.iter().zip(&middles) {
        let radius = area.corners.iter().map(|corner| corner.distance(*middle)).fold(0.0, f32::max);
        body.extend([0; 32]);
        body.extend(bytemuck::cast_slice(&[middle.x, middle.y, middle.z, radius]));
        let (use_by_all, ground) = (u32::MAX, 1);
        let about = (farthest_corner(&area.corners) as u32) << 24 | COSTS | kind.layer << LAYER_AT;
        body.extend(bytemuck::cast_slice(&[use_by_all, ground, NO_ISLAND | area.corners.len() as u32, about, 0, 0]));
        for (corner, beside) in area.corners.iter().zip(&area.beside) {
            let to = beside.map_or(0, |other| (starts[other] - COUNTED_FROM) as u64);
            // how far it is to the middle of the other one
            let way = beside.map_or(0, |other| (middle.distance(middles[other]) * 1000.0 / SCALE).round() as u32);
            body.extend(to.to_le_bytes());
            body.extend(bytemuck::cast_slice(&corner.to_array()));
            body.extend(bytemuck::cast_slice(&[FREE_SIDE, way, 0]));
        }
    }

    let mut numbers: Vec<usize> = (0..areas.len()).collect();
    let (low, high) = reach_of(areas, &numbers);
    let mut branches = Vec::new();
    add_tree(areas, &starts, &middles, &mut numbers, &mut branches);
    let mut tree: Vec<u8> = bytemuck::cast_slice(&[(low - MARGIN).to_array(), (high + MARGIN).to_array()]).to_vec();
    tree.extend((branches.len() as u32).to_le_bytes());
    tree.extend(branches);
    let (leaps, uses) = leap_records(kind, &starts, leaps);
    Ok(with_head(kind, [&body, &tree, &leaps, &uses], low, high))
}

/// What `PathfindingBlobAsset` is to the game.
const ASSET: Class = Class { kind: ebx_new::Kind { name: "PathfindingBlobAsset", signature: 0xae7c_23d7 }, size: 80, alignment: 8 };
const SIZES: List = List { hash: 0x4cda_dbe7, flags: 0x208, kind: None, inside: None, alignment: 4 };

/// The file that says which chunk has the meshes of a map,
/// one behind the other, and how large each of them is.
pub fn asset(path: &str, id: Guid, object: Guid, chunk: Guid, sizes: &[usize]) -> Result<Vec<u8>> {
    let size = |bytes: usize| (bytes as u32).to_le_bytes();
    let rows = sizes.iter().map(|&bytes| Row { data: size(bytes).to_vec(), links: Vec::new() }).collect();
    let mut file = NewFile::new(id);
    let asset = file.add(ASSET, Some(object));
    file.link(asset, 24, Link::Text(path.to_owned()));
    file.link(asset, 32, Link::Rows(SIZES, rows));
    file.put(asset, 40, &chunk);
    file.put(asset, 56, &size(sizes.iter().sum()));
    file.link(asset, 64, Link::Empty);
    file.to_bytes()
}

fn with_head(kind: &Kind, parts: [&[u8]; 4], low: Vec3, high: Vec3) -> Vec<u8> {
    let [areas, tree, links, tables] = parts.map(|part| part.len() as u32);
    let size = HEAD_SIZE as u32 + areas + tree + links + tables;
    let mut head: Vec<u32> = vec![0, 2, size - 24, 0, 0, 0x0100_0001, 0x1_0000, size - 36, 1, 0, VERSION, 1];
    head.extend([VERSION, kind.layer, areas, tree, links, tables, LEAP_USE_SIZE, tables / LEAP_USE_SIZE, size - COUNTED_FROM as u32, 0]);
    head.extend([SCALE].iter().chain(&kind.sizes).chain(&low.to_array()).chain(&high.to_array()).map(|value| value.to_bits()));
    let up = 1;
    head.push(up);
    head.resize(HEAD_SIZE / 4 - BUILD.len(), 0);
    head.extend(BUILD);
    let mut out = [&[bytemuck::cast_slice(&head)], parts.as_slice()].concat().concat();
    // the sum of all numbers behind the first head
    let sum = out[24..].as_chunks().0.iter().fold(0_u32, |sum, number| sum.wrapping_add(u32::from_le_bytes(*number)));
    out[12..16].copy_from_slice(&sum.to_le_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn number(data: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(data[at..at + 4].try_into().unwrap())
    }

    /// Four squares in a row, each beside the next one.
    fn row() -> Vec<Area> {
        (0..4).map(|i| {
            let corner = |x: usize, z: f32| Vec3::new(x as f32, 5.0, z);
            let corners = vec![corner(i, 0.0), corner(i, 1.0), corner(i + 1, 1.0), corner(i + 1, 0.0)];
            let beside = vec![i.checked_sub(1), None, (i < 3).then_some(i + 1), None];
            Area { corners, beside }
        }).collect()
    }

    /// The areas that the tree leads to, by where they start.
    fn leaves(tree: &[u8], at: usize, out: &mut Vec<usize>) {
        let word = number(tree, at);
        if word & LEAF != 0 {
            out.push((word & !LEAF) as usize + COUNTED_FROM);
            return;
        }
        leaves(tree, at + 12, out);
        leaves(tree, at + (word & 0xfff_ffff) as usize, out);
    }

    #[test]
    fn the_game_can_follow_a_navmesh() {
        let data = write(&SOLDIER, &row(), &[]).unwrap();
        let size = data.len();
        let sum = data[24..].chunks(4).fold(0_u32, |sum, part| sum.wrapping_add(number(part, 0)));
        assert_eq!(number(&data, 12), sum, "the game refuses a wrong sum");
        assert_eq!((number(&data, 8), number(&data, 28), number(&data, 80)), (size as u32 - 24, size as u32 - 36, size as u32 - 48));

        let one = AREA_SIZE + 4 * SIDE_SIZE;
        let starts: Vec<usize> = (0..4).map(|i| HEAD_SIZE + i * one).collect();
        let mut found = Vec::new();
        leaves(&data[HEAD_SIZE + 4 * one + 28..], 0, &mut found);
        found.sort();
        assert_eq!(found, starts, "the tree has each area once");
        let to = number(&data, starts[1] + AREA_SIZE + 2 * SIDE_SIZE) as usize;
        assert_eq!(to + COUNTED_FROM, starts[2], "a side names the area behind it");
    }

    #[test]
    fn a_navmesh_with_wrong_neighbours_is_refused() {
        let mut areas = row();
        areas[0].beside[1] = Some(4);
        assert!(write(&SOLDIER, &areas, &[]).is_err());
        assert!(write(&SOLDIER, &[], &[]).is_err());
        let mut areas = row();
        areas[1].beside[1] = Some(2);
        assert!(write(&SOLDIER, &areas, &[]).is_err(), "two sides with the same area freeze the game");
    }

    #[test]
    fn a_leap_is_written_as_in_the_games_meshes() {
        let landing = |area, side, start, end| Landing { area, side, start, end };
        let leap = Leap { from: landing(0, 1, 0.5, 1.0), to: landing(2, 3, 0.0, 0.5), both_ways: false, sort: 1 };
        let data = write(&VEHICLE, &row(), std::slice::from_ref(&leap)).unwrap();
        let size = |at: usize| number(&data, at) as usize;
        let (areas, tree, leaps, uses) = (size(56), size(60), size(64), size(68));
        assert_eq!(HEAD_SIZE + areas + tree + leaps + uses, data.len());
        assert_eq!((leaps, uses, size(76), size(52)), (24, 2 * 56, 2, 1));
        let at = HEAD_SIZE + areas + tree;
        // both as stock meshes have them for half a side
        assert_eq!([0, 4, 8, 12, 16].map(|i| number(&data, at + i)), [0, 0x405f_ffff, 2 * 200, 0x00c0_03ff, 1]);
        assert_eq!(number(&data, HEAD_SIZE + 60) >> 11 & 31, 1, "areas say whose they are");

        let inner = Leap { from: landing(0, 2, 0.0, 1.0), ..leap };
        assert!(write(&VEHICLE, &row(), &[inner]).is_err(), "no leap starts where one can walk on");
    }
}
