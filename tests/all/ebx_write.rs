//! Checks for changing the game's data files.
use crate::store;
use bf2042_explorer::{ebx::{Ebx, Value}, ebx_write::Draft, kinds, store::Store};
use glam::{Mat3, Vec3};
use rayon::prelude::*;

/// A layer of Exposure's Breakthrough, with spawns and placed objects.
const LAYER: &str = "season01/game/levels/mp_ridge/breakthrough0_global";
const SPAWN: &str = "AlternateSpawnEntityData";
const REFERENCE_SIZE: usize = 8;

fn layer(store: &Store) -> Vec<u8> {
    store.read(&store.index.entries[store.find(LAYER, kinds::EBX).unwrap()]).unwrap()
}

fn numbers_of(file: &Ebx, kind: &str) -> Vec<usize> {
    (0..file.len()).filter(|&i| file.kind(i).is_some_and(|k| k.name == kind)).collect()
}

fn value(file: &Ebx, object: usize, name: &str) -> Value {
    file.object(object).fields.into_iter().find(|(n, _)| n == name).unwrap().1
}

#[test]
fn files_written_back_unchanged_are_the_same_to_the_byte() {
    let Some(store) = store() else { return };
    let one_in = 40; // files, which keeps this check to a few seconds
    let all: Vec<_> = store.index.entries.iter().filter(|e| store.kind(e) == kinds::EBX).step_by(one_in).collect();
    let different: Vec<_> = all
        .par_iter()
        .filter(|entry| {
            let raw = store.read(entry).unwrap();
            Draft::parse(&raw).map(|d| d.to_bytes()).ok() != Some(raw)
        })
        .map(|entry| &entry.path)
        .collect();
    println!("{} files checked", all.len());
    assert!(all.len() > 1000);
    assert!(different.is_empty(), "{} differ, such as {:?}", different.len(), &different[..different.len().min(5)]);
}

#[test]
fn a_copied_spawn_is_listed_and_leaves_everything_else_as_it_was() {
    let Some(store) = store() else { return };
    let raw = layer(store);
    let before = Ebx::parse(&raw).unwrap();
    let spawn = numbers_of(&before, SPAWN)[0];
    let place = Vec3::new(10.0, 20.0, 30.0);

    let mut draft = Draft::parse(&raw).unwrap();
    let copy = draft.copy(spawn, [7; 16]).unwrap();
    draft.put_transform(draft.field(copy, "Transform").unwrap(), Mat3::IDENTITY, place).unwrap();
    let row = draft.grow(draft.field(0, "Objects").unwrap(), 1, REFERENCE_SIZE).unwrap();
    draft.point(row, draft.at(copy).unwrap()).unwrap();
    assert_eq!(draft.transform(draft.field(copy, "Transform").unwrap()).unwrap(), (Mat3::IDENTITY, place));
    assert_eq!(draft.object_guid(copy), Some([7; 16]));

    let after = Ebx::parse(&draft.to_bytes()).unwrap();
    assert_eq!(after.len(), before.len() + 1);
    assert_eq!(value(&after, copy, "Team"), value(&before, spawn, "Team"));
    let (Value::List(old), Value::List(new)) = (value(&before, 0, "Objects"), value(&after, 0, "Objects")) else {
        panic!("Objects should be a list");
    };
    assert_eq!(new.len(), old.len() + 1);
    assert_eq!(new.last(), Some(&Value::Object(copy)));

    // everything that was there still reads the same, moved numbers aside
    let moved = |i: usize| if i >= copy { i + 1 } else { i };
    let differs = (1..before.len()).find(|&i| {
        let plain = |v: &Value| !matches!(v, Value::Object(_) | Value::Data { .. } | Value::List(_));
        let (old, new) = (before.object(i).fields, after.object(moved(i)).fields);
        old.len() != new.len() || old.iter().zip(&new).any(|(a, b)| plain(&a.1) && a != b)
    });
    assert_eq!(differs, None);
}

#[test]
fn a_reference_can_lead_to_another_file() {
    let Some(store) = store() else { return };
    let raw = layer(store);
    let mut draft = Draft::parse(&raw).unwrap();
    let placed = numbers_of(&Ebx::parse(&raw).unwrap(), "SpatialPrefabReferenceObjectData")[0];
    let (file, object) = ([1; 16], [2; 16]);
    draft.import(draft.field(placed, "Blueprint").unwrap(), file, object).unwrap();
    let after = Ebx::parse(&draft.to_bytes()).unwrap();
    assert_eq!(value(&after, placed, "Blueprint"), Value::Import(file, object));
}

#[test]
fn a_damaged_file_is_an_error() {
    assert!(Draft::parse(b"").is_err());
    assert!(Draft::parse(b"RIFF\0\0\0\0EBX\0EBXD\xff\xff\xff\xff").is_err());
}
