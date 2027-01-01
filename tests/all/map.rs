//! Checks for a map of our own, made from a stock one.
use crate::store;
use bf2042_explorer::{archive::{self, Bundle, Location, Toc}, bundle_list::BundleList, bytes, ebx_write::Draft, layout::Layout, map::Rename, overlay::{MapChanges, Overlay}};
use sha1::{Digest, Sha1};

const OLD: &str = "mp_ridge";
const NEW: &str = "MP_Beach";
const LEVEL: &str = "season01/game/levels/mp_beach/mp_beach";

#[test]
fn a_new_map_is_whole_and_goes_by_its_own_name() {
    let Some(store) = store() else { return };
    let folder = tempfile::tempdir().unwrap();
    let mut overlay = Overlay::new(&store.archive, folder.path()).unwrap();
    overlay.map(&store.archive, OLD, NEW, MapChanges::default()).unwrap();
    overlay.write(&store.archive).unwrap();
    let raw = std::fs::read(folder.path().join(format!("Data/Win32/{LEVEL}.toc"))).unwrap();
    let new = Toc::parse(raw).unwrap();
    let old = Toc::open(&store.archive.tables().into_iter().find(|p| p.ends_with("mp_ridge.toc")).unwrap()).unwrap();
    assert_eq!((new.bundles.len(), new.chunks().unwrap().len()), (old.bundles.len(), old.chunks().unwrap().len()));
    assert!(new.bundles.iter().all(|b| !b.name.contains(OLD)), "every bundle goes by the new name");

    let layout = std::fs::read(folder.path().join("Data/layout.toc")).unwrap();
    let mentions = layout.windows(LEVEL.len()).filter(|w| *w == LEVEL.as_bytes()).count();
    assert_eq!(mentions, 2, "listed among all tables and in its package");
    assert!(Layout::parse(&layout).is_ok());

    let archives = files(folder.path());
    let read = |place: Location| -> Vec<u8> {
        let ours = archives.iter().find(|path| path.to_string_lossy().ends_with(&format!("cas_{:02}.cas", place.cas & 0xff)));
        match ours.filter(|_| store.archive.read_packed(place).is_err()) {
            Some(path) => {
                let data = std::fs::read(path).unwrap();
                data[place.offset as usize..][..place.size as usize].to_vec()
            }
            None => store.archive.read_packed(place).unwrap(),
        }
    };
    let main = new.bundles.iter().find(|b| b.name == format!("win32/{LEVEL}")).unwrap();
    let (_, places) = new.contents(main).unwrap();
    let list = read(places[0]);
    let parsed = BundleList::parse(&list).unwrap();
    assert!(parsed.to_bytes() == list, "its list is as the game writes them");
    let bundle = Bundle::parse(&list, &places[1..]).unwrap();
    let at = bundle.items.iter().position(|i| i.name == LEVEL).unwrap();
    let stored = read(places[1 + at]);
    assert_eq!(list[36 + 20 * at..56 + 20 * at], Sha1::digest(&stored)[..], "its checksum is that of the changed file");
    for name in ["shaderdb", "meshvariationdb_win32", "materialgrid_win32"] {
        assert!(bundle.items.iter().any(|i| i.name == format!("{LEVEL}/{name}")), "{name} is found by the map's path");
    }
}

fn files(folder: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(folder).unwrap().flatten() {
        let kind = entry.file_type().unwrap();
        if kind.is_dir() { out.extend(files(&entry.path())) } else if kind.is_file() { out.push(entry.path()) }
    }
    out
}

#[test]
fn a_name_is_changed_as_it_was_spelled() {
    let rename = Rename::new(OLD, NEW).unwrap();
    let mut data = b"Season01/Game/Levels/MP_Ridge/MP_Ridge and mp_ridge/world, mp_rid".to_vec();
    assert_eq!(rename.apply(&mut data), 3);
    assert_eq!(String::from_utf8(data).unwrap(), "Season01/Game/Levels/MP_Beach/MP_Beach and mp_beach/world, mp_rid");
}

#[test]
fn a_name_that_does_not_fit_is_an_error() {
    for name in ["MP_Longer_Name", "MP_Bay", "MP/Beach", OLD] {
        assert!(Rename::new(OLD, name).is_err(), "{name}");
    }
}

