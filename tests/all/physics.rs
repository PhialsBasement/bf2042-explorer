//! Checks for reading and writing collision.
use crate::store;
use bf2042_explorer::{boxes::{self, Bounds}, physics::{self, Physics, Solid}, store::Store};
use glam::Vec3;
use rayon::prelude::*;

const KIND: &str = "physics";
/// Everything solid that stands on Exposure.
const EXPOSURE: &str = "season01/game/levels/mp_ridge/world/staticmodelgroup.physics";
/// The trees store boxes in steps of a thousandth, over a few kilometres.
const TREE_SLACK: f32 = 0.5; // metres

fn exposure(store: &Store) -> Physics {
    let file = store.find(EXPOSURE, KIND).expect("Exposure should have collision");
    Physics::parse(&store.read(&store.index.entries[file]).unwrap()).unwrap()
}

/// A box 2 metres wide, as 12 triangles.
fn crate_at(place: Vec3) -> (Vec<Vec3>, Vec<[u32; 3]>) {
    let sign = |i: u32, bit: u32| if i >> bit & 1 == 1 { 1.0 } else { -1.0 };
    let points = (0..8).map(|i| place + Vec3::new(sign(i, 0), sign(i, 1), sign(i, 2))).collect();
    let sides = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
    (points, sides.iter().flat_map(|&[a, b, c, d]| [[a, b, c], [a, c, d]]).collect())
}

/// A bumpy square of ground with this many squares along each side.
fn ground(side: u32) -> (Vec<Vec3>, Vec<[u32; 3]>) {
    let height = |x: u32, z: u32| ((x * 7 + z * 13) % 5) as f32;
    let points = (0..=side).flat_map(|z| (0..=side).map(move |x| Vec3::new(x as f32, height(x, z), z as f32))).collect();
    let row = side + 1;
    let squares = (0..side).flat_map(|z| (0..side).map(move |x| z * row + x));
    (points, squares.flat_map(|i| [[i, i + row, i + 1], [i + 1, i + row, i + row + 1]]).collect())
}

#[test]
fn files_without_compounds_are_written_back_the_same_to_the_byte() {
    let Some(store) = store() else { return };
    let one_in = 20; // files, which keeps this check to a second
    let files: Vec<_> = store.index.entries.iter().filter(|e| store.kind(e) == KIND).step_by(one_in).collect();
    let results: Vec<(&str, Option<bool>)> = files
        .par_iter()
        .map(|entry| {
            let raw = store.read(entry).unwrap();
            let file = Physics::parse(&raw).unwrap_or_else(|e| panic!("{}: {e}", entry.path));
            (entry.path.as_str(), file.to_bytes().ok().map(|new| new == raw))
        })
        .collect();
    let same = results.iter().filter(|r| r.1 == Some(true)).count();
    let compounds = results.iter().filter(|r| r.1.is_none()).count();
    let different: Vec<_> = results.iter().filter(|r| r.1 == Some(false)).map(|r| r.0).collect();
    println!("{same} the same, {compounds} with compounds");
    assert!(same > 400);
    assert!(different.is_empty(), "{} differ, such as {:?}", different.len(), &different[..different.len().min(5)]);
}

#[test]
fn the_games_own_trees_hold_the_games_own_shapes() {
    let Some(store) = store() else { return };
    let file = exposure(store);
    assert!(file.shape_count() > 1000);
    assert_eq!(file.misplaced(TREE_SLACK).unwrap(), 0);
}

