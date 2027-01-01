//! Where bots can walk, worked out from all that is solid.
//! Recast finds the floors, one square tile at a time. Here
//! they become flat areas that fit together at every side.
use std::collections::{BTreeMap, HashMap, HashSet};

use glam::Vec3;
use rayon::prelude::*;
use rerecast::{Aabb3d, AreaType, BuildContoursFlags, DetailNavmesh, HeightfieldBuilder, TriMesh};

use super::depths::{Face, REACH};
use super::leaps::{self, Leaper, Rule};
use super::plan::Sea;
use crate::navmesh::{Area, Kind, Landing, Leap, AIRCRAFT, LARGE_VEHICLE, SOLDIER, VEHICLE};
use crate::{Error, Result};

/// Somebody who walks, drives or flies, as Recast counts:
/// lengths in squares, and heights in steps.
pub struct Walker {
    pub name: &'static str,
    pub kind: Kind,
    /// Of a step of height, in metres.
    cell_height: f32,
    /// Bots measure their way from middle to middle, so areas
    /// are no wider than the game's own, in metres.
    widest: f32,
    /// How many squares along each side a tile has.
    tile: u16,
    radius: u16,
    tall: u16,
    step: u16,
    /// In degrees. In stock meshes less than 1 % is steeper.
    steepest: f32,
    /// How far its floors may be off the ground, in metres.
    height_error: f32,
    /// From a flag or base to where it can be.
    near: f32,
    leaper: Leaper,
}

const ON_FOOT: Leaper = Leaper {
    rules: &[
        Rule { drop: (0.0, 0.5), gap: 1.7, both_ways: true },
        Rule { drop: (0.5, 2.25), gap: 1.7, both_ways: true },
        Rule { drop: (2.25, 4.0), gap: 1.45, both_ways: false },
        Rule { drop: (4.0, 10.0), gap: 2.0, both_ways: false },
        Rule { drop: (10.0, 20.0), gap: 5.0, both_ways: false },
    ],
    tall: 1.0,
    heights: &[0.15, 0.5, 0.9, 1.2],
    climb: 2.6,
};
/// Aircraft pass over what is lower than 15 m, and rise
/// beside what is higher.
const IN_THE_AIR: Leaper = Leaper {
    rules: &[Rule { drop: (15.0, 310.0), gap: 60.0, both_ways: true }],
    tall: 10.0,
    heights: &[5.0],
    climb: 400.0,
};
pub const WALKERS: [Walker; 4] = [
    Walker { name: "on foot", kind: SOLDIER, cell_height: 0.1, widest: 28.0, tile: 100, radius: 2, tall: 18, step: 4, steepest: 45.0, height_error: 0.3, near: 10.0, leaper: ON_FOOT },
    Walker {
        name: "in vehicles", kind: VEHICLE, cell_height: 0.1, widest: 28.0, tile: 100, radius: 9, tall: 25, step: 4, steepest: 35.0, height_error: 0.6, near: 40.0,
        leaper: Leaper { rules: &[Rule { drop: (0.2, 2.0), gap: 7.7, both_ways: false }], tall: 2.0, heights: &[0.5], climb: 0.0 },
    },
    Walker {
        name: "in large vehicles", kind: LARGE_VEHICLE, cell_height: 0.1, widest: 28.0, tile: 50, radius: 8, tall: 37, step: 6, steepest: 35.0, height_error: 0.6, near: 40.0,
        leaper: Leaper { rules: &[Rule { drop: (0.2, 2.0), gap: 8.0, both_ways: false }], tall: 3.0, heights: &[0.5], climb: 0.0 },
    },
    Walker {
        name: "in aircraft", kind: AIRCRAFT, cell_height: 1.0, widest: 120.0, tile: 20, radius: 3, tall: 200, step: 15, steepest: 45.0, height_error: 3.0, near: 80.0,
        leaper: IN_THE_AIR,
    },
];

impl Walker {
    fn cell(&self) -> f32 {
        self.kind.sizes[0]
    }

    fn tile(&self) -> f32 {
        self.cell() * f32::from(self.tile)
    }

    /// Squares around a tile that its neighbours have too.
    fn border(&self) -> u16 {
        self.radius + 3
    }

    /// Corners this close above each other are the same one.
    fn same_floor(&self) -> f32 {
        6.0 * self.cell_height
    }

    fn flies(&self) -> bool {
        self.kind.layer == AIRCRAFT.layer
    }

    fn reach(&self) -> f32 {
        self.leaper.rules.iter().map(|rule| rule.gap).fold(0.0, f32::max) + leaps::WIDEST / 2.0 + 1.0
    }
}

