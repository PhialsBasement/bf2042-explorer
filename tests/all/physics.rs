//! Checks for reading and writing collision.
use crate::store;
use bf2042_explorer::{boxes::{self, Bounds}, ebx::{Ebx, Value}, kinds, physics::{self, Hull, Physics, Solid, Surface}, solid_faces::{self, Faces}, store::Store, surface_kind::{grid_numbers, surface_kind, PLAIN}};
use glam::{Mat3, Quat, Vec3};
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

/// Solids of one plain material.
fn plain(points: &[Vec3], triangles: &[[u32; 3]], surface: Surface) -> Vec<Solid> {
    Solid::divide(points, triangles, &vec![PLAIN; triangles.len()], surface).unwrap()
}

/// Put solids in a level, unturned. Returns the number of their one shape.
fn add_one(file: &mut Physics, solids: &[Solid]) -> usize {
    let part = file.add_copies(solids, &[(Mat3::IDENTITY, Vec3::ZERO)]).unwrap();
    file.plant().unwrap();
    (0..file.shape_count()).find(|&i| file.part(i).unwrap() == part).unwrap()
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
    add_one(&mut file, &plain(&points, &triangles, surface));
    let new_part = (0..file.shape_count()).map(|i| file.part(i).unwrap()).max().unwrap();

    let file = Physics::parse(&file.to_bytes().unwrap()).unwrap();
    assert_eq!(file.shape_count(), before + 1);
    let shape = (0..file.shape_count()).find(|&i| file.part(i).unwrap() == new_part).unwrap();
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
    let solids = plain(&points, &triangles, physics::STOPS_BULLETS);
    assert!(solids.len() >= triangles.len().div_ceil(most_in_one));
}

#[test]
fn bad_input_is_an_error() {
    assert!(Physics::parse(&[]).is_err());
    assert!(Physics::parse(&[0xff; 64]).is_err());
    assert!(Solid::divide(&[Vec3::ZERO], &[[0, 1, 2]], &[PLAIN], physics::STOPS_ALL).is_err());
    assert!(Solid::divide(&[Vec3::NAN; 3], &[[0, 1, 2]], &[PLAIN], physics::STOPS_ALL).is_err());
}