/// The same steps the server takes: open the list of levels, find each id's
/// description, and compare the level it names.
#[test]
fn a_server_finds_the_new_map_in_the_list_of_levels() {
    let Some(store) = store() else { return };
    let folder = tempfile::tempdir().unwrap();
    let mut overlay = Overlay::new(&store.archive, folder.path()).unwrap();
    overlay.map(&store.archive, OLD, NEW, MapChanges::default()).unwrap();
    overlay.write(&store.archive).unwrap();
    let table = files(folder.path()).into_iter().find(|p| p.ends_with("globals.toc")).unwrap();
    let table = Toc::open(&table).unwrap();
    let row = table.bundles.iter().find(|b| b.name.ends_with("/kingstongameconfiguration")).unwrap();
    let (_, places) = table.contents(row).unwrap();
    let archives = files(folder.path());
    let read = |place: Location| {
        if let Ok(data) = store.archive.read_packed(place) {
            return data;
        }
        let ours = archives.iter().find(|p| p.to_string_lossy().ends_with(&format!("cas_{:02}.cas", place.cas & 0xff))).unwrap();
        std::fs::read(ours).unwrap()[place.offset as usize..][..place.size as usize].to_vec()
    };
    let list = read(places[0]);
    let bundle = Bundle::parse(&list, &places[1..]).unwrap();
    let ebx = |place: Location| Draft::parse(&archive::inflate(&read(place)).unwrap()).unwrap();
    let levels = ebx(bundle.items.iter().find(|i| i.name == "worldlistreport").unwrap().place);
    let (start, count) = levels.list(levels.at(0).unwrap() + 32).unwrap();
    let ids: Vec<[u8; 16]> = (0..count).map(|i| levels.read(start + 16 * i, 16).unwrap().try_into().unwrap()).collect();
    assert!(ids.windows(2).all(|two| two[0] < two[1]), "the list stays in order");

    let descriptions: Vec<Draft> = bundle.items.iter().filter(|i| i.resource.is_none() && i.name.ends_with("/description")).map(|i| ebx(i.place)).collect();
    let level_name = 40;
    let names: Vec<String> = ids
        .iter()
        .map(|id| {
            let file = descriptions.iter().find(|d| d.guid() == *id).expect("every id leads to a description");
            let at = file.target(file.at(0).unwrap() + level_name).unwrap();
            (at..).map_while(|i| file.read(i, 1).ok().map(|b| b[0]).filter(|b| *b != 0)).map(char::from).collect()
        })
        .collect();
    let wanted = "Season01/Game/Levels/MP_Beach/MP_Beach";
    assert_eq!(names.iter().filter(|name| *name == wanted).count(), 1, "{names:?}");
    assert!(names.iter().any(|name| name.ends_with("MP_Ridge/MP_Ridge")), "the stock map stays");
}

/// The game finds a shader by the hash of its name, in the map's own database.
/// The ground's file spells the names of its shaders.
#[test]
fn the_new_maps_ground_finds_its_shaders() {
    let Some(store) = store() else { return };
    let table = store.archive.tables().into_iter().find(|p| p.ends_with("mp_ridge.toc")).unwrap();
    let table = Toc::open(&table).unwrap();
    let read = |place| store.archive.read(place);
    let items: Vec<_> = table.bundles.iter().flat_map(|row| table.bundle(&store.archive, row).unwrap().items).collect();
    let mut rename = Rename::new(OLD, NEW).unwrap();
    rename.keep_hashed(&items, &read).unwrap();

    let database = items.iter().find(|i| i.name.ends_with("/shaderdb") && i.resource.is_some()).unwrap();
    let database = read(database.place).unwrap();
    let ground = items.iter().find(|i| i.name.ends_with("/ridge_terrain4k") && i.resource.is_none()).unwrap();
    let mut ground = read(ground.place).unwrap();
    rename.apply(&mut ground);
    let texts = ground.split(|byte| *byte == 0).filter_map(|text| std::str::from_utf8(text).ok());
    let shaders: Vec<&str> = texts.filter(|text| text.to_ascii_lowercase().ends_with("surfaceshader")).collect();
    assert_eq!(shaders.len(), 2, "one for the ground, and one for the holes in it: {shaders:?}");
    for shader in shaders {
        let hash = bytes::name_hash(shader).to_le_bytes();
        assert!(database.windows(hash.len()).any(|word| word == hash), "{shader} is not in the database");
        assert!(items.iter().any(|i| i.name.eq_ignore_ascii_case(shader)), "{shader} is not a file");
    }
}