/// Floors smaller than this are left out, in squares.
const MIN_FLOOR: u16 = 64;
const MERGED_FLOOR: u16 = 400;
/// How far a side may be off the wall, in squares.
const SIDE_ERROR: f32 = 1.3;
const LONGEST_SIDE: u16 = 54;
const CORNERS: u16 = 6;
/// Between measured heights, for each metre of error.
const SAMPLES: f32 = 10.0;
/// Places are kept as whole centimetres.
const PARTS: f32 = 100.0;
/// How far a corner may be off a side that it splits.
const OFF_SIDE: f32 = 0.015;
/// How far a corner may be off the plane of its area.
const OFF_PLANE: f32 = 0.001;
const MOST_SIDES: usize = 60;
/// How deep bots may wade.
const WADING: f32 = 1.0;
/// From a flag or base to the floor that belongs to it.
const NEAR_BELOW: f32 = 3.0;
/// Of a grid to look up corners in.
const BOX: f32 = 2.0;
/// The least of a grid to look up what is solid in.
const SOLID_BOX: f32 = 8.0;

/// Where bots can go, and the places they cannot get to.
pub struct Paths {
    pub areas: Vec<Area>,
    pub leaps: Vec<Leap>,
    /// Those of `starts` that the first one has no way to.
    pub cut_off: Vec<Vec3>,
}

/// Floors that fit together, as triangles of corners.
struct Floors {
    corners: Vec<Vec3>,
    faces: Vec<[usize; 3]>,
}

type Side = (usize, usize);

fn failed(error: impl std::fmt::Display) -> Error {
    Error::new(format!("no paths for bots: {error}"))
}

/// Everything solid in each tile of this size, and so far
/// around it.
fn in_tiles(faces: &[Face], size: f32, edge: f32) -> HashMap<(i32, i32), Vec<Face>> {
    let mut out: HashMap<_, Vec<Face>> = HashMap::new();
    for face in faces {
        let low = face[0].min(face[1]).min(face[2]) - edge;
        let high = face[0].max(face[1]).max(face[2]) + edge;
        let tile = |metres: f32| (metres / size).floor() as i32;
        for x in tile(low.x)..=tile(high.x) {
            for z in tile(low.z)..=tile(high.z) {
                out.entry((x, z)).or_default().push(*face);
            }
        }
    }
    out
}

/// The floors of one tile, as loose triangles.
fn floors_of(walker: &Walker, (x, z): (i32, i32), faces: &[Face], sea: Option<&Sea>) -> Result<Vec<Face>> {
    let &Walker { radius, tall, step, steepest, cell_height, .. } = walker;
    let (cell_size, border) = (walker.cell(), walker.border());
    let mut mesh = TriMesh::default();
    for (number, face) in faces.iter().enumerate() {
        let [a, b, c] = *face;
        // a floor is one from whichever side it was made
        let is_up = (b - a).cross(c - a).y >= 0.0;
        let face = if is_up { [a, b, c] } else { [a, c, b] };
        face.iter().for_each(|corner| mesh.vertices.push(corner.to_array().into()));
        let first = 3 * number as u32;
        mesh.indices.push([first, first + 1, first + 2].into());
        mesh.area_types.push(AreaType::NOT_WALKABLE);
    }
    mesh.mark_walkable_triangles(steepest.to_radians());

    let heights = faces.iter().flatten().map(|corner| corner.y);
    let (low, high) = heights.fold((f32::MAX, f32::MIN), |(low, high), y| (low.min(y), high.max(y)));
    // all tiles count heights in the same steps
    let low = ((low / cell_height).floor() - 1.0) * cell_height;
    let high = high + f32::from(tall + 1) * cell_height;
    let half = walker.tile() / 2.0 + f32::from(border) * cell_size;
    let middle = [(x as f32 + 0.5) * walker.tile(), (low + high) / 2.0, (z as f32 + 0.5) * walker.tile()];
    let aabb = Aabb3d::new(middle, [half, (high - low) / 2.0, half]);

    let mut field = HeightfieldBuilder { aabb, cell_size, cell_height }.build().map_err(failed)?;
    field.rasterize_triangles(&mesh, step).map_err(failed)?;
    field.filter_low_hanging_walkable_obstacles(step);
    field.filter_ledge_spans(tall, step);
    field.filter_walkable_low_height_spans(tall);
    let mut field = field.into_compact(tall, step).map_err(failed)?;
    if let Some(sea) = sea {
        for (number, cell) in field.cells.iter().enumerate() {
            let along = |squares: usize| (squares as f32 + 0.5) * cell_size;
            let (x, z) = (number % usize::from(field.width), number / usize::from(field.width));
            let (x, z) = (field.aabb.min.x + along(x), field.aabb.min.z + along(z));
            for span in cell.index_range() {
                let height = field.aabb.min.y + f32::from(field.spans[span].y) * cell_height;
                if is_under(sea, Vec3::new(x, height, z)) {
                    field.areas[span] = AreaType::NOT_WALKABLE;
                }
            }
        }
    }
    field.erode_walkable_area(radius);
    field.build_distance_field();
    field.build_regions(border, MIN_FLOOR, MERGED_FLOOR).map_err(failed)?;
    let contours = field.build_contours(SIDE_ERROR, LONGEST_SIDE, BuildContoursFlags::DEFAULT);
    let plain = contours.into_polygon_mesh(CORNERS).map_err(failed)?;
    let fine = DetailNavmesh::new(&plain, &field, SAMPLES * walker.height_error, walker.height_error).map_err(failed)?;

    let mut out = Vec::with_capacity(fine.triangles.len());
    for (part, ring) in fine.meshes.iter().zip(plain.polygons()) {
        let first = part.base_vertex_index as usize;
        // where Recast finds no height, it says one far above
        if fine.vertices[first..first + part.vertex_count as usize].iter().any(|corner| corner.y > high) {
            let corner = |i: u16| {
                let [x, y, z] = plain.vertices[usize::from(i)].to_array().map(f32::from);
                Vec3::from(plain.aabb.min.to_array()) + Vec3::new(x * cell_size, y * cell_height, z * cell_size)
            };
            let ring: Vec<Vec3> = ring.map(corner).collect();
            out.extend(ring[1..].windows(2).map(|pair| [ring[0], pair[0], pair[1]]));
            continue;
        }
        let first = part.base_triangle_index as usize;
        for face in &fine.triangles[first..first + part.triangle_count as usize] {
            // Recast lifts these by one step to draw them
            let corner = |i: u8| Vec3::from(fine.vertices[part.base_vertex_index as usize + usize::from(i)].to_array()) - Vec3::Y * cell_height;
            out.push(face.map(corner));
        }
    }
    Ok(out)
}