#[test]
fn edges_are_as_sharp_as_the_game_says() {
    let Some(store) = store() else { return };
    let file = exposure(store);
    let (mut edges, mut wrong) = (0, 0);
    let rounding = 0.01;
    for shape in 0..file.shape_count() {
        let Some((points, faces, real)) = file.edges_of(shape).unwrap() else { continue };
        let ours = solid_faces::edges(&points, &faces);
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
    let shape = add_one(&mut file, &plain(&points, &triangles, physics::STOPS_ALL));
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
    let shape = add_one(&mut file, &plain(&loose, &apart, physics::STOPS_ALL));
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
    let shape = add_one(&mut file, &plain(&points, &sheets, physics::STOPS_SOLDIERS));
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

#[test]
fn a_shape_without_hollows_stays_in_one_piece() {
    let corner = |i: usize| Vec3::new([-5.0, 5.0][i & 1], [0.0, 4.0][i >> 1 & 1], [-2.0, 2.0][i >> 2]);
    let points: Vec<Vec3> = (0..8).map(corner).collect();
    let faces = [[0, 2, 1], [1, 2, 3], [4, 5, 6], [5, 7, 6], [0, 1, 4], [1, 5, 4], [2, 6, 3], [3, 6, 7], [0, 4, 2], [2, 4, 6], [1, 3, 5], [3, 7, 5]];
    assert_eq!(physics::hulls(&points, &faces).unwrap().len(), 1);
}

/// Flat as paper: soldiers would fall through a piece that is not closed.
#[test]
fn a_flat_piece_becomes_a_closed_one() {
    let points = [Vec3::ZERO, Vec3::X, Vec3::X + Vec3::Z, Vec3::Z];
    for hull in physics::hulls(&points, &[[0, 2, 1], [0, 3, 2]]).unwrap() {
        let middle = hull.points.iter().sum::<Vec3>() / hull.points.len() as f32;
        assert!(hull.distance(middle) < 0.0, "its middle is inside of all faces");
    }
}

#[test]
fn copies_share_one_mesh_and_each_has_its_own_part_turn_and_place() {
    let (points, triangles) = ground(4); // squares, so 4 x 4 m and up to 4 m high
    let solids = plain(&points, &triangles, physics::STOPS_ALL);
    let middle = Vec3::new(2.0, 2.0, 2.0);
    let places: Vec<(Mat3, Vec3)> = (0..100)
        .map(|i| (Mat3::from_quat(Quat::from_euler(glam::EulerRot::XYZ, i as f32, 0.3 * i as f32, 0.1)), Vec3::new(20.0 * i as f32, -5.0, 7.0)))
        .collect();
    let mut file = Physics::level();
    assert_eq!(file.add_copies(&solids, &places).unwrap(), 0, "the first part of an empty level");
    assert_eq!(file.add_copies(&solids, &places[..1]).unwrap(), 100, "parts go on counting");
    file.plant().unwrap();

    let file = Physics::parse(&file.to_bytes().unwrap()).unwrap();
    assert_eq!((file.mesh_count(), file.shape_count()), (2, 101), "one mesh for each object, one shape for each place");
    for shape in 0..file.shape_count() {
        let (turn, at) = places[file.part(shape).unwrap() as usize % 100];
        let bounds = file.shape_bounds(shape).unwrap();
        let right = Bounds::around(points.iter().map(|p| turn * *p + at));
        let rounding = 0.001; // metres
        assert!(bounds.holds(&right, rounding) && right.holds(&bounds, rounding), "the box of the turned points");
        assert!(bounds.holds(&Bounds::around([turn * middle + at]), rounding));
    }
    assert_eq!(file.misplaced(0.05).unwrap(), 0);
}

#[test]
fn a_mirrored_and_scaled_copy_is_where_it_should_be() {
    let (points, triangles) = crate_at(Vec3::new(5.0, 0.0, 0.0));
    let mirror_and_double = Mat3::from_diagonal(Vec3::new(-2.0, 2.0, 2.0));
    let mut file = Physics::level();
    file.add_copies(&plain(&points, &triangles, physics::STOPS_ALL), &[(mirror_and_double, Vec3::Y)]).unwrap();
    let bounds = file.shape_bounds(0).unwrap();
    assert!((bounds.low - Vec3::new(-12.0, -1.0, -2.0)).length() < 0.001 && (bounds.high - Vec3::new(-8.0, 3.0, 2.0)).length() < 0.001);
}

#[test]
fn places_that_bend_a_solid_and_unplanted_files_are_errors() {
    let (points, triangles) = crate_at(Vec3::ZERO);
    let solids = plain(&points, &triangles, physics::STOPS_ALL);
    let mut file = Physics::level();
    for turn in [Mat3::from_diagonal(Vec3::new(1.0, 2.0, 1.0)), Mat3::ZERO, Mat3::NAN] {
        assert!(file.add_copies(&solids, &[(turn, Vec3::ZERO)]).is_err());
    }
    assert!(file.add_copies(&solids, &[(Mat3::IDENTITY, Vec3::NAN)]).is_err());
    assert!(file.add_copies(&solids, &[]).is_err() && file.add_copies(&[], &[(Mat3::IDENTITY, Vec3::ZERO)]).is_err());
    let more_than_the_server_has_room_for = vec![(Mat3::IDENTITY, Vec3::ZERO); 300_001];
    assert!(file.add_copies(&solids, &more_than_the_server_has_room_for).is_err());
    assert_eq!((file.shape_count(), file.mesh_count()), (0, 0), "nothing of them stays");

    file.add_copies(&solids, &[(Mat3::IDENTITY, Vec3::ZERO)]).unwrap();
    assert!(file.to_bytes().is_err(), "its tree is not planted");
}

#[test]
fn every_material_of_a_surface_is_a_solid_of_its_own() {
    let (points, triangles) = crate_at(Vec3::ZERO);
    let (wood, metal) = (surface_kind("WOOD_FENCE").unwrap(), surface_kind("metal").unwrap());
    let half = triangles.len() / 2;
    let materials: Vec<u32> = (0..triangles.len()).map(|i| if i < half { wood } else { metal }).collect();
    let solids = Solid::divide(&points, &triangles, &materials, physics::STOPS_ALL).unwrap();
    let mut file = Physics::level();
    file.add_copies(&solids, &[(Mat3::IDENTITY, Vec3::ZERO)]).unwrap();
    let mut written: Vec<u32> = (0..file.shape_count()).map(|i| file.group_and_flags(i).unwrap().1).collect();
    written.sort();
    assert_eq!(written, [metal, wood]);
    assert!(Solid::divide(&points, &triangles, &materials[1..], physics::STOPS_ALL).is_err(), "one triangle has none");
}

fn area(faces: &Faces) -> f32 {
    faces.triangles.iter().map(|t| t.map(|i| faces.points[i as usize])).map(|[a, b, c]| (b - a).cross(c - a).length() / 2.0).sum()
}

#[test]
fn a_thin_face_goes_without_leaving_a_gap() {
    // a square of 4 x 4 m whose middle line is bent by a tenth of a millimetre
    let thin = 0.0001;
    let points = [Vec3::ZERO, Vec3::new(4.0, 0.0, 0.0), Vec3::new(4.0, 0.0, -4.0), Vec3::new(0.0, 0.0, -4.0), Vec3::new(2.0 + thin, 0.0, -2.0)];
    let triangles = [[0, 1, 4], [1, 2, 4], [2, 0, 4], [0, 2, 3]];
    let faces = Faces::tidy(&points, &triangles, &[1, 1, 1, 2]).unwrap();
    assert_eq!(faces.triangles.len(), 4, "the thin one and the one behind it became two wide ones");
    assert!((area(&faces) - 16.0).abs() < 0.001, "the whole square is still covered");
    let sides: Vec<(u32, u32)> = faces.triangles.iter().flat_map(|t| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])]).collect();
    let open = sides.iter().filter(|&&(a, b)| !sides.contains(&(b, a))).count();
    assert_eq!(open, 4, "only the square's own border is open");
}

