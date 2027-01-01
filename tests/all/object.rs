//! Checks that objects made from nothing are the same as the game's own.
use crate::store;
use bf2042_explorer::{bytes, ebx_write::Draft, index::Entry, kinds, object::{Body, BodyKind, Collision, Solid}, store::Store};
use glam::Vec3;
use rayon::prelude::*;

/// What the most common sort of solid object is made of, in order.
const PLAIN: [&str; 8] = ["ObjectBlueprint", "StaticModelEntityData", "PartData", "RigidBodyData", "StaticModelHealthComponentData", "FBPhysicsComponentData", "SourcePartMappingComponentData", "PartState"];
const BODY: &str = "RigidBodyData";

fn word(file: &Draft, at: usize) -> u32 {
    bytes::u32_le(file.read(at, 4).unwrap(), 0).unwrap()
}

fn text(file: &Draft, at: usize) -> String {
    let mut out = Vec::new();
    let start = file.target(at).unwrap();
    while let Ok([letter]) = file.read(start + out.len(), 1) {
        if *letter == 0 { break }
        out.push(*letter);
    }
    String::from_utf8(out).unwrap()
}

/// Read only what makes this object differ from others.
fn solid(raw: &[u8]) -> Option<Solid> {
    let file = Draft::parse(raw).ok()?;
    let names: Vec<&str> = (0..file.len()).map(|i| file.kind(i).map_or("", |k| k.name.as_str())).collect();
    let bodies = names.iter().filter(|n| **n == BODY).count();
    let mut plain = PLAIN.to_vec();
    plain.splice(3..4, vec![BODY; bodies]);
    if bodies == 0 || names != plain {
        return None;
    }
    let at = |object: usize| file.at(object).unwrap();
    let after = 3 + bodies;
    // an object whose part is moved, or that is not plain in another way,
    // has more of its own than this can say
    let is_plain = file.read(at(2) + 32, 60).ok()?.chunks(4).enumerate().all(|(i, v)| *v == if i % 5 == 0 { 1f32 } else { 0.0 }.to_le_bytes() || i > 11 && v == [0; 4])
        && file.read(at(1) + 216, 8).ok()? == [0, 0, 0, 0, 0, 1, 0, 0]
        && (3..after).all(|i| word(&file, at(i) + 52) == 1 && word(&file, at(i) + 60) == 0 && word(&file, at(i) + 232) == 0);
    if !is_plain {
        return None;
    }
    let boxes = file.list(at(1) + 104).ok()?.0;
    let corner = |at: usize| Vec3::from_array(std::array::from_fn(|i| f32::from_bits(word(&file, at + 4 * i))));
    Some(Solid {
        path: text(&file, at(0) + 24),
        guid: file.guid(),
        blueprint: file.object_guid(0)?,
        entity: file.object_guid(1)?,
        mesh: file.imported(at(1) + 208)?,
        collision: Some(file.imported(at(after + 1) + 112)?),
        low: corner(boxes),
        high: corner(boxes + 16),
        bodies: (3..after)
            .map(|i| Body {
                kind: if word(&file, at(i) + 48) == 0 { BodyKind::Collision } else { BodyKind::Raycast },
                stops: word(&file, at(i) + 56),
                material: word(&file, at(i) + 228),
                lists_part: file.list(at(i) + 208).unwrap().1 > 0,
            })
            .collect(),
        ids: [1, 2, after, after + 1, after + 2].map(|i| word(&file, at(i) + 24)),
    })
}

fn files<'a>(store: &'a Store, class: &str) -> Vec<&'a Entry> {
    store.index.entries.iter().filter(|e| store.kind(e) == kinds::EBX && store.class(e) == class).collect()
}

#[test]
fn the_games_solid_objects_can_be_made_again_from_nothing() {
    let Some(store) = store() else { return };
    let results: Vec<bool> = files(store, "ObjectBlueprint")
        .par_iter()
        .filter_map(|entry| {
            let raw = store.read(entry).ok()?;
            Some(solid(&raw)?.blueprint().unwrap() == raw)
        })
        .collect();
    let same = results.iter().filter(|same| **same).count();
    println!("{same} of {} the same to the byte", results.len());
    // the few others set a body's bounce or such, which this does not
    assert!(same * 100 > results.len() * 97);
}

#[test]
fn the_games_collision_assets_can_be_made_again_from_nothing() {
    let Some(store) = store() else { return };
    let results: Vec<bool> = files(store, "PhysicsAsset")
        .par_iter()
        .filter_map(|entry| {
            let raw = store.read(entry).ok()?;
            let file = Draft::parse(&raw).ok()?;
            let at = file.at(0).ok()?;
            let (rows, count) = file.list(at + 48).ok()?;
            let made = Collision {
                path: text(&file, at + 24),
                guid: file.guid(),
                asset: file.object_guid(0)?,
                resource: bytes::u64_le(file.read(at + 56, 8).ok()?, 0).ok()?,
                materials: (0..count).map(|i| word(&file, rows + 4 * i)).collect(),
            };
            Some(made.asset().unwrap() == raw)
        })
        .collect();
    let same = results.iter().filter(|same| **same).count();
    println!("{same} of {} the same to the byte", results.len());
    // the others are triggers, plants and such, with settings of their own
    assert!(same > 7000);
}