/// A place from above, in whole centimetres.
fn spot(at: Vec3) -> [i64; 2] {
    [(at.x * PARTS).round() as i64, (at.z * PARTS).round() as i64]
}

/// Twice the surface from above. Areas that face up have
/// more than 0. It is exact.
fn turn(corners: &[Vec3], [a, b, c]: [usize; 3]) -> i64 {
    let [a, b, c] = [a, b, c].map(|corner| spot(corners[corner]));
    (b[1] - a[1]) * (c[0] - a[0]) - (b[0] - a[0]) * (c[1] - a[1])
}

/// Give loose triangles corners that they share.
fn weld(loose: &[Face], same_floor: f32) -> Floors {
    let mut all: Vec<([i64; 2], f32, usize)> = loose.iter().flatten().enumerate().map(|(i, at)| (spot(*at), at.y, i)).collect();
    all.par_sort_unstable_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
    let mut corners = Vec::new();
    let mut numbers = vec![0; all.len()];
    for same in all.chunk_by(|a, b| a.0 == b.0 && b.1 - a.1 < same_floor) {
        let height = same.iter().map(|corner| corner.1).sum::<f32>() / same.len() as f32;
        same.iter().for_each(|corner| numbers[corner.2] = corners.len());
        let [x, z] = same[0].0;
        corners.push(Vec3::new(x as f32 / PARTS, height, z as f32 / PARTS));
    }
    let mut faces = Vec::with_capacity(loose.len());
    for &[a, b, c] in numbers.as_chunks().0 {
        match turn(&corners, [a, b, c]) {
            0 => {}
            up if up > 0 => faces.push([a, b, c]),
            _ => faces.push([a, c, b]),
        }
    }
    Floors { corners, faces }
}

fn sides<const N: usize>(face: &[usize; N]) -> [Side; N] {
    std::array::from_fn(|i| (face[i], face[(i + 1) % N]))
}

/// Split a triangle at the corners that lie on its sides.
fn split(face: [usize; 3], on: &HashMap<Side, Vec<usize>>, out: &mut Vec<[usize; 3]>) {
    for i in 0..3 {
        let [a, b, c] = [face[i], face[(i + 1) % 3], face[(i + 2) % 3]];
        let Some(between) = on.get(&(a, b)) else { continue };
        let line: Vec<usize> = [a].iter().chain(between).chain([&b]).copied().collect();
        line.windows(2).for_each(|pair| split([pair[0], pair[1], c], on, out));
        return;
    }
    out.push(face);
}

/// Tiles have corners on their common side that the other
/// one lacks. Give every side all corners that lie on it.
fn stitch(floors: &mut Floors, same_floor: f32) {
    let corners = &floors.corners;
    let known: HashSet<Side> = floors.faces.iter().flat_map(sides).collect();
    let open: Vec<Side> = known.iter().filter(|(a, b)| !known.contains(&(*b, *a))).copied().collect();
    let place = |metres: f32| (metres / BOX).floor() as i32;
    let mut boxes: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    for corner in open.iter().map(|side| side.0).collect::<HashSet<_>>() {
        let at = corners[corner];
        boxes.entry((place(at.x), place(at.z))).or_default().push(corner);
    }
    let on: HashMap<Side, Vec<usize>> = open.par_iter().filter_map(|&(a, b)| {
        let (from, way) = (corners[a], corners[b] - corners[a]);
        let length = way.with_y(0.0).length();
        let (low, high) = (from.min(corners[b]) - OFF_SIDE, from.max(corners[b]) + OFF_SIDE);
        let columns = place(low.x)..=place(high.x);
        let near = columns.flat_map(|x| (place(low.z)..=place(high.z)).map(move |z| (x, z)));
        let mut found: Vec<(f32, usize)> = near.filter_map(|at| boxes.get(&at)).flatten().filter_map(|&corner| {
            let to = corners[corner] - from;
            let along = (to.x * way.x + to.z * way.z) / (length * length);
            let beside = (to.x * way.z - to.z * way.x).abs() / length;
            let above = (to.y - along * way.y).abs();
            let is_between = along * length > OFF_SIDE && (1.0 - along) * length > OFF_SIDE;
            (corner != a && corner != b && is_between && beside < OFF_SIDE && above < same_floor).then_some((along, corner))
        }).collect();
        found.sort_by(|a, b| a.0.total_cmp(&b.0));
        (!found.is_empty()).then(|| ((a, b), found.into_iter().map(|corner| corner.1).collect()))
    }).collect();
    let mut faces = Vec::with_capacity(floors.faces.len());
    floors.faces.iter().for_each(|face| split(*face, &on, &mut faces));
    faces.retain(|face| turn(corners, *face) > 0);
    floors.faces = faces;
}

