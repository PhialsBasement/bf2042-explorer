//! Checks for changes to a level's ground.
use crate::store;
use bf2042_explorer::terrain;

const KIND: &str = "terrain tree";

/// Every map says a height that a map can have: the lowest is 256 metres.
#[test]
fn every_map_of_the_game_says_how_high_its_ground_is() {
    let Some(store) = store() else { return };
    let grounds: Vec<_> = store.index.entries.iter().filter(|entry| store.kind(entry) == KIND).collect();
    assert!(grounds.len() > 20, "all maps were looked at");
    for ground in grounds {
        let metres = terrain::height_range(&store.read(ground).unwrap()).unwrap();
        assert!((200.0..=2048.0).contains(&metres), "{}: {metres} m", ground.path);
    }
}

#[test]
fn making_the_ground_flat_changes_its_height_and_nothing_else() {
    let Some(store) = store() else { return };
    let ground = store.index.entries.iter().find(|entry| store.kind(entry) == KIND).unwrap();
    let stock = store.read(ground).unwrap();
    let mut flat = stock.clone();
    terrain::set_height_range(&mut flat, 1.0).unwrap();
    assert_eq!(terrain::height_range(&flat).unwrap(), 1.0);
    let changed = stock.iter().zip(&flat).filter(|(old, new)| old != new).count();
    assert!((1..=4).contains(&changed), "only the one number: {changed} bytes");
}

#[test]
fn ground_that_cannot_be_is_an_error() {
    assert!(terrain::set_height_range(&mut [0; 200], 1.0).is_err(), "no terrain");
    assert!(terrain::height_range(&[]).is_err(), "no file");
}