#[test]
fn a_new_crate_is_in_the_file_and_in_its_tree() {
    let Some(store) = store() else { return };
    let mut file = exposure(store);
    let (before, place) = (file.shape_count(), Vec3::new(12.0, 90.0, -34.0));
    let (points, triangles) = crate_at(place);
    let surface = physics::STOPS_ALL;
    let part = file.add(&[Solid::divide(&points, &triangles, surface).unwrap()], 0x80).unwrap();

    let file = Physics::parse(&file.to_bytes().unwrap()).unwrap();
    assert_eq!(file.shape_count(), before + 1);
    let shape = (0..file.shape_count()).find(|&i| file.part(i).unwrap() == part).unwrap();
    let bounds = file.shape_bounds(shape).unwrap();
    assert!((bounds.low - (place - 1.0)).length() < 0.001 && (bounds.high - (place + 1.0)).length() < 0.001);
    assert_eq!(file.surface(shape).unwrap(), surface);
    assert_eq!(file.misplaced(TREE_SLACK).unwrap(), 0);
}

#[test]
fn a_tree_holds_everything_for_any_number_of_things() {
    for count in [1, 2, 3, 4, 5, 6, 7, 8, 9, 31, 32, 33, 1000] {
        let spot = |i: usize| Vec3::new((i * 37 % 101) as f32, (i * 53 % 17) as f32, (i * 71 % 89) as f32);
        let all: Vec<Bounds> = (0..count).map(|i| Bounds { low: spot(i), high: spot(i) + 1.0 }).collect();
        let order = boxes::order(&all);
        let mut seen = order.clone();
        seen.sort();
        assert_eq!(seen, (0..count).collect::<Vec<_>>(), "each thing once, of {count}");
        let sorted: Vec<Bounds> = order.iter().map(|&i| all[i]).collect();
        let (whole, nodes) = boxes::build(&sorted);
        let leaves = boxes::leaves(whole, &nodes).unwrap();
        let rounding = 0.001;
        assert!(leaves.iter().zip(&sorted).all(|(leaf, thing)| leaf.holds(thing, rounding)), "{count} things");
    }
}

#[test]
fn ground_too_large_for_one_mesh_is_divided() {
    let side = 200; // squares, which makes 80,000 triangles
    let most_in_one = 21_845; // triangles, as corners are numbered in 16 bits
    let (points, triangles) = ground(side);
    let solids = Solid::divide(&points, &triangles, physics::STOPS_BULLETS).unwrap();
    assert!(solids.len() >= triangles.len().div_ceil(most_in_one));
}

#[test]
fn bad_input_is_an_error() {
    assert!(Physics::parse(&[]).is_err());
    assert!(Physics::parse(&[0xff; 64]).is_err());
    assert!(Solid::divide(&[Vec3::ZERO], &[[0, 1, 2]], physics::STOPS_ALL).is_err());
    assert!(Solid::divide(&[Vec3::NAN; 3], &[[0, 1, 2]], physics::STOPS_ALL).is_err());
}

#[test]
fn edges_are_as_sharp_as_the_game_says() {
    let Some(store) = store() else { return };
    let file = exposure(store);
    let (mut edges, mut wrong) = (0, 0);
    let rounding = 0.01;
    for shape in 0..file.shape_count() {
        let Some((points, faces, real)) = file.edges_of(shape).unwrap() else { continue };
        let ours = physics::edges(&points, &faces);
        edges += real.len();
        wrong += ours.iter().zip(&real).filter(|(a, b)| (*a - *b).abs() > rounding).count();
    }
    println!("{wrong} of {edges} edges differ");
    assert!(edges > 10_000);
    assert!(wrong * 100 < edges, "at most one in a hundred, for faces without an area");
}

#[test]
fn a_new_solid_has_edges_like_everything_that_stops_soldiers() {
    let Some(store) = store() else { return };
    let mut file = exposure(store);
    let (points, triangles) = crate_at(Vec3::ZERO);
    let part = file.add(&[Solid::divide(&points, &triangles, physics::STOPS_ALL).unwrap()], 0x80).unwrap();
    let shape = (0..file.shape_count()).find(|&i| file.part(i).unwrap() == part).unwrap();
    let (_, _, sharp) = file.edges_of(shape).unwrap().expect("it should have edges");
    let right_angle = std::f32::consts::FRAC_1_SQRT_2; // the cosine of half of 90 degrees
    let count = |value: f32| sharp.iter().filter(|s| (*s - value).abs() < 0.001).count();
    // 12 edges between two sides, and 6 across a side, each seen twice
    assert_eq!((count(right_angle), count(1.0)), (24, 12));
}