fn sides_of(ring: &[usize]) -> impl Iterator<Item = Side> + '_ {
    (0..ring.len()).map(|i| (ring[i], ring[(i + 1) % ring.len()]))
}

fn starting_at(ring: &[usize], corner: usize) -> Vec<usize> {
    let first = ring.iter().position(|known| *known == corner).unwrap_or(0);
    [&ring[first..], &ring[..first]].concat()
}

/// Two areas as one, when that is flat and convex.
fn joined(corners: &[Vec3], one: &[usize], other: &[usize], (a, b): Side, widest: f32) -> Option<Vec<usize>> {
    let (one, other) = (starting_at(one, b), starting_at(other, a));
    let mut ring = one;
    ring.extend(&other[1..other.len() - 1]);
    // they may share the sides beside this one too
    while let Some(tip) = (0..ring.len()).find(|&i| ring.len() > 2 && ring[i] == ring[(i + 2) % ring.len()]) {
        let (next, back) = ((tip + 1) % ring.len(), (tip + 2) % ring.len());
        ring.remove(next.max(back));
        ring.remove(next.min(back));
    }
    let count = ring.len();
    if !(3..=MOST_SIDES).contains(&count) || ring.iter().collect::<HashSet<_>>().len() != count {
        return None;
    }
    if (0..count).any(|i| turn(corners, [ring[i], ring[(i + 1) % count], ring[(i + 2) % count]]) < 0) {
        return None;
    }
    let at = |i: usize| corners[ring[i]];
    let normal = (1..count - 1).map(|i| (at(i) - at(0)).cross(at(i + 1) - at(0))).sum::<Vec3>().normalize_or_zero();
    let middle = (0..count).map(at).sum::<Vec3>() / count as f32;
    let is_fine = |i: usize| (at(i) - middle).dot(normal).abs() <= OFF_PLANE && at(i).distance(middle) <= widest / 2.0;
    (normal.y > 0.0 && (0..count).all(is_fine)).then_some(ring)
}

/// Make flat areas of triangles, as large as they can be.
fn merge(floors: &Floors, widest: f32) -> Vec<Vec<usize>> {
    let corners = &floors.corners;
    let mut rings: Vec<Vec<usize>> = floors.faces.iter().map(|face| face.to_vec()).collect();
    let mut owners: HashMap<Side, usize> = HashMap::new();
    for (number, ring) in rings.iter().enumerate() {
        sides_of(ring).for_each(|side| { owners.entry(side).or_insert(number); });
    }
    let mut shared: Vec<(f32, Side)> = owners.keys().filter(|(a, b)| a < b && owners.contains_key(&(*b, *a))).map(|&(a, b)| (corners[a].distance(corners[b]), (a, b))).collect();
    shared.par_sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    for (_, (a, b)) in shared {
        let (Some(&one), Some(&other)) = (owners.get(&(a, b)), owners.get(&(b, a))) else { continue };
        if one == other {
            continue;
        }
        let Some(ring) = joined(corners, &rings[one], &rings[other], (a, b), widest) else { continue };
        for number in [one, other] {
            for side in sides_of(&std::mem::take(&mut rings[number])) {
                if owners.get(&side) == Some(&number) {
                    owners.remove(&side);
                }
            }
        }
        sides_of(&ring).for_each(|side| { owners.insert(side, one); });
        rings[one] = ring;
    }
    rings.retain(|ring| !ring.is_empty());
    straighten(corners, &mut rings);
    part_twins(corners, &mut rings);
    rings
}

/// Drop corners in the middle of a straight side, where
/// the area behind it can do without them too.
fn straighten(corners: &[Vec3], rings: &mut [Vec<usize>]) {
    let mut users = vec![Vec::new(); corners.len()];
    for (number, ring) in rings.iter().enumerate() {
        ring.iter().for_each(|&corner| users[corner].push(number));
    }
    for (corner, users) in users.iter().enumerate() {
        let ends = |&user: &usize| {
            let ring = &rings[user];
            let i = ring.iter().position(|known| *known == corner)?;
            let (before, after) = (ring[(i + ring.len() - 1) % ring.len()], ring[(i + 1) % ring.len()]);
            let way = corners[after] - corners[before];
            let to = corners[corner] - corners[before];
            let is_straight = turn(corners, [before, corner, after]) == 0 && (to - to.project_onto(way)).length() <= OFF_PLANE;
            (ring.len() > 3 && is_straight).then_some((before, after))
        };
        let is_free = match users.iter().map(ends).collect::<Option<Vec<_>>>().as_deref() {
            Some([_]) => true,
            Some([one, other]) => *one == (other.1, other.0),
            _ => false,
        };
        if is_free {
            users.iter().for_each(|&user| rings[user].retain(|known| *known != corner));
        }
    }
}

