//! Checks for what the commanders of a map's own factions say.
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::store;
use bf2042_explorer::{ebx_write::Draft, new_map::{briefing, faction_number, make, plan::Plan}, sound, stack::Writer, store::Store};

const FLAG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 9 9"><rect width="9" height="9" fill="#0B5CAD"/></svg>"##;
const PLAN: &str = r#"{
  "mod_name": "voices", "name": "MP_Voice", "title": "Voices",
  "factions": [
    { "id": "North", "name": "North", "short": "N", "emblem": "flag.svg", "briefing": [
      { "sound": "1.wav", "text": "What is\n up." }, { "sound": "2.wav", "text": "North 2" }, { "sound": "3.wav", "text": "North 3" }, { "sound": "4.wav", "text": "North 4" }
    ] },
    { "id": "South", "name": "South", "short": "S", "emblem": "flag.svg", "briefing": [
      { "sound": "5.wav", "text": "South 1" }, { "sound": "6.wav", "text": "South 2" }, { "sound": "7.wav", "text": "South 3" }
    ] }
  ],
  "bases": [{ "at": [-20, 10, 0] }, { "at": [20, 10, 0] }],
  "objects": [{ "name": "ground", "shape": { "box": [100, 10, 60] }, "places": [{ "at": [0, 0, 0] }] }]
}"#;
/// The side, the part, and the recording of each.
const PARTS: [(&str, usize, usize); 7] = [("us", 1, 1), ("us", 2, 2), ("us", 3, 3), ("us", 4, 4), ("ru", 1, 5), ("ru", 2, 6), ("ru", 3, 7)];

fn line(side: &str, number: usize) -> String {
    format!("common/sound/vo/en/conquest/kin-{side}/commander/bf01_vo_en_conquest_kin-{side}_commander_briefing-levelridge-gamemodeconquest-sequence{number:02}_wave_01")
}

/// Each recording is of another length.
fn seconds(recording: usize) -> f32 {
    recording as f32 * 0.5
}

fn tone(recording: usize) -> Vec<i16> {
    (0..(seconds(recording) * 48_000.0) as usize).map(|i| (12_000.0 * (i as f32 * 0.05).sin()) as i16).collect()
}

