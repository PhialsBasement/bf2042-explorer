//! Checks for writing overlays in the game's own formats.
use crate::store;
use bf2042_explorer::{archive, archives::{self, Archives, Data}, game, kinds, overlay::Overlay, stack};

const BLOCK: usize = 0x1_0000;

#[test]
fn stored_data_reads_back_the_same() {
    for size in [1, 100, BLOCK - 1, BLOCK, BLOCK + 1, 3 * BLOCK + 7] {
        let data: Vec<u8> = (0..size).map(|i| (i * 31 % 251) as u8).collect();
        let stored = archives::store(&data);
        assert_eq!(stored.len(), archives::stored_size(size));
        assert_eq!(archive::inflate(&stored).unwrap(), data);
    }
}

#[test]
fn a_whole_block_is_marked_the_way_the_game_marks_it() {
    // size, marker with the size's top bits, then its low sixteen bits
    let real_header = [0x00, 0x01, 0x00, 0x00, 0x00, 0x71, 0x00, 0x00];
    assert_eq!(archives::store(&vec![7; BLOCK])[..8], real_header);
}

#[test]
fn reading_can_start_at_any_stored_block() {
    let data: Vec<u8> = (0..3 * BLOCK).map(|i| (i / BLOCK) as u8).collect();
    let from = archives::stored_start(2 * BLOCK);
    assert_eq!(archive::inflate(&archives::store(&data)[from..]).unwrap(), data[2 * BLOCK..]);
}

#[test]
fn every_archive_list_in_the_game_matches_its_archives() {
    let Ok(root) = game::find() else {
        eprintln!("skipped: Battlefield 2042 is not installed here");
        return;
    };
    let mut waiting = vec![root.join("Data/Win32/installation")];
    let mut lists = 0;
    while let Some(folder) = waiting.pop() {
        for path in std::fs::read_dir(&folder).unwrap().map(|e| e.unwrap().path()) {
            if path.is_dir() {
                waiting.push(path);
            } else if path.ends_with("cas.digest") {
                lists += 1;
                let sizes = archives::archive_sizes(&std::fs::read(&path).unwrap()).unwrap();
                for (number, size) in sizes.into_iter().enumerate() {
                    let file = folder.join(format!("cas_{number:02}.cas"));
                    let real = std::fs::metadata(&file).map_or(0, |m| m.len());
                    assert_eq!(size as u64, real, "{}", file.display());
                }
            }
        }
    }
    assert!(lists > 0);
    println!("{lists} lists checked");
}

#[test]
fn a_file_no_archive_could_hold_is_refused() {
    let Some(store) = store() else { return };
    let largest_archive = 0x1000_0000; // 256 MB, which no real archive reaches
    let folder = tempfile::tempdir().unwrap();
    let mut overlay = Overlay::new(&store.archive, folder.path()).unwrap();
    assert!(overlay.chunk([1; 16], &vec![0; largest_archive]).is_err());
    assert!(overlay.chunk([1; 16], &[0; 100]).is_ok());
}

#[test]
fn every_kind_is_found_again_from_its_extension() {
    for kind in [None, Some(0x6bde20ba), Some(0x49b156d4), Some(0x42af5937), Some(0x12345678)] {
        let extension = kinds::extension(&kinds::name(kind));
        assert_eq!(kinds::resource(&extension), Some(kind), "{extension}");
    }
    assert_eq!(kinds::resource("exe"), None);
}

#[test]
fn mods_stack_by_name_and_an_underscore_turns_one_off() {
    let folder = tempfile::tempdir().unwrap();
    for name in ["sahur", "_broken", "a-first", ".hidden"] {
        std::fs::create_dir(folder.path().join(name)).unwrap();
    }
    std::fs::write(folder.path().join("notes.txt"), "").unwrap();
    let found = stack::mods(folder.path()).unwrap();
    let names: Vec<_> = found.iter().map(|p| p.file_name().unwrap().to_str().unwrap()).collect();
    assert_eq!(names, ["a-first", "sahur"]);
    assert!(stack::mods(&folder.path().join("nowhere")).unwrap().is_empty());
}

/// A file of zeros, which takes no room on the disk.
fn large_file(path: &std::path::Path, size: u64) {
    std::fs::File::create(path).unwrap().set_len(size).unwrap();
}

#[test]
fn a_file_too_large_for_an_archive_is_named() {
    let Some(store) = store() else { return };
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("tower.chunk");
    large_file(&path, 0x1000_0000);
    let mut made = Archives::new(&store.archive, &folder.path().join("new")).unwrap();
    let error = made.add_all(&[&Data::File(path)]).unwrap_err().to_string();
    assert!(error.contains("tower.chunk"), "{error}");
}

#[test]
fn a_rebuild_keeps_an_archive_whose_files_did_not_change() {
    let Some(store) = store() else { return };
    let folder = tempfile::tempdir().unwrap();
    let (large, small) = (folder.path().join("large"), folder.path().join("small"));
    let worth_keeping = 200 << 20; // bytes, of the 256 MB that an archive holds
    large_file(&large, worth_keeping);
    std::fs::write(&small, "first").unwrap();
    let build = |old: &str, new: &str| {
        let mut made = Archives::new(&store.archive, &folder.path().join(new)).unwrap();
        made.keep(&folder.path().join(old), [large.as_path(), small.as_path()].into_iter()).unwrap();
        let stored = made.add_all(&[&Data::File(large.clone()), &Data::File(small.clone())]).unwrap();
        made.finish(&store.archive).unwrap();
        stored
    };
    let first = build("nothing", "first");
    std::fs::write(&small, "second").unwrap();
    let second = build("first", "second");
    assert_eq!(first[0].place, second[0].place, "the large file stays where it was");
    assert_ne!(first[1].place.cas, second[1].place.cas, "the changed one goes in a new archive");
    let read = |stored: &archives::Stored| {
        let path = folder.path().join("second").join(store.archive.cas_inside(stored.place.cas).unwrap());
        let (start, size) = (stored.place.offset as usize, stored.place.size as usize);
        archive::inflate(&std::fs::read(path).unwrap()[start..start + size]).unwrap()
    };
    assert_eq!(read(&second[1]), b"second");
    assert_eq!(read(&second[0]).len() as u64, worth_keeping);
}