/// What is behind each side of every ring.
fn beside(rings: &[Vec<usize>]) -> Vec<Vec<Option<usize>>> {
    let mut owners: HashMap<Side, usize> = HashMap::new();
    for (number, ring) in rings.iter().enumerate() {
        sides_of(ring).for_each(|side| { owners.entry(side).or_insert(number); });
    }
    // only where both know each other by the same side
    let behind = |number: usize, (a, b): Side| owners.get(&(b, a)).copied().filter(|other| *other != number && owners.get(&(a, b)) == Some(&number));
    rings.iter().enumerate().map(|(number, ring)| sides_of(ring).map(|side| behind(number, side)).collect()).collect()
}

/// Cut a ring in two, with these sides in different parts.
fn cut(corners: &[Vec3], ring: &[usize], one: usize, other: usize) -> Option<[Vec<usize>; 2]> {
    let count = ring.len();
    let part = |from: usize, to: usize| -> Vec<usize> {
        let steps = (to + count - from) % count;
        (0..=steps).map(|step| ring[(from + step) % count]).collect()
    };
    let size = |part: &[usize]| (1..part.len().max(2) - 1).map(|i| turn(corners, [part[0], part[i], part[i + 1]])).sum::<i64>();
    let ways = (one + 1..=other).flat_map(|p| (other + 1..=one + count).map(move |q| (p, q % count)));
    let cuts = ways.map(|(p, q)| [part(p, q), part(q, p)]);
    let best = cuts.max_by_key(|[a, b]| size(a).min(size(b)))?;
    best.iter().all(|part| size(part) > 0).then_some(best)
}

/// The game walks around corners by the one side that two
/// areas share. With a second one it never comes to an end.
fn part_twins(corners: &[Vec3], rings: &mut Vec<Vec<usize>>) {
    loop {
        let beside = beside(rings);
        let twice = |number: usize, other: usize| {
            let mut shared = (0..rings[number].len()).filter(|&i| beside[number][i] == Some(other));
            Some((shared.next()?, shared.next()?))
        };
        let mut cuts: BTreeMap<usize, [Vec<usize>; 2]> = BTreeMap::new();
        for (number, behind) in beside.iter().enumerate() {
            for &other in behind.iter().flatten().filter(|other| **other > number) {
                if twice(number, other).is_none() || cuts.contains_key(&number) || cuts.contains_key(&other) {
                    continue;
                }
                let found = [(number, other), (other, number)].into_iter().find_map(|(a, b)| {
                    let (one, two) = twice(a, b)?;
                    Some((a, cut(corners, &rings[a], one, two)?))
                });
                cuts.extend(found);
            }
        }
        if cuts.is_empty() {
            return;
        }
        for (number, [one, other]) in cuts {
            rings[number] = one;
            rings.push(other);
        }
    }
}

fn to_areas(corners: &[Vec3], rings: &[Vec<usize>]) -> Vec<Area> {
    rings.iter().zip(beside(rings)).map(|(ring, beside)| Area { corners: ring.iter().map(|&corner| corners[corner]).collect(), beside }).collect()
}

/// How high an area is at a place, if it is there.
fn height_in(area: &Area, at: Vec3) -> Option<f32> {
    let count = area.corners.len();
    let is_inside = (0..count).all(|i| {
        let (from, to) = (area.corners[i], area.corners[(i + 1) % count]);
        (to.z - from.z) * (at.x - from.x) - (to.x - from.x) * (at.z - from.z) >= 0.0
    });
    let first = area.corners[0];
    let normal = area.corners[1..].windows(2).map(|pair| (pair[0] - first).cross(pair[1] - first)).sum::<Vec3>();
    let to = at - first;
    (is_inside && normal.y > 0.0).then(|| first.y - (to.x * normal.x + to.z * normal.z) / normal.y)
}

fn surface(area: &Area) -> f32 {
    let first = area.corners[0];
    area.corners[1..].windows(2).map(|pair| (pair[0] - first).cross(pair[1] - first).y / 2.0).sum()
}

/// The island that somebody at a place is on. In a vehicle
/// it is the largest one near, as it may stop on the road.
fn island_at(walker: &Walker, areas: &[Area], islands: &[usize], sizes: &[f32], at: Vec3) -> Option<usize> {
    let off = |area: &Area| height_in(area, at).map(|height| (height - at.y).abs());
    let below = (0..areas.len()).filter_map(|i| Some((off(&areas[i])?, i))).filter(|(off, _)| *off <= NEAR_BELOW);
    let largest = || {
        let is_near = |area: &Area| area.corners.iter().any(|corner| corner.distance(at) <= walker.near);
        (0..areas.len()).filter(|&i| is_near(&areas[i])).map(|i| islands[i]).max_by(|a, b| sizes[*a].total_cmp(&sizes[*b]))
    };
    if walker.kind.layer != SOLDIER.layer {
        return largest();
    }
    below.min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, i)| islands[i]).or_else(largest)
}