#[test]
fn collapsed_and_doubled_faces_go_but_back_to_back_ones_stay() {
    let close = Vec3::new(0.0005, 0.0, 0.0); // half a millimetre from the first point
    let points = [Vec3::ZERO, Vec3::Z, Vec3::X, close];
    let triangles = [[0, 1, 2], [1, 2, 0], [2, 1, 0], [0, 1, 1], [0, 3, 1]];
    let faces = Faces::tidy(&points, &triangles, &[PLAIN; 5]).unwrap();
    assert_eq!(faces.triangles.len(), 2, "one to either side");
}

#[test]
fn surfaces_have_numbers_that_the_levels_material_grid_knows() {
    let Some(store) = store() else { return };
    let path = "season01/game/levels/mp_ridge/mp_ridge/materialgrid_win32"; // the one our maps carry
    let file = store.find(path, kinds::EBX).expect("Exposure has a material grid");
    let grid = Ebx::parse(&store.read(&store.index.entries[file]).unwrap()).unwrap().object(0);
    let (_, Value::List(rows)) = grid.fields.into_iter().find(|(name, _)| name == "MaterialIndexMap").unwrap() else { panic!("no list") };
    let unknown = Value::Int(0); // the row of the default surface
    for number in grid_numbers() {
        assert_ne!(rows[number as usize], unknown, "surface {number}");
    }
}

#[test]
fn the_citys_surface_names_are_understood() {
    let number = |name: &str| surface_kind(name).unwrap() >> 8;
    let (metal, concrete, glass, wood, stone, grass, asphalt, water, dirt, tiles, plastic) = (2, 4, 5, 8, 9, 11, 12, 13, 43, 156, 160);
    let names = [
        ("CONCRETE", concrete), ("asphalt", asphalt), ("TARMAC", asphalt), ("SHORT_GRASS", grass), ("SAND", dirt), ("CORRUGATED_IRON", metal),
        ("TREADPLATE_ON_WOOD", metal), ("HOLLOW_WOOD", wood), ("GLASS_BRICK", glass), ("HOLLOW_FIBREGLASS", plastic), ("water", water),
        ("ROOFTILE", tiles), ("BRICK_COBBLE", stone), ("RUMBLE_STRIP", concrete), ("DEFAULT", 0),
    ];
    for (name, right) in names {
        assert_eq!(number(name), right, "{name}");
    }
    assert!(surface_kind("cheese").is_err());
}

