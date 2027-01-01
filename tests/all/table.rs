//! Checks for new tables, against the game's own.
use crate::store;
use bf2042_explorer::{archive::{Location, Toc}, bytes, overlay::PlacedBundle, table};
use rayon::prelude::*;
use std::collections::BTreeMap;

const SIGNATURE_SIZE: usize = 556;
const CHUNK_ROW: usize = 20;

fn list(raw: &[u8], at: usize, count: usize) -> Vec<i32> {
    (0..count).map(|i| bytes::i32_be(raw, SIGNATURE_SIZE + at + 4 * i).unwrap()).collect()
}

/// How many bundles and chunks a table has, and how many of each the lookup
/// lists do not lead to.
fn lost(raw: &[u8]) -> (usize, usize) {
    let head = |i: usize| bytes::u32_be(raw, SIGNATURE_SIZE + 4 * i).unwrap() as usize;
    let table = Toc::parse(raw.to_vec()).unwrap();
    let bundles = list(raw, head(0), head(2));
    let chunks = list(raw, head(3), head(5));
    let by_name = |(i, b): (usize, &bf2042_explorer::archive::BundleRef)| table::find(&bundles, b.name.to_lowercase().as_bytes()) != Some(i);
    let by_id = |i: &usize| {
        // ids are written back to front
        let mut key = bytes::slice(raw, SIGNATURE_SIZE + head(4) + CHUNK_ROW * i, 16).unwrap().to_vec();
        key.reverse();
        table::find(&chunks, &key) != Some(*i)
    };
    (table.bundles.iter().enumerate().filter(|row| by_name(*row)).count(), (0..head(5)).filter(by_id).count())
}

fn key(place: &Location) -> [u32; 3] {
    [place.cas, place.offset, place.size]
}

#[test]
fn every_bundle_and_chunk_of_the_game_is_found_by_its_hash() {
    let Some(store) = store() else { return };
    let wrong: Vec<_> = store.archive.tables().par_iter().map(|path| (path.clone(), lost(&std::fs::read(path).unwrap()))).filter(|(_, lost)| *lost != (0, 0)).collect();
    assert!(wrong.is_empty(), "{wrong:?}");
}

#[test]
fn a_maps_table_made_again_from_nothing_holds_the_same() {
    let Some(store) = store() else { return };
    let path = store.archive.tables().into_iter().find(|p| p.ends_with("mp_ridge.toc")).unwrap();
    let raw = std::fs::read(path).unwrap();
    let old = Toc::parse(raw.clone()).unwrap();
    let bundles: Vec<PlacedBundle> = old
        .bundles
        .iter()
        .map(|row| {
            PlacedBundle { name: row.name.clone(), places: old.contents(row).unwrap().1 }
        })
        .collect();
    let chunks = old.chunks().unwrap();
    let made = table::build(&raw[..SIGNATURE_SIZE], &bundles, &chunks).unwrap();
    assert_eq!(lost(&made), (0, 0), "the game would not find these");

    let new = Toc::parse(made).unwrap();
    let all = |table: &Toc| -> BTreeMap<String, (Vec<u8>, Vec<[u32; 3]>)> {
        let row = |row| {
            let (list, places) = table.contents(row).unwrap();
            (row.name.clone(), (list, places.iter().map(key).collect()))
        };
        table.bundles.iter().map(row).collect()
    };
    assert!(all(&new) == all(&old), "a bundle is different");
    let places = |table: &Toc| table.chunks().unwrap().iter().map(|(guid, place)| (*guid, key(place))).collect::<BTreeMap<_, _>>();
    assert!(places(&new) == places(&old), "a chunk is different");
}

#[test]
fn a_table_can_hold_one_bundle_or_nothing() {
    let signature = [0; SIGNATURE_SIZE];
    let place = Location { cas: 1, offset: 2, size: 3 };
    let one = PlacedBundle { name: "win32/mods/levels/mp_test/mp_test".to_owned(), places: vec![place] };
    let made = table::build(&signature, &[one], &[]).unwrap();
    let read = Toc::parse(made.clone()).unwrap();
    assert_eq!(read.bundles[0].name, "win32/mods/levels/mp_test/mp_test");
    assert_eq!(key(&read.contents(&read.bundles[0]).unwrap().1[0]), [1, 2, 3]);
    assert_eq!(lost(&made), (0, 0));
    assert!(Toc::parse(table::build(&signature, &[], &[]).unwrap()).unwrap().bundles.is_empty());
}

#[test]
fn two_bundles_with_one_name_are_an_error() {
    let same = || PlacedBundle { name: "win32/a".to_owned(), places: vec![Location { cas: 1, offset: 2, size: 3 }] };
    assert!(table::build(&[0; SIGNATURE_SIZE], &[same(), same()], &[]).is_err());
}