/// Number the areas by what one can get to from each, and
/// back again.
fn islands(areas: &[Area], leaps: &[Leap]) -> Vec<usize> {
    let mut over = vec![Vec::new(); areas.len()];
    for leap in leaps.iter().filter(|leap| leap.both_ways) {
        over[leap.from.area].push(leap.to.area);
        over[leap.to.area].push(leap.from.area);
    }
    let mut out = vec![usize::MAX; areas.len()];
    for first in 0..areas.len() {
        let mut waiting = vec![first];
        while let Some(number) = waiting.pop() {
            if out[number] == usize::MAX {
                out[number] = first;
                waiting.extend(areas[number].beside.iter().flatten().chain(&over[number]));
            }
        }
    }
    out
}

/// Keep what somebody can get to from `starts`. Nobody can
/// drop to where there is no way back from.
fn keep_reached(walker: &Walker, areas: Vec<Area>, leaps: Vec<Leap>, starts: &[Vec3]) -> Paths {
    let islands = islands(&areas, &leaps);
    let mut sizes = vec![0.0; areas.len()];
    areas.iter().zip(&islands).for_each(|(area, &island)| sizes[island] += surface(area));
    let found: Vec<Option<usize>> = starts.par_iter().map(|at| island_at(walker, &areas, &islands, &sizes, *at)).collect();
    let main = found.first().copied().flatten();
    let cut_off = starts.iter().zip(&found).filter(|(_, island)| island.is_none() || **island != main).map(|(at, _)| *at).collect();
    let kept: HashSet<usize> = found.into_iter().flatten().collect();
    let mut numbers = vec![None; areas.len()];
    let used = (0..areas.len()).filter(|&i| kept.contains(&islands[i]));
    used.enumerate().for_each(|(new, old)| numbers[old] = Some(new));
    let areas = areas.into_iter().zip(&numbers).filter(|(_, new)| new.is_some()).map(|(area, _)| Area {
        beside: area.beside.iter().map(|beside| beside.and_then(|old| numbers[old])).collect(),
        corners: area.corners,
    }).collect();
    let moved = |at: Landing| Some(Landing { area: numbers[at.area]?, ..at });
    let leaps = leaps.into_iter().filter_map(|leap| Some(Leap { from: moved(leap.from)?, to: moved(leap.to)?, ..leap })).collect();
    Paths { areas, leaps, cut_off }
}

fn is_under(sea: &Sea, at: Vec3) -> bool {
    let is_dry = sea.dry.is_some_and(|[west, south, east, north]| (west..=east).contains(&at.x) && (south..=north).contains(&at.z));
    !is_dry && at.y < sea.level - WADING
}