/// What is true of a level's collision, read straight from its bytes so that
/// our own reader cannot hide a mistake. Gives how often each rule is broken.
fn broken_rules(raw: &[u8]) -> Vec<(&'static str, usize)> {
    const HEADER_WORDS: usize = 14;
    const MESH_SIZE: usize = 64;
    const SHAPE_SIZE: usize = 72;
    const PARTS_AT: usize = 32; // in a mesh's row
    let word = |at: usize| u32::from_le_bytes(raw[at..at + 4].try_into().unwrap());
    let half = |at: usize| u16::from_le_bytes(raw[at..at + 2].try_into().unwrap()) as usize;
    let float = |at: usize| f32::from_bits(word(at));
    let vector = |at: usize| Vec3::new(float(at), float(at + 4), float(at + 8));
    let follow = |at: usize| at + word(at) as usize;
    let (bodies, shapes, tree_shapes, trees, meshes, compounds) = (word(8), word(12) as usize, word(16) as usize, word(20), word(24) as usize, word(28));
    let [_, mesh_rows, _, shape_rows, tree] = std::array::from_fn(|i| follow(36 + 4 * i));
    let mut broken: std::collections::BTreeMap<&'static str, usize> = Default::default();
    let mut check = |rule: &'static str, is_kept: bool| *broken.entry(rule).or_default() += usize::from(!is_kept);

    check("a level's header", (word(0), bodies, trees, compounds, tree_shapes) == (2, 0, 1, 0, shapes));
    check("the sections follow each other", follow(36) == 4 * HEADER_WORDS && shape_rows % 16 == 0 && tree == shape_rows + shapes * SHAPE_SIZE);
    let (nodes, node_count) = (follow(tree + 28), word(tree + 24) as usize);
    let ends_well = if node_count == 0 { word(tree + 28) == 0 } else { raw.len() == nodes + 8 * node_count + 8 };
    check("one node less than shapes, and eight zeros behind them", node_count + 1 == shapes.max(1) && ends_well);

    check("the level's tree is aligned", node_count == 0 || nodes % 8 == 0);

    let mut kind_of = vec![None; meshes];
    for shape in (0..shapes).map(|i| shape_rows + i * SHAPE_SIZE) {
        let (kind, mesh) = (word(shape + 36), word(shape + 56) as usize);
        check("a turn has length 1", ((0..4).map(|i| float(shape + 4 * i).powi(2)).sum::<f32>() - 1.0).abs() < 0.001);
        check("place and scale are numbers", vector(shape + 16).is_finite() && float(shape + 28).is_finite() && float(shape + 28) != 0.0);
        check("only balls and capsules have a radius", (float(shape + 32) > 0.0) == (kind < 2));
        check("only balls and capsules have no mesh", if kind < 2 { mesh == u32::MAX as usize } else { mesh < meshes });
        check("the group of a level, and a zero at the end", (word(shape + 60), word(shape + 68)) == (0x7fff_ffff, 0));
        check("a material is set", word(shape + 64) & 0x80 != 0);
        if let Some(known) = kind_of.get_mut(mesh) {
            check("a mesh is always used as the same kind", known.is_none_or(|k| k == kind));
            *known = Some(kind);
        }
    }

    for (number, kind) in kind_of.into_iter().enumerate() {
        let row = mesh_rows + number * MESH_SIZE;
        let [points, corners, faces, nodes] = std::array::from_fn(|i| half(row + 24 + 2 * i));
        let part = |i: usize| (word(row + PARTS_AT + 4 * i) != 0).then(|| follow(row + PARTS_AT + 4 * i));
        check("every mesh is used", kind.is_some());
        let [Some(at), Some(firsts), Some(users), Some(indices), Some(starts)] = [0, 1, 2, 3, 5].map(part) else {
            check("a mesh has points, corners and faces", false);
            continue;
        };
        let bounds = Bounds::around((0..points).map(|i| vector(at + 12 * i)));
        let is_surface = kind == Some(6);
        let row_box = Bounds { low: vector(row), high: vector(row + 12) };
        let size = (bounds.high - bounds.low).max_element();
        check("corners use points that exist", (0..corners).all(|i| half(indices + 2 * i) < points));
        check("faces have three corners or more", half(starts) == 0 && half(starts + 2 * faces) == corners && (0..faces).all(|i| half(starts + 2 * i) + 3 <= half(starts + 2 * i + 2)));
        let users_are_right = (0..points).all(|p| (half(firsts + 2 * p)..half(firsts + 2 * p + 2)).all(|u| half(indices + 2 * half(users + 2 * u)) == p));
        check("every point lists the corners that use it", half(firsts) == 0 && half(firsts + 2 * points) == corners && users_are_right);
        if !is_surface {
            check("filled pieces have no box and no tree", nodes == 0 && row_box == Bounds { low: Vec3::ZERO, high: Vec3::ZERO } && part(7).is_none());
            continue;
        }
        check("a surface's box is around its points", row_box.holds(&bounds, 0.001 * size) && bounds.holds(&row_box, 0.001 * size));
        check("a surface is around its middle", (bounds.low + bounds.high).abs().max_element() < 0.002 * size.max(1.0));
        check("a surface's tree has one node less than faces", nodes + 1 == faces && part(7).is_some() == (nodes > 0));
        check("a tree's nodes are aligned", part(7).is_none_or(|at| at % 8 == 0));
        let corner = |i: usize| half(indices + 2 * i);
        let sides: Vec<(usize, usize)> = (0..faces)
            .flat_map(|f| (half(starts + 2 * f)..half(starts + 2 * f + 2)).map(move |i| (f, i)))
            .map(|(f, i)| (corner(i), corner(if i + 1 < half(starts + 2 * f + 2) { i + 1 } else { half(starts + 2 * f) })))
            .collect();
        let different: std::collections::HashSet<_> = sides.iter().collect();
        check("no side is used twice the same way", different.len() == sides.len());
        let Some(edges) = part(4) else { continue };
        check("edge values are cosines of up to a right angle", (0..corners).all(|i| (0.0..=1.0001).contains(&float(edges + 4 * i))));
        check("an open side's value is 1", (0..corners).all(|i| different.contains(&(sides[i].1, sides[i].0)) || float(edges + 4 * i) > 0.999));
    }
    broken.into_iter().collect()
}

