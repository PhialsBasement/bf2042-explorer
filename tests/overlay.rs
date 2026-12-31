//! Checks for writing overlays in the game's own formats.
use bf2042_explorer::{archive, game, kinds, overlay, stack};

const BLOCK: usize = 0x1_0000;

#[test]
fn stored_data_reads_back_the_same() {
    for size in [1, 100, BLOCK - 1, BLOCK, BLOCK + 1, 3 * BLOCK + 7] {
        let data: Vec<u8> = (0..size).map(|i| (i * 31 % 251) as u8).collect();
        let stored = overlay::store(&data);
        assert_eq!(stored.len(), overlay::stored_size(size));
        assert_eq!(archive::inflate(&stored).unwrap(), data);
    }
}

#[test]
fn a_whole_block_is_marked_the_way_the_game_marks_it() {
    // size, marker with the size's top bits, then its low sixteen bits
    let real_header = [0x00, 0x01, 0x00, 0x00, 0x00, 0x71, 0x00, 0x00];
    assert_eq!(overlay::store(&vec![7; BLOCK])[..8], real_header);
}

#[test]
fn reading_can_start_at_any_stored_block() {
    let data: Vec<u8> = (0..3 * BLOCK).map(|i| (i / BLOCK) as u8).collect();
    let from = overlay::stored_start(2 * BLOCK);
    assert_eq!(archive::inflate(&overlay::store(&data)[from..]).unwrap(), data[2 * BLOCK..]);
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
                let sizes = overlay::archive_sizes(&std::fs::read(&path).unwrap()).unwrap();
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
    let largest_archive = 0x1000_0000; // 256 MB, which no real archive reaches
    let mut overlay = overlay::Overlay::default();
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
