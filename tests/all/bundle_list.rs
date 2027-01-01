//! Checks for the lists of files that bundles have.
use crate::store;
use bf2042_explorer::{archive::{Bundle, Location, Toc}, bundle_list::{BundleList, Resource}, kinds};
use rayon::prelude::*;

const NOWHERE: Location = Location { cas: 0, offset: 0, size: 0 };

#[test]
fn the_games_lists_are_written_back_the_same_to_the_byte() {
    let Some(store) = store() else { return };
    let one_in = 20; // lists, which keeps this check to a second
    let results: Vec<(String, bool)> = store
        .archive
        .tables()
        .par_iter()
        .flat_map_iter(|path| {
            let table = Toc::open(path).unwrap();
            let check = |row| {
                let (list, _, _) = table.bundle_parts(&store.archive, row).unwrap();
                (row.name.clone(), BundleList::parse(&list).is_ok_and(|l| l.to_bytes() == list))
            };
            table.bundles.iter().step_by(one_in).map(check).collect::<Vec<_>>()
        })
        .collect();
    let different: Vec<_> = results.iter().filter(|r| !r.1).map(|r| &r.0).collect();
    println!("{} lists checked", results.len());
    assert!(results.len() > 100);
    assert!(different.is_empty(), "{} differ, such as {:?}", different.len(), &different[..different.len().min(5)]);
}

#[test]
fn added_files_are_listed_with_what_they_were_given() {
    let mut list = BundleList::default();
    let mesh = Resource { kind: 0x49b1_56d4, id: 77, meta: [5; 16] };
    let sum = [7; 20];
    let (owner, streamed_bytes) = (1234, 0x1_0000);
    list.add_ebx("props/statue", 100, sum).unwrap();
    list.add_resource("props/statue_mesh", mesh, 200, sum).unwrap();
    list.add_chunk([9; 16], owner, streamed_bytes, 300, sum);

    let raw = list.to_bytes();
    let bundle = Bundle::parse(&raw, &[NOWHERE; 3]).unwrap();
    assert_eq!((bundle.items[0].name.as_str(), bundle.items[0].size), ("props/statue", 100));
    assert_eq!((bundle.items[1].name.as_str(), bundle.items[1].size), ("props/statue_mesh", 200));
    assert_eq!((bundle.chunks[0].guid, bundle.chunks[0].start, bundle.chunks[0].size), ([9; 16], streamed_bytes, 300));
    assert_eq!(BundleList::parse(&raw).unwrap().resource("props/statue_mesh", mesh.kind), Some(mesh));
}

/// Chunks are in any order, but the tags that say whose they are go by their ids.
#[test]
fn chunks_are_tagged_in_the_order_of_their_ids() {
    let (high, low) = (([9; 16], 99), ([1; 16], 11));
    let mut list = BundleList::default();
    for (id, owner) in [high, low] {
        list.add_chunk(id, owner, 0, 300, [7; 20]);
    }
    let raw = list.to_bytes();
    let place = |owner: u32| raw.windows(4).rposition(|word| word == owner.to_le_bytes()).unwrap();
    assert!(place(low.1) < place(high.1));
    assert_eq!(BundleList::parse(&raw).unwrap().owners().collect::<Vec<_>>(), [high, low]);
}

#[test]
fn a_damaged_list_is_an_error() {
    assert!(BundleList::parse(&[]).is_err());
    assert!(BundleList::parse(&[0xff; 64]).is_err());
}

#[test]
fn every_meshs_id_in_the_game_is_odd() {
    let Some(store) = store() else { return };
    let one_in = 20; // lists
    let mut ids: std::collections::BTreeMap<(String, &str), usize> = Default::default();
    for path in store.archive.tables() {
        let table = Toc::open(&path).unwrap();
        for row in table.bundles.iter().step_by(one_in) {
            let list = BundleList::parse(&table.bundle_parts(&store.archive, row).unwrap().0).unwrap();
            for resource in list.resources() {
                let sort = if resource.id == 0 { "none" } else if resource.id % 2 == 0 { "even" } else { "odd" };
                *ids.entry((kinds::name(Some(resource.kind)), sort)).or_default() += 1;
            }
        }
    }
    println!("{ids:?}");
    let count = |sort| ids.get(&(kinds::MESH.to_owned(), sort)).copied().unwrap_or(0);
    assert!(count("odd") > 100);
    assert_eq!((count("even"), count("none")), (0, 0));
}
