//! Checks against the installed game. Skipped, with a note, without it.
use std::sync::OnceLock;

use bf2042_explorer::{export, export::Form, game, index::Entry, kinds, mesh::Mesh, sound, store::Store, texture::Texture};

const BODY: &str = "characters/heroes/charlie/body/body_01/charlie_body_01_mesh";
const HANDS: &str = "characters/heroes/charlie/body/body_01/textures/t_charlie_body_01_hands_cs";
const JINGLE: &str = "common/sound/ui/eor/bf01_ui_eor_transition-potm3_wave_01";

fn store() -> Option<&'static Store> {
    static STORE: OnceLock<Option<Store>> = OnceLock::new();
    STORE
        .get_or_init(|| {
            if game::find().is_err() {
                eprintln!("skipped: Battlefield 2042 is not installed here");
                return None;
            }
            Some(Store::open(&|_| {}).expect("the game should open"))
        })
        .as_ref()
}

fn entry(store: &'static Store, path: &str, kind: &str) -> &'static Entry {
    &store.index.entries[store.find(path, kind).expect("file should be in the index")]
}

#[test]
fn every_bundle_and_data_file_was_read() {
    let Some(store) = store() else { return };
    assert_eq!(store.index.failed_bundles, 0);
    assert_eq!(store.index.unread_ebx, 0);
}

#[test]
fn search_needs_every_word_and_ignores_case() {
    let Some(store) = store() else { return };
    let found = store.search("CHARLIE_body_01 skinnedmeshasset", None);
    assert!(!found.is_empty());
    for file in found {
        let entry = &store.index.entries[file];
        assert!(entry.path.contains("charlie_body_01"));
        assert_eq!(store.class(entry), "SkinnedMeshAsset");
    }
}

#[test]
fn chunks_stay_out_of_searches_by_name() {
    let Some(store) = store() else { return };
    let found = store.search("a", None);
    assert!(found.iter().all(|&i| store.kind(&store.index.entries[i]) != kinds::CHUNK));
}

#[test]
fn a_folder_holds_everything_below_it() {
    let Some(store) = store() else { return };
    let everything = store.files_under(0).len();
    assert_eq!(everything, store.index.entries.len());
}

#[test]
fn a_character_decodes_inside_its_own_box() {
    let Some(store) = store() else { return };
    let mesh = Mesh::parse(&store.read(entry(store, BODY, kinds::MESH)).unwrap()).unwrap();
    let slack = 0.05; // metres; positions are stored in half precision
    assert!(mesh.skinned);
    for shape in mesh.lods[0].shapes(store).unwrap() {
        for p in &shape.positions {
            assert!((0..3).all(|k| p[k] >= mesh.low[k] - slack && p[k] <= mesh.high[k] + slack));
        }
        for weights in &shape.weights {
            assert!((weights.iter().sum::<f32>() - 1.0).abs() < 0.001);
        }
    }
}

#[test]
fn a_texture_decodes_to_its_stated_size() {
    let Some(store) = store() else { return };
    let raw = store.read(entry(store, HANDS, kinds::TEXTURE)).unwrap();
    let (texture, data) = Texture::load(store, &raw).unwrap();
    let picture = texture.picture(&data, 0).unwrap();
    assert_eq!((picture.width(), picture.height()), (2048, 2048));
    assert!(texture.picture(&data, texture.slices).is_err());
}

#[test]
fn a_sound_decodes_to_a_wav() {
    let Some(store) = store() else { return };
    let (clips, _) = sound::load(store, JINGLE).unwrap();
    assert!(sound::wav(&clips[0]).unwrap().starts_with(b"RIFF"));
}

#[test]
fn startup_scripts_are_decrypted() {
    let Some(store) = store() else { return };
    let script = store.read(entry(store, "initfs/scripts/server/server.lua", kinds::STARTUP)).unwrap();
    assert!(String::from_utf8(script).unwrap().contains("Server_LoadLevel"));
}

#[test]
fn exports_keep_the_path_and_stay_in_the_folder() {
    let Some(store) = store() else { return };
    let folder = tempfile::tempdir().unwrap();
    let texture = entry(store, HANDS, kinds::TEXTURE);
    let files = export::save(store, texture, folder.path(), Form::Converted).unwrap();
    assert!(files.iter().any(|f| *f == folder.path().join(format!("{HANDS}.png"))));

    let mut hostile = texture.clone();
    hostile.path = "../outside".to_owned();
    assert!(export::save(store, &hostile, folder.path(), Form::Raw).is_err());
}
