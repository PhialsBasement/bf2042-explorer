//! Checks for the menu's record of a map of our own.
use crate::store;
use bf2042_explorer::{ebx_write::Draft, map::Rename, menu, store::Store};

const FILE: &str = "common/ui/static/metadata/uileveldescriptionmetadata";
const STOCK: &str = "MP_Ridge";
const NEW: &str = "MP_Beach";
const RECORDS_AT: usize = 40;
const NUMBER_AT: usize = 24;
const TITLE_AT: usize = 80;
const HASH_AT: usize = 24;
/// Pictures, small and large, that a tile shows.
const PICTURES_AT: [usize; 2] = [48, 64];

fn stock_file(store: &Store) -> Draft {
    let file = &store.index.entries[store.find(FILE, "ebx").unwrap()];
    Draft::parse(&store.read(file).unwrap()).unwrap()
}

/// The records in the order the menu has them: map, object, number, title.
fn records(file: &Draft) -> Vec<(String, usize, Vec<u8>, Vec<u8>)> {
    let (rows, count) = file.list(file.at(0).unwrap() + RECORDS_AT).unwrap();
    let record = |row: usize| {
        let at = file.target(rows + 8 * row).unwrap();
        let object = (0..file.len()).find(|o| file.at(*o).unwrap() == at).expect("a row leads to a record");
        let (number, _) = file.list(at + NUMBER_AT).unwrap();
        let title = file.target(at + TITLE_AT).unwrap() + HASH_AT;
        let read = |at| file.read(at, 4).unwrap().to_vec();
        (menu::name_of(file, object).unwrap(), object, read(number), read(title))
    };
    (0..count).map(record).collect()
}

#[test]
fn a_new_map_gets_a_record_and_the_others_keep_theirs() {
    let Some(store) = store() else { return };
    let stock = records(&stock_file(&store));
    let mut file = stock_file(&store);
    assert!(menu::add_record(&mut file, STOCK, NEW).unwrap());
    let file = Draft::parse(&file.to_bytes()).unwrap();
    let new = records(&file);

    let same = |r: &(String, usize, Vec<u8>, Vec<u8>)| (r.0.clone(), r.2.clone(), r.3.clone());
    let kept: Vec<_> = new[..stock.len()].iter().map(same).collect();
    assert_eq!(kept, stock.iter().map(same).collect::<Vec<_>>(), "the stock records are as before");
    assert_eq!(new.len(), stock.len() + 1);

    let (name, object, number, title) = new.last().unwrap();
    assert_eq!(name, NEW);
    assert_eq!(*number, menu::number(NEW).to_le_bytes(), "the number that the menu looks for");
    assert_eq!(*title, menu::text_hash("ID_ARRIVAL_MAP_MP_BEACH").to_le_bytes(), "the title that the backend sends");
    let ridge = new.iter().find(|r| r.0 == STOCK).unwrap().1;
    for picture in PICTURES_AT {
        let of = |object: usize| file.imported(file.at(object).unwrap() + picture);
        assert!(of(*object).is_some() && of(*object) == of(ridge), "it shows the stock map's picture");
    }
}

/// Every stock map shows that a record's number comes from its map's name.
#[test]
fn the_games_records_have_the_numbers_we_expect() {
    let Some(store) = store() else { return };
    for (map, _, number, _) in records(&stock_file(&store)) {
        assert_eq!(number, menu::number(&map).to_le_bytes(), "{map}");
    }
}

#[test]
fn a_new_map_shows_the_loading_screen_of_its_stock_map() {
    let Some(store) = store() else { return };
    let file = &store.index.entries[store.find("common/ui/loadingscreen/loadingscreenconfig", "ebx").unwrap()];
    let mut file = Draft::parse(&store.read(file).unwrap()).unwrap();
    let screens = |file: &Draft| -> Vec<(String, String)> {
        let (rows, count) = file.list(file.at(0).unwrap() + 48).unwrap();
        let text = |at: usize| file.text(file.target(at).unwrap()).unwrap();
        // a screen starts with the name of the bundle that has it
        (0..count).map(|i| rows + 40 * i).map(|row| (text(row + 24), text(file.target(row + 32).unwrap() + 24))).collect()
    };
    let stock = screens(&file);
    menu::add_loading_screen(&mut file, &Rename::new("mp_ridge", NEW).unwrap()).unwrap();
    let new = screens(&Draft::parse(&file.to_bytes()).unwrap());
    let ridge = stock.iter().find(|row| row.0.ends_with("/MP_Ridge")).unwrap();
    assert_eq!(new[..stock.len()], stock[..], "the stock maps keep theirs");
    assert_eq!(new[stock.len()..], [("Season01/Game/Levels/MP_Beach/MP_Beach".to_owned(), ridge.1.clone())]);
}

/// The hash in the game's own record of Exposure.
#[test]
fn a_text_is_found_by_the_hash_the_game_uses() {
    assert!([0x53E9_6E43, 0x316B_D91B].contains(&menu::text_hash("ID_LVL_RIDGE_NAME")));
}