/// `starts` are where somebody will be, the first one is
/// where all others should have a way to.
pub fn make(walker: &Walker, solid: &[Face], sea: Option<&Sea>, starts: &[Vec3]) -> Result<Paths> {
    let with_water;
    let solid = match sea {
        // water is as good as land to aircraft
        Some(sea) if walker.flies() => {
            let corner = |x: f32, z: f32| Vec3::new(x * REACH, sea.level, z * REACH);
            let [a, b, c, d] = [corner(-1.0, -1.0), corner(1.0, -1.0), corner(1.0, 1.0), corner(-1.0, 1.0)];
            with_water = [solid, &[[a, c, b], [a, d, c]]].concat();
            &with_water
        }
        _ => solid,
    };
    let mut tiles: Vec<_> = in_tiles(solid, walker.tile(), f32::from(walker.border()) * walker.cell()).into_iter().collect();
    tiles.sort_unstable_by_key(|(tile, _)| *tile);
    let loose = tiles.par_iter().map(|(tile, faces)| floors_of(walker, *tile, faces, sea)).collect::<Result<Vec<_>>>()?;
    let mut floors = weld(&loose.concat(), walker.same_floor());
    stitch(&mut floors, walker.same_floor());
    let areas = to_areas(&floors.corners, &merge(&floors, walker.widest));

    let size = walker.reach().max(SOLID_BOX);
    let boxes = in_tiles(solid, size, walker.reach());
    let place = |metres: f32| (metres / size).floor() as i32;
    let around = |at: Vec3| boxes.get(&(place(at.x), place(at.z))).map_or([].as_slice(), Vec::as_slice);
    let leaps = leaps::find(&walker.leaper, &areas, &around);
    Ok(keep_reached(walker, areas, leaps, starts))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slab(low: [f32; 2], high: [f32; 2], heights: [f32; 2]) -> [Face; 2] {
        let corner = |x: f32, z: f32, height: f32| Vec3::new(x, height, z);
        let [a, b] = [corner(low[0], low[1], heights[0]), corner(high[0], low[1], heights[1])];
        let [c, d] = [corner(high[0], high[1], heights[1]), corner(low[0], high[1], heights[0])];
        [[a, c, b], [a, d, c]]
    }

    /// A box without a bottom, from above and its four sides.
    fn block(low: [f32; 2], high: [f32; 2], bottom: f32, top: f32) -> Vec<Face> {
        let corner = |x: f32, z: f32, height: f32| Vec3::new(x, height, z);
        let around = [[low[0], low[1]], [high[0], low[1]], [high[0], high[1]], [low[0], high[1]]];
        let walls = (0..4).flat_map(|i| {
            let ([a, b], [c, d]) = (around[i], around[(i + 1) % 4]);
            let [one, two, three, four] = [corner(a, b, bottom), corner(c, d, bottom), corner(c, d, top), corner(a, b, top)];
            [[one, two, three], [one, three, four]]
        });
        walls.chain(slab(low, high, [top, top])).collect()
    }

    const FOOT: &Walker = &WALKERS[0];

    /// Two floors with a wall or a ledge between them.
    fn two_floors(heights: [f32; 2], wall: Option<f32>) -> Paths {
        let [one, other] = heights;
        let mut solid = slab([-30.0, -10.0], [0.0, 10.0], [one, one]).to_vec();
        solid.extend(block([0.0, -10.0], [30.0, 10.0], one.min(other) - 1.0, other));
        if let Some(top) = wall {
            solid.extend(block([-0.3, -10.0], [0.0, 10.0], one - 1.0, top));
        }
        let paths = make(FOOT, &solid, None, &[Vec3::new(-20.0, one, 0.0), Vec3::new(20.0, other, 0.0)]).unwrap();
        check(&paths.areas);
        paths
    }

    #[test]
    fn soldiers_vault_low_walls_and_climb_ledges() {
        let wall = two_floors([20.0, 20.0], Some(21.0));
        assert!(wall.cut_off.is_empty(), "a wall of 1 m is vaulted");
        assert!(wall.leaps.iter().all(|leap| leap.both_ways && leap.sort == 0));
        let ledge = two_floors([20.0, 21.5], None);
        assert!(ledge.cut_off.is_empty(), "a ledge of 1.5 m is climbed");
        assert!(ledge.leaps.iter().all(|leap| leap.both_ways && leap.sort == 1));
        let high = ledge.areas[ledge.leaps[0].from.area].corners[0].y;
        assert!((high - 21.5).abs() < 0.11, "a leap starts at the top, and not at {high}");
    }

    #[test]
    fn soldiers_do_not_pass_high_walls_or_climb_up_houses() {
        let wall = two_floors([20.0, 20.0], Some(23.0));
        assert_eq!((wall.cut_off.len(), wall.leaps.len()), (1, 0), "a wall of 3 m");
        // both floors have somebody, who can jump down
        let roof = two_floors([20.0, 23.0], None);
        assert_eq!(roof.cut_off.len(), 1, "a roof of 3 m has no way up");
        assert!(!roof.leaps.is_empty() && roof.leaps.iter().all(|leap| !leap.both_ways && leap.sort == 2));
    }

    /// Two areas that froze a server: the corner amid their
    /// common side is off the line by a millimetre.
    #[test]
    fn two_areas_share_one_side_at_most() {
        let corners = [
            (-480.0, 261.0, -408.0), (-560.0, 274.0, -400.0), (-533.33, 266.0, -400.0),
            (-506.67, 258.0, -400.0), (-496.0, 263.0, -376.0),
        ].map(|(x, y, z)| Vec3::new(x, y, z));
        let mut rings = vec![vec![0, 1, 2, 3], vec![4, 3, 2, 1]];
        let whole: i64 = rings.iter().map(|ring| turn(&corners, [ring[0], ring[1], ring[2]]) + turn(&corners, [ring[0], ring[2], ring[3]])).sum();
        part_twins(&corners, &mut rings);
        for (number, behind) in beside(&rings).iter().enumerate() {
            let others: Vec<usize> = behind.iter().flatten().copied().collect();
            assert_eq!(others.len(), others.iter().collect::<HashSet<_>>().len(), "area {number} has a twin");
        }
        let parts = rings.iter().flat_map(|ring| (1..ring.len() - 1).map(|i| turn(&corners, [ring[0], ring[i], ring[i + 1]])));
        assert_eq!(parts.map(|part| { assert!(part >= 0); part }).sum::<i64>(), whole, "all of the floor is still there");
    }

    #[test]
    fn aircraft_cross_the_sea_and_go_up_to_wide_roofs() {
        let islands = |x: f32| block([x - 100.0, -100.0], [x + 100.0, 100.0], 0.0, 20.0);
        let mut solid = [islands(-400.0), islands(400.0)].concat();
        solid.extend(block([350.0, -50.0], [450.0, 50.0], 20.0, 70.0));
        // the ground of the sea, as wide as the world
        solid.extend(slab([-REACH, -REACH], [REACH, REACH], [0.0, 0.0]));
        let sea = Sea { level: 15.0, dry: None };
        let starts = [Vec3::new(-400.0, 20.0, 0.0), Vec3::new(330.0, 20.0, 0.0)];
        let paths = make(&WALKERS[3], &solid, Some(&sea), &starts).unwrap();
        check(&paths.areas);
        assert!(paths.cut_off.is_empty(), "there is a way over the sea");
        let lowest = paths.areas.iter().flat_map(|area| &area.corners).map(|corner| corner.y).fold(f32::MAX, f32::min);
        assert!(lowest >= sea.level - WADING, "nobody flies at {lowest}, under the sea");
        let roof = Vec3::new(400.0, 70.0, 0.0);
        assert!(paths.areas.iter().any(|area| height_in(area, roof).is_some_and(|height| (height - roof.y).abs() < 2.0)), "the roof is one of their places");
        assert!(!paths.leaps.is_empty() && paths.leaps.iter().all(|leap| leap.both_ways));
    }

    #[test]
    fn vehicles_need_more_room_than_soldiers() {
        let mut street = slab([-40.0, -20.0], [40.0, 20.0], [20.0, 20.0]).to_vec();
        // a gate of 4 m, and one of 7 m
        for (low, high) in [(-20.0, -7.0), (-3.0, 4.0), (11.0, 20.0)] {
            street.extend(block([-0.5, low], [0.5, high], 19.0, 26.0));
        }
        let starts = [Vec3::new(-30.0, 20.0, 0.0), Vec3::new(30.0, 20.0, 0.0)];
        let through = WALKERS.iter().filter(|walker| !walker.flies()).map(|walker| {
            let paths = make(walker, &street, None, &starts).unwrap();
            check(&paths.areas);
            let in_gate = |low: f32, high: f32| paths.areas.iter().any(|area| (0..8).any(|i| height_in(area, Vec3::new(0.0, 20.0, low + (high - low) * (i as f32 + 0.5) / 8.0)).is_some()));
            [in_gate(-7.0, -3.0), in_gate(4.0, 11.0)]
        }).collect::<Vec<_>>();
        assert_eq!(through, [[true, true], [false, true], [false, false]]);
    }

    /// Neighbours have to share both corners of a side.
    fn check(areas: &[Area]) {
        for (number, area) in areas.iter().enumerate() {
            assert!(surface(area) > 0.0, "an area faces up");
            for (i, beside) in area.beside.iter().enumerate() {
                let Some(beside) = beside else { continue };
                let other = &areas[*beside];
                let ends = (area.corners[i], area.corners[(i + 1) % area.corners.len()]);
                let is_back = (0..other.corners.len()).any(|j| other.beside[j] == Some(number) && (other.corners[(j + 1) % other.corners.len()], other.corners[j]) == ends);
                assert!(is_back, "area {number} is not known by its neighbour {beside}");
            }
        }
    }

    #[test]
    fn a_floor_of_many_tiles_is_one_place_to_walk() {
        let floor = slab([-150.0, -90.0], [170.0, 100.0], [20.0, 20.0]);
        let starts = [Vec3::new(-140.0, 20.0, -80.0), Vec3::new(160.0, 20.0, 90.0)];
        let paths = make(FOOT, &floor, None, &starts).unwrap();
        check(&paths.areas);
        assert!(paths.cut_off.is_empty(), "{:?}", paths.cut_off);
        let whole: f32 = paths.areas.iter().map(surface).sum();
        assert!((59_000.0..60_800.0).contains(&whole), "{whole} of 60800 square metres");
    }

    #[test]
    fn bots_walk_up_ramps_and_not_up_walls() {
        let low = slab([-60.0, -20.0], [0.0, 20.0], [20.0, 20.0]);
        let ramp = slab([0.0, -5.0], [20.0, 5.0], [20.0, 28.0]);
        let high = slab([20.0, -20.0], [80.0, 20.0], [28.0, 28.0]);
        let starts = [Vec3::new(-50.0, 20.0, 0.0), Vec3::new(70.0, 28.0, 0.0)];
        let with_ramp = make(FOOT, &[low, ramp, high].concat(), None, &starts).unwrap();
        check(&with_ramp.areas);
        assert!(with_ramp.cut_off.is_empty());
        let without = make(FOOT, &[low, high].concat(), None, &starts).unwrap();
        assert_eq!(without.cut_off, [starts[1]]);
    }

    #[test]
    fn nobody_walks_on_the_ground_of_the_sea() {
        let land = slab([-40.0, -20.0], [0.0, 20.0], [20.0, 20.0]);
        let shore = slab([0.0, -20.0], [40.0, 20.0], [20.0, 0.0]);
        let sea = Sea { level: 15.0, dry: None };
        let paths = make(FOOT, &[land, shore].concat(), Some(&sea), &[Vec3::new(-20.0, 20.0, 0.0)]).unwrap();
        check(&paths.areas);
        let lowest = paths.areas.iter().flat_map(|area| &area.corners).map(|corner| corner.y).fold(f32::MAX, f32::min);
        assert!((10.0..14.5).contains(&lowest), "{lowest}");
    }
}
