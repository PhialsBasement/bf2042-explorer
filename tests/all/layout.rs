//! Checks for the game's list of tables.
use crate::store;
use bf2042_explorer::{layout::Layout, tagged::{self, Value}};

const EXPOSURE: &str = "Win32/season01/game/levels/mp_ridge/mp_ridge";
const NEW_MAP: &str = "Win32/mods/levels/mp_test/mp_test";
/// The signature in front of the list.
const SIGNATURE_SIZE: usize = 0x22c;

fn layout() -> Option<Vec<u8>> {
    Some(std::fs::read(store()?.archive.root.join("Data/layout.toc")).unwrap())
}

/// The tables listed for the whole game, then those in install packages.
fn tables(raw: &[u8]) -> (Vec<String>, Vec<String>) {
    let root = tagged::parse(&raw[SIGNATURE_SIZE..]).unwrap();
    let all = root.get("superBundles").unwrap().list().iter();
    let packages = root.get("installManifest").unwrap().get("installChunks").unwrap().list().iter();
    let text = |value: &Value| value.text().unwrap().to_owned();
    (
        all.map(|row| text(row.get("name").unwrap())).collect(),
        packages.filter_map(|p| p.get("superbundles")).flat_map(|t| t.list().iter().map(text)).collect(),
    )
}

#[test]
fn the_games_layout_is_written_back_the_same_to_the_byte() {
    let Some(raw) = layout() else { return };
    assert!(Layout::parse(&raw).unwrap().to_bytes() == raw);
}

#[test]
fn a_new_table_is_listed_twice_and_the_others_stay() {
    let Some(raw) = layout() else { return };
    let mut list = Layout::parse(&raw).unwrap();
    list.add_table(EXPOSURE, NEW_MAP).unwrap();
    let (before, after) = (tables(&raw), tables(&list.to_bytes()));
    for (old, new) in [(before.0, after.0), (before.1, after.1)] {
        let at = old.iter().position(|name| name == EXPOSURE).unwrap();
        assert_eq!(new[at + 1], NEW_MAP);
        let others: Vec<_> = new.iter().filter(|name| *name != NEW_MAP).cloned().collect();
        assert_eq!(others, old);
    }
}

#[test]
fn a_table_cannot_be_listed_twice_or_behind_one_that_is_not_there() {
    let Some(raw) = layout() else { return };
    let mut list = Layout::parse(&raw).unwrap();
    assert!(list.add_table("Win32/no/such/table", NEW_MAP).is_err());
    assert!(list.add_table(EXPOSURE, EXPOSURE).is_err());
}

#[test]
fn a_damaged_layout_is_an_error() {
    let Some(raw) = layout() else { return };
    assert!(Layout::parse(&raw[..raw.len() / 2]).is_err());
    assert!(Layout::parse(&[]).is_err());
}