#[test]
fn a_solid_made_from_loose_triangles_is_one_closed_surface() {
    let Some(store) = store() else { return };
    let mut file = exposure(store);
    let (points, triangles) = crate_at(Vec3::ZERO);
    // every triangle with corners of its own, as at the seams of a texture
    let loose: Vec<Vec3> = triangles.iter().flatten().map(|&i| points[i as usize]).collect();
    let apart: Vec<[u32; 3]> = (0..triangles.len() as u32).map(|i| [3 * i, 3 * i + 1, 3 * i + 2]).collect();
    let part = file.add(&[Solid::divide(&loose, &apart, physics::STOPS_ALL).unwrap()], 0x80).unwrap();
    let shape = (0..file.shape_count()).find(|&i| file.part(i).unwrap() == part).unwrap();
    let (points, faces, _) = file.edges_of(shape).unwrap().unwrap();
    assert_eq!(points.len(), 8, "a crate has eight corners");
    let sides: std::collections::HashSet<_> = faces.iter().flat_map(|f| [(f[0], f[1]), (f[1], f[2]), (f[2], f[0])]).collect();
    assert!(sides.iter().all(|&(a, b)| sides.contains(&(b, a))), "every edge must have a face on both sides");
}

#[test]
fn no_edge_of_a_solid_is_used_twice_the_same_way() {
    let Some(store) = store() else { return };
    let mut file = exposure(store);
    // three sheets that meet at one edge, two of them facing the same way
    let points = [Vec3::ZERO, Vec3::Y, Vec3::X, Vec3::Z, -Vec3::X];
    let sheets = [[0, 1, 2], [0, 1, 3], [1, 0, 4]];
    let part = file.add(&[Solid::divide(&points, &sheets, physics::STOPS_SOLDIERS).unwrap()], 0x80).unwrap();
    let shape = (0..file.shape_count()).find(|&i| file.part(i).unwrap() == part).unwrap();
    let (_, faces, _) = file.edges_of(shape).unwrap().unwrap();
    let sides: Vec<_> = faces.iter().flat_map(|f| [(f[0], f[1]), (f[1], f[2]), (f[2], f[0])]).collect();
    let different: std::collections::HashSet<_> = sides.iter().collect();
    assert_eq!((faces.len(), different.len()), (3, sides.len()), "all faces stay, and no edge repeats");
}

#[test]
fn a_shape_with_a_hollow_is_cut_into_pieces_that_leave_the_hollow_free() {
    // an L, 3 m long and high and 1 m thick, made of two crates
    let (mut points, mut triangles) = (Vec::new(), Vec::new());
    for (low, high) in [(Vec3::ZERO, Vec3::new(3.0, 1.0, 1.0)), (Vec3::ZERO, Vec3::new(1.0, 3.0, 1.0))] {
        let (corners, faces) = crate_at(Vec3::ZERO);
        let (from, to) = corners.iter().fold((Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(*p), b.max(*p)));
        let start = points.len() as u32;
        points.extend(corners.iter().map(|p| low + (*p - from) / (to - from) * (high - low)));
        triangles.extend(faces.iter().map(|f| f.map(|i| i + start)));
    }
    let hulls = physics::hulls(&points, &triangles).unwrap();
    let is_solid = |p: Vec3| hulls.iter().any(|hull| hull.distance(p) < 0.0);
    assert!(is_solid(Vec3::new(2.5, 0.5, 0.5)) && is_solid(Vec3::new(0.5, 2.5, 0.5)), "both arms are solid");
    assert!(!is_solid(Vec3::new(2.0, 2.0, 0.5)), "the space between them is free");
    assert!(hulls.iter().all(|hull| points.iter().chain(&hull.points).all(|p| p.is_finite())));
}
