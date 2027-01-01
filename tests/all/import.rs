//! Checks for putting new models and textures into the game's formats.
use crate::store;
use std::path::Path;

use bf2042_explorer::{bc7, export, kinds, mesh, mesh_write, model::Model, skeleton::{self, Skeleton}, store::Store};
use glam::{Vec2, Vec3};

const BODY: &str = "characters/ai/rus/body/body_01/ai_rus_m_body_01_mesh";
const SOLDIER: &str = "characters/_soldier/_soldierskeleton";
/// The hips' number in the soldier skeleton.
const HIPS: usize = 8;

fn triangle() -> Model {
    Model {
        positions: vec![Vec3::ZERO, Vec3::X, Vec3::Y],
        normals: vec![Vec3::Z; 3],
        uvs: vec![Vec2::ZERO, Vec2::X, Vec2::Y],
        influences: vec![vec![(HIPS, 1.0)]; 3],
        indices: vec![0, 1, 2],
        joints: Vec::new(),
    }
}

#[test]
fn a_smooth_block_survives_bc7_almost_unchanged() {
    let largest_error = 4; // out of 255; two ends share their lowest bit
    let pixels: bc7::Pixels = std::array::from_fn(|i| [40 + 8 * i as u8, 30 + 4 * i as u8, 20, 80]);
    let mut back = [0; 64];
    bcdec_rs::bc7(&bc7::block(&pixels), &mut back, 16);
    for (old, new) in pixels.as_flattened().iter().zip(back) {
        assert!(old.abs_diff(new) <= largest_error, "{old} became {new}");
    }
}

/// A body's file, and that file and its first chunk around new models.
fn rebuilt(store: &Store, models: &[Option<&Model>]) -> (mesh::Mesh, Vec<u8>) {
    let file = store.find(BODY, kinds::MESH).unwrap();
    let mut raw = store.read(&store.index.entries[file]).unwrap();
    let old = mesh::Mesh::parse(&raw).unwrap();
    let data = mesh_write::rebuild(&mut raw, &old.lods[0], models).unwrap();
    (mesh::Mesh::parse(&raw).unwrap(), data)
}

/// Sections a body has: legs, then the upper body.
const UPPER: usize = 1;

#[test]
fn a_model_written_into_a_body_reads_back_the_same() {
    let Some(store) = store() else { return };
    let (mesh, data) = rebuilt(store, &[None, Some(&triangle())]);
    let shapes = mesh.lods[0].shapes_in(&data).unwrap();
    let drawn = |s: &mesh::Shape| s.indices.chunks_exact(3).filter(|f| f[0] != f[1]).count();
    assert_eq!((drawn(&shapes[0]), drawn(&shapes[UPPER])), (0, 1));
    assert_eq!(shapes[UPPER].positions[1], [1.0, 0.0, 0.0]);
    assert_eq!(shapes[UPPER].bones[0][3] as usize, HIPS);
    assert_eq!(shapes[UPPER].weights[0][3], 1.0);
}

#[test]
fn a_model_can_be_larger_than_the_one_it_replaces() {
    let Some(store) = store() else { return };
    let past_16_bits = 70_000; // vertices, which need larger indices
    let mut model = triangle();
    let last = past_16_bits as u32 - 1;
    model.positions.resize(past_16_bits, Vec3::ONE);
    model.normals.resize(past_16_bits, Vec3::Z);
    model.uvs.resize(past_16_bits, Vec2::ONE);
    model.influences.resize(past_16_bits, vec![(HIPS, 1.0)]);
    model.indices.extend([0, 1, last]);
    let (mesh, data) = rebuilt(store, &[Some(&triangle()), Some(&model)]);
    let shapes = mesh.lods[0].shapes_in(&data).unwrap();
    assert_eq!(shapes[UPPER].positions.len(), past_16_bits);
    assert_eq!(shapes[UPPER].indices, [0, 1, 2, 0, 1, last]);
    assert_eq!(shapes[0].indices, [0, 1, 2]);
}

#[test]
fn the_soldier_skeleton_stands_upright() {
    let Some(store) = store() else { return };
    let file = store.find(SOLDIER, kinds::EBX).unwrap();
    let soldier = Skeleton::parse(&store.read(&store.index.entries[file]).unwrap()).unwrap();
    let height = |name: &str| soldier.places[soldier.number(name).unwrap()].y;
    assert!(height("LeftFoot") < height("Hips") && height("Hips") < height("Head"));
    assert_eq!(soldier.number("Hips"), Some(HIPS));
}

#[test]
fn a_file_that_is_not_a_model_is_an_error() {
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), b"not a model").unwrap();
    assert!(Model::load(file.path()).is_err());
    assert!(Model::load(Path::new("/no/such/file.glb")).is_err());
    assert!(export::glb("empty", &[]).is_err());
}

#[test]
fn a_bone_the_mesh_never_used_is_replaced_by_its_neighbour() {
    let Some(store) = store() else { return };
    let file = store.find(SOLDIER, kinds::EBX).unwrap();
    let soldier = Skeleton::parse(&store.read(&store.index.entries[file]).unwrap()).unwrap();
    let bone = |name: &str| soldier.number(name).unwrap();
    let (head, neck) = (bone("Head"), bone("Neck"));
    let mut model = triangle();
    model.influences[0] = vec![(head, 0.75), (neck, 0.25)];
    skeleton::restrict(&mut model, &soldier, &[neck, HIPS].into()).unwrap();
    assert_eq!(model.influences[0], [(neck, 1.0)]);
    assert_eq!(model.influences[1], [(HIPS, 1.0)]);
}

/// A bone of the knee is nearer, but stays with the thigh, so
/// that feet came off as soon as a soldier ran.
#[test]
fn a_shin_stays_with_its_foot() {
    let Some(store) = store() else { return };
    let file = store.find(SOLDIER, kinds::EBX).unwrap();
    let soldier = Skeleton::parse(&store.read(&store.index.entries[file]).unwrap()).unwrap();
    for side in ["Left", "Right"] {
        let bone = |name: &str| soldier.number(&format!("{side}{name}")).unwrap();
        let used = ["KneeUp", "KneeRoll", "KneeLow", "UpLegRoll", "Foot", "ToeBase"].map(bone);
        let mut model = triangle();
        model.influences = vec![vec![(bone("Leg"), 1.0)], vec![(bone("UpLeg"), 1.0)], vec![(bone("Foot"), 1.0)]];
        skeleton::restrict(&mut model, &soldier, &used.into()).unwrap();
        assert_eq!(model.influences, [[(bone("KneeLow"), 1.0)], [(bone("UpLegRoll"), 1.0)], [(bone("Foot"), 1.0)]]);
    }
}