fn report(rules: &[(&'static str, usize)]) -> String {
    rules.iter().map(|(rule, count)| format!("{count:7} {rule}\n")).collect()
}

#[test]
fn the_games_levels_and_ours_follow_the_same_rules() {
    let Some(store) = store() else { return };
    let is_level = |path: &str| path.ends_with("staticmodelgroup.physics");
    let levels: Vec<_> = store.index.entries.iter().filter(|e| store.kind(e) == KIND && is_level(&e.path)).collect();
    let stock: Vec<Vec<(&str, usize)>> = levels.par_iter().map(|entry| broken_rules(&store.read(entry).unwrap())).collect();
    let mut total: std::collections::BTreeMap<&str, usize> = Default::default();
    stock.iter().flatten().for_each(|(rule, count)| *total.entry(rule).or_default() += count);
    println!("{} levels of the game break\n{}", levels.len(), report(&total.clone().into_iter().collect::<Vec<_>>()));
    let few = 30; // of 1.7 million shapes: some turns and boxes in the game's files are rounded badly
    assert!(total.len() > 20 && total.values().all(|&count| count <= few), "these are rules of the game");

    let (points, triangles) = ground(40);
    let (crate_points, crate_triangles) = crate_at(Vec3::new(3.0, 9.0, 1.0));
    let hull = Hull { points: crate_points, faces: crate_triangles.iter().map(|t| t.map(|i| i as u16)).collect() };
    let mut solids = plain(&points, &triangles, physics::STOPS_ALL);
    solids.push(Solid::convex(&hull, physics::STOPS_SOLDIERS, PLAIN).unwrap());
    let places: Vec<(Mat3, Vec3)> = (0..50).map(|i| (Mat3::from_rotation_y(i as f32), Vec3::splat(9.0 * i as f32))).collect();
    let mut ours = Physics::level();
    ours.add_copies(&solids, &places).unwrap();
    ours.plant().unwrap();
    let ours = broken_rules(&ours.to_bytes().unwrap());
    assert!(ours.iter().all(|(_, count)| *count == 0), "ours break\n{}", report(&ours));
}
