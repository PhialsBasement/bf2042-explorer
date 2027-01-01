//! Checks that mesh files made from nothing are like the game's own.
use crate::store;
use bf2042_explorer::{bytes, kinds, mesh::{Mesh, Shape}, material::Surface, mesh_new::{self, Level, Part}, model::Model};
use glam::{Vec2, Vec3};
use rayon::prelude::*;

/// Position, tangent, normal and texture place, each in a stream of its own.
const SEEN: [u8; 4] = [0x01, 0x09, 0x06, 0x21];
const HEADER: usize = 0xb0;
const LOD: usize = 0xa0;
const SECTION: usize = 0xf0;

fn model(shape: &Shape) -> Model {
    Model {
        positions: shape.positions.iter().map(|p| Vec3::from_array(*p)).collect(),
        normals: shape.normals.iter().map(|n| Vec3::from_array(*n)).collect(),
        uvs: shape.uvs.iter().map(|t| Vec2::from_array(*t)).collect(),
        influences: vec![vec![(0, 1.0)]; shape.positions.len()],
        indices: shape.indices.clone(),
        joints: Vec::new(),
    }
}

/// Which field of which part of the file this is.
fn field(at: usize, lods: usize, sections: usize) -> String {
    let (lods_end, sections_end) = (HEADER + LOD * lods, HEADER + LOD * lods + SECTION * sections);
    match at & !3 {
        at if at < HEADER => format!("header +{at:#x}"),
        at if at < lods_end => format!("level +{:#x}", (at - HEADER) % LOD),
        at if at < sections_end => {
            let own = (at - lods_end) / SECTION;
            format!("section +{:#x} {}", (at - lods_end) % SECTION, if own % 2 == 0 { "seen" } else { "shadow" })
        }
        _ => "names, lists and pointers".to_owned(),
    }
}

/// These follow from the geometry or its materials, or are ids.
const OWN: [&str; 26] = [
    "header +0x0", "header +0x4", "header +0x8", "header +0x10", "header +0x14", "header +0x18",
    "level +0x58", "level +0x5c", "level +0x68", "level +0x6c", "level +0x70", "level +0x74",
    "section +0xb8 seen", "section +0xbc seen", "section +0xb8 shadow", "section +0xbc shadow",
    // how the texture is stretched, and corners shared by a shadow's faces
    "section +0x3c seen", "section +0x2c shadow",
    // the box around a section, which the game keeps in more detail
    "section +0xd0 seen", "section +0xd4 seen", "section +0xd8 seen", "section +0xe0 seen",
    "section +0xe4 seen", "section +0xe8 seen", "level +0x50", "section +0x24 shadow",
];

#[test]
fn the_games_plain_meshes_can_be_made_again_from_nothing() {
    let Some(store) = store() else { return };
    let files: Vec<_> = store.index.entries.iter().filter(|e| store.kind(e) == kinds::MESH && e.path.contains("/props/")).collect();
    let results: Vec<Vec<String>> = files.par_iter().filter_map(|entry| {
        let raw = store.read(entry).ok()?;
        let old = Mesh::parse(&raw).ok()?;
        let is_plain = !old.skinned && old.lods.iter().all(|lod| {
            let [seen, shadow] = &lod.sections[..] else { return false };
            seen.elements.iter().map(|e| e.usage).eq(SEEN) && shadow.name.is_empty() && shadow.elements.len() == 1
        });
        if !is_plain { return None }
        let shapes = old.lods.iter().map(|lod| lod.shapes_in(&store.chunk(&lod.chunk).ok()??).ok()?.into_iter().next().map(|s| (s.name.clone(), model(&s)))).collect::<Option<Vec<_>>>()?;
        let levels: Vec<Level> = shapes.iter().map(|(name, model)| Level { parts: vec![Part { name, surface: Surface::Solid, material: 0, model }] }).collect();
        let ids: Vec<_> = old.lods.iter().map(|lod| lod.chunk).collect();
        let new = mesh_new::build(&entry.path, &levels, &ids).unwrap();
        if new.file.len() != raw.len() { return Some(vec![format!("size {:+}", new.file.len() as i64 - raw.len() as i64)]) }
        let mut out: Vec<String> = (0..raw.len()).step_by(4).filter(|&i| new.file[i..i + 4] != raw[i..i + 4]).map(|i| {
            let word = |d: &[u8]| bytes::hex(&d[i..i + 4]);
            let name = field(i, old.lods.len(), 2 * old.lods.len());
            format!("{name}|{} not {}", word(&new.file), word(&raw))
        }).filter(|f| { let k = f.split('|').next().unwrap(); !OWN.contains(&k) && !OWN.contains(&k.replace("shadow", "seen").as_str()) }).collect();
        out.dedup();
        Some(out)
    }).collect();
    let same = results.iter().filter(|r| r.is_empty()).count();
    let example = results.iter().find(|r| !r.is_empty());
    println!("{same} of {} the same to the byte but for their own numbers; one that is not: {example:?}", results.len());
    // the others have a wider vertex, or a flag of their own
    assert!(same * 100 > results.len() * 90);
}

#[test]
fn the_scale_of_a_picture_is_what_the_game_wrote() {
    let Some(store) = store() else { return };
    let (one_in, scale_at, name_at) = (5, 0x3c, 8);
    let files = store.index.entries.iter().filter(|e| store.kind(e) == kinds::MESH && e.path.contains("/props/")).step_by(one_in);
    let scales: Vec<(f32, f32)> = files.filter_map(|entry| {
        let raw = store.read(entry).ok()?;
        let lod = Mesh::parse(&raw).ok()?.lods.into_iter().next()?;
        let section = lod.sections.iter().find(|section| !section.name.is_empty())?;
        let shape = lod.shapes_in(&store.chunk(&lod.chunk).ok()??).ok()?.into_iter().next().filter(|shape| !shape.uvs.is_empty())?;
        let model = model(&shape);
        let new = mesh_new::build("a/b", &[Level { parts: vec![Part { name: "Part", surface: Surface::Solid, material: 0, model: &model }] }], &[[1; 16]]).ok()?;
        let ours = Mesh::parse(&new.file).unwrap().lods[0].sections[0].at();
        assert!(bytes::u64_le(&new.file, ours + name_at).unwrap() > 0);
        Some((bytes::f32_le(&new.file, ours + scale_at).unwrap(), bytes::f32_le(&raw, section.at() + scale_at).unwrap()))
    }).collect();
    let near = scales.iter().filter(|(ours, game)| (ours / game - 1.0).abs() < 0.25).count();
    println!("{near} of {} within a quarter", scales.len());
    assert!(near * 100 > scales.len() * 80);
}