fn made(store: &Store) -> PathBuf {
    static MADE: OnceLock<tempfile::TempDir> = OnceLock::new();
    let target = MADE.get_or_init(|| {
        let target = tempfile::tempdir().unwrap();
        for (_, _, recording) in PARTS {
            let data: Vec<u8> = tone(recording).iter().flat_map(|sample| sample.to_le_bytes()).collect();
            let head = [b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0".as_slice(), &48_000u32.to_le_bytes(), &96_000u32.to_le_bytes(), &[2, 0, 16, 0], b"data", &(data.len() as u32).to_le_bytes()].concat();
            std::fs::write(target.path().join(format!("{recording}.wav")), [head, data].concat()).unwrap();
        }
        std::fs::write(target.path().join("flag.svg"), FLAG).unwrap();
        let plan: Plan = serde_json::from_str(PLAN).unwrap();
        make(store, &plan, target.path(), &Writer::at(&target.path().join("made"))).unwrap();
        target
    });
    target.path().join("made")
}

fn open(path: PathBuf) -> Draft {
    Draft::parse(&std::fs::read(path).unwrap()).unwrap()
}

fn is_recorded(store: &Store, made: &Path, path: &str, recording: usize) {
    let asset = open(made.join(format!("{path}.ebx")));
    let (start, count) = asset.list(asset.at(0).unwrap() + 32).unwrap();
    assert_eq!(count, 12);
    let row = |number: usize| asset.read(start + 20 * number, 20).unwrap();
    assert!((1..count).all(|number| row(number) == row(0)), "all languages hear it");
    let id = bf2042_explorer::bytes::hex(&row(0)[..16]);
    let chunk = std::fs::read(made.join(format!("loose/chunks/{}/{id}.chunk", &id[..2]))).unwrap();
    assert_eq!(row(0)[16..], (chunk.len() as u32).to_le_bytes());

    // the explorer's own reader finds one whole stream in it
    let streams = sound::split(&chunk);
    assert_eq!((streams.len(), streams[0].len()), (1, chunk.len()));

    let samples = u32::from_be_bytes(chunk[8..12].try_into().unwrap()) & 0x1fff_ffff;
    assert_eq!(samples as usize, tone(recording).len(), "it is the recording of this part");

    let about = std::fs::read(made.join(format!("{path}.sound"))).unwrap();
    let stock = store.read(&store.index.entries[store.find(path, "sound").unwrap()]).unwrap();
    assert_eq!(about.len(), stock.len());
    let places = |data: &[u8], id: &[u8]| (0..data.len() - 16).filter(|&at| data[at..].starts_with(id)).collect::<Vec<_>>();
    let old = Draft::parse(&store.read(&store.index.entries[store.find(path, "ebx").unwrap()]).unwrap()).unwrap();
    let (start, count) = old.list(old.at(0).unwrap() + 32).unwrap();
    let mut named: Vec<usize> = (0..count).flat_map(|number| places(&stock, old.read(start + 20 * number, 16).unwrap())).collect();
    named.sort();
    assert_eq!(named.len(), 12, "the game's description names each language's chunk");
    assert_eq!(places(&about, &row(0)[..16]), named, "and ours has our chunk in all those places");
    let word = |at: usize| u32::from_le_bytes(about[at..at + 4].try_into().unwrap());
    let field = |hash: u32| (0..about.len() - 4).step_by(4).find(|&at| word(at) == hash).unwrap();
    assert_eq!(f32::from_bits(word(field(0x6cfc_ce5b) + 8)), seconds(recording));
    assert_eq!(word(field(0xdc19_107b) + 8) as usize, chunk.len());
}

#[test]
fn each_part_is_a_recording_in_its_place() {
    let Some(store) = store() else { return };
    let made = made(store);
    for (side, number, recording) in PARTS { is_recorded(store, &made, &line(side, number), recording); }
    for (side, lines) in [("us", 4), ("ru", 3)] {
        let path = format!("common/sound/vo/wavebanks/gamemodes/bf01_vo_wavebanks_gamemodes_conquest-kin-{side}_bank_01");
        let old = Draft::parse(&store.read(&store.index.entries[store.find(&path, "ebx").unwrap()]).unwrap()).unwrap();
        let count = |file: &Draft| { let (start, count) = file.list(file.at(0).unwrap() + 32).unwrap(); (0..count).map(|row| file.imported(start + 8 * row).unwrap().0).collect::<Vec<_>>() };
        let is_ours = |id: &[u8; 16]| store.index.entries.iter().any(|entry| entry.guid == Some(*id) && entry.path.contains("briefing-levelridge-"));
        let (old, new) = (count(&old), count(&open(made.join(format!("{path}.ebx")))));
        let ours: Vec<[u8; 16]> = (1..=lines).map(|number| store.index.entries[store.find(&line(side, number), "ebx").unwrap()].guid.unwrap()).collect();
        let mut found: Vec<[u8; 16]> = new.iter().filter(|id| is_ours(id)).copied().collect();
        found.sort_by_key(|id| ours.iter().position(|own| own == id));
        assert_eq!(found, ours, "{side} has its own parts and none of the stock map's");
        assert_eq!(new.iter().filter(|id| !is_ours(id)).collect::<Vec<_>>(), old.iter().filter(|id| !is_ours(id)).collect::<Vec<_>>(), "all else that the commander says stays");
    }
}

#[test]
fn subtitles_belong_to_this_map_alone() {
    let Some(store) = store() else { return };
    let made = made(store);
    let map = std::fs::read_to_string(made.with_extension("map")).unwrap();
    let texts: Vec<(&str, &str)> = map.lines().filter_map(|line| line.split_once(' ')).filter(|(id, _)| id.contains("BRIEFING")).collect();
    assert_eq!(texts.iter().map(|(_, words)| *words).collect::<Vec<_>>(), ["What is up.", "North 2", "North 3", "North 4", "South 1", "South 2", "South 3"]);
    for ((side, number, _), (id, _)) in PARTS.iter().zip(texts) {
        let about = std::fs::read(made.join(format!("{}.sound", line(side, *number)))).unwrap();
        assert!(about.ends_with(format!("{id}\0").as_bytes()), "the line asks for {id}");
    }
    let other = line("us", 1).replace("levelridge", "levelofour");
    assert!(!store.index.entries.iter().any(|entry| entry.path == other));
}

#[test]
fn this_map_always_has_a_briefing_of_its_own() {
    let Some(store) = store() else { return };
    let levels = open(made(store).join("common/sound/vo/lobby/bf01_vo_levelid_prefab.ebx"));
    let of_kind = |kind: &str| (0..levels.len()).find(|&object| levels.kind(object).is_some_and(|known| known.name == kind)).unwrap();
    let pick = of_kind("PropertySelectEntityData");
    let word = |at: usize| u32::from_le_bytes(levels.read(at, 4).unwrap().try_into().unwrap());
    let numbers = |name: &str| -> Vec<u32> {
        let (start, count) = levels.list(levels.field(pick, name).unwrap()).unwrap();
        (0..count).map(|row| word(start + 4 * row)).collect()
    };
    let (events, inputs) = (numbers("InputEventHashes"), numbers("InputPropertyHashes"));
    let wires = |field: usize| -> Vec<usize> {
        let (start, count) = levels.list(levels.at(0).unwrap() + field).unwrap();
        (0..count).map(|row| start + 32 * row).filter(|row| levels.target(row + 8) == levels.at(pick).ok()).collect()
    };
    // each outcome, known name or not, leads to our number
    assert!(wires(64).len() > inputs.len() - 1, "one for each name, and one for no name");
    for event in wires(64) {
        let input = inputs[events.iter().position(|known| *known == word(event + 20)).unwrap()];
        let value = wires(40).into_iter().find(|wire| word(wire + 20) == input).unwrap();
        let from = (0..levels.len()).find(|&object| levels.at(object).ok() == levels.target(value)).unwrap();
        assert_eq!(levels.kind(from).unwrap().name, "EnumEntityData", "and not to what the game's logic gives it");
        assert_eq!(word(levels.field(from, "Value").unwrap()), 5);
    }
}

#[test]
fn new_factions_have_a_voice_and_the_others_keep_theirs() {
    let Some(store) = store() else { return };
    let old = Draft::parse(&store.read(&store.index.entries[store.find(briefing::VOICE_LIST, "ebx").unwrap()]).unwrap()).unwrap();
    let mut file = old.clone();
    for (side, faction) in ["North", "South"].iter().enumerate() {
        assert!(briefing::add_voice(&mut file, faction, side).unwrap());
        assert!(!briefing::add_voice(&mut file, faction, side).unwrap(), "twice is once");
    }
    let file = Draft::parse(&file.to_bytes()).unwrap();
    let voices = |file: &Draft| -> Vec<[u32; 2]> {
        let (start, count) = file.list(file.at(0).unwrap() + 128).unwrap();
        (0..count).map(|row| [0, 4].map(|part| u32::from_le_bytes(file.read(start + 8 * row + part, 4).unwrap().try_into().unwrap()))).collect()
    };
    let mut expected = voices(&old);
    expected.extend([[faction_number("North"), 1], [faction_number("South"), 2]]);
    assert_eq!(voices(&file), expected);
}
