//! Checks for levels that things are taken out of.
use crate::store;
use bf2042_explorer::{cut::Cut, ebx_write::Draft, physics::{Physics, Solid, STOPS_ALL}, store::Store, surface_kind::PLAIN};
use glam::{Mat3, Vec3};

const MODE: &str = "season01/game/levels/mp_ridge/conquestsmall0";
const LAYER: &str = "season01/game/levels/mp_ridge/conquestsmall0_team1";
const OBJECTS_AT: usize = 72;
const LINKS_AT: usize = 48;
const LINK_SIZE: usize = 24;

fn read(store: &Store, path: &str) -> Draft {
    Draft::parse(&store.read(&store.index.entries[store.find(path, "ebx").unwrap()]).unwrap()).unwrap()
}

/// Both ends of every link: an object of another file, or a place in this one.
fn links(file: &Draft) -> Vec<[String; 2]> {
    let (start, count) = file.list(file.at(0).unwrap() + LINKS_AT).unwrap();
    let end = |at: usize| match file.imported(at) {
        Some(object) => format!("{object:?}"),
        None => format!("{:?}", file.target(at).and_then(|to| (0..file.len()).find(|&o| file.at(o).unwrap() == to))),
    };
    (0..count).map(|i| start + LINK_SIZE * i).map(|at| [end(at), end(at + 8)]).collect()
}

#[test]
fn a_layer_is_taken_out_with_all_its_links_and_no_others() {
    let Some(store) = store() else { return };
    let layer = read(store, LAYER).guid();
    let stock = read(store, MODE);
    let mut file = stock.clone();
    let mut cut = Cut::default();
    let is_the_layer = |file: &Draft, object: usize| file.kind(object).unwrap().name == "LayerReferenceObjectData" && file.imported(file.at(object).unwrap() + 104).unwrap().0 == layer;
    assert_eq!(cut.take(&mut file, &is_the_layer).unwrap(), 1);
    let file = Draft::parse(&file.to_bytes()).unwrap();

    let objects = |file: &Draft| file.list(file.at(0).unwrap() + OBJECTS_AT).unwrap().1;
    assert_eq!(objects(&file), objects(&stock) - 1);
    let of_the_layer = |link: &[String; 2]| link.iter().any(|end| end.contains(&format!("({layer:?}")));
    let (gone, kept): (Vec<_>, Vec<_>) = links(&stock).into_iter().partition(of_the_layer);
    assert!(!gone.is_empty(), "the layer had links to lose");
    assert_eq!(links(&file), kept, "all other links are as before, in the same order");
    assert_eq!(cut.loose_ends(&file).unwrap(), 0);
}

#[test]
fn a_levels_empty_collision_is_a_file_that_can_be_added_to() {
    let mut file = Physics::parse(&Physics::level().to_bytes().unwrap()).unwrap();
    assert_eq!(file.shape_count(), 0);
    let solids = Solid::divide(&[Vec3::ZERO, Vec3::Z, Vec3::X], &[[0, 1, 2]], &[PLAIN], STOPS_ALL).unwrap();
    file.add_copies(&solids, &[(Mat3::IDENTITY, Vec3::ZERO)]).unwrap();
    file.plant().unwrap();
    assert_eq!(Physics::parse(&file.to_bytes().unwrap()).unwrap().shape_count(), 1);
}
