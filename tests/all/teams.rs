//! Checks for factions of a map's own.
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use rayon::prelude::*;

use crate::store;
use bf2042_explorer::{archive::{Guid, Toc}, assemble::says, ebx_write::Draft, emblem, menu::text_hash, new_map::{self as teams, make, plan::Plan}, stack::Writer, store::Store};

const FOLDER: &str = "season01/game/levels/mp_ridge";
const STOCK: [&str; 5] = [
    "game/teams/teams_team1vsteam2", "game/teams/bfteamdata_team1", "game/teams/bfteamdata_team2",
    "gamemodes/shared/logic/micasetuplogic", "common/ui/assets/images/misc/flags_us",
];
const FLAG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 9 9"><rect width="9" height="9" fill="#0B5CAD"/><circle cx="4" cy="4" r="2" fill="#fff"/></svg>"##;
const PLAN: &str = r#"{
  "mod_name": "teams", "name": "MP_Teams", "title": "Teams",
  "factions": [
    { "id": "North", "name": "Northern Union", "short": "NU", "emblem": "flag.svg" },
    { "id": "South", "name": "Southern Union", "short": "SU", "emblem": "flag.svg" }
  ],
  "bases": [{ "at": [-20, 10, 0] }, { "at": [20, 10, 0] }],
  "objects": [{ "name": "ground", "shape": { "box": [100, 10, 60] }, "places": [{ "at": [0, 0, 0] }] }]
}"#;

/// The map of the plan, made once for all checks.
fn made(store: &Store) -> PathBuf {
    static MADE: OnceLock<tempfile::TempDir> = OnceLock::new();
    let target = MADE.get_or_init(|| {
        let target = tempfile::tempdir().unwrap();
        std::fs::write(target.path().join("flag.svg"), FLAG).unwrap();
        let plan: Plan = serde_json::from_str(PLAN).unwrap();
        make(store, &plan, target.path(), &Writer::at(&target.path().join("made"))).unwrap();
        target
    });
    target.path().join("made")
}

fn stock(store: &Store, path: &str) -> Draft {
    Draft::parse(&store.read(&store.index.entries[store.find(path, "ebx").unwrap()]).unwrap()).unwrap()
}

fn find(folder: &Path, end: &str) -> PathBuf {
    let mut waiting = vec![folder.to_owned()];
    while let Some(folder) = waiting.pop() {
        for entry in std::fs::read_dir(folder).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                waiting.push(path);
            } else if path.ends_with(end) {
                return path;
            }
        }
    }
    panic!("there is no {end}")
}

fn open(folder: &Path, end: &str) -> Draft {
    Draft::parse(&std::fs::read(find(folder, end)).unwrap()).unwrap()
}

fn imports(file: &Draft) -> Vec<(Guid, Guid)> {
    file.references().into_iter().filter_map(|at| file.imported(at)).collect()
}

fn kind(file: &Draft, object: usize) -> &str {
    file.kind(object).map_or("", |kind| &kind.name)
}

#[test]
fn a_map_has_the_factions_of_its_plan_and_not_the_games() {
    let Some(store) = store() else { return };
    let made = made(store);

    let [teams, setup] = ["teams/teams.ebx", "teams/setup.ebx"].map(|name| open(&made, name));
    let [north, south] = ["teams/north.ebx", "teams/south.ebx"].map(|name| open(&made, name));
    let old: Vec<Draft> = STOCK.iter().map(|path| stock(store, path)).collect();
    let old_ids: HashSet<Guid> = old.iter().map(|file| file.guid()).collect();

    for (name, own) in [("conquestsmall0", &teams), ("mp_ridge", &setup)] {
        for list in ["", "_networkregistry_win32"] {
            let file = open(&made, &format!("{FOLDER}/{name}{list}.ebx"));
            let all = imports(&file);
            assert!(!all.iter().any(|(id, _)| old_ids.contains(id)), "{name}{list} still has a team of the game");
            let ours: Vec<_> = all.iter().filter(|(id, _)| *id == own.guid()).collect();
            assert!(list.is_empty() || name == "mp_ridge" || ours.len() == 3, "{name}{list} has {}", ours.len());
            assert!(!list.is_empty() || !ours.is_empty(), "{name} places ours");
            let known: HashSet<Guid> = (0..own.len()).filter_map(|object| own.object_guid(object)).collect();
            assert!(ours.iter().all(|(_, object)| known.contains(object)), "{name}{list} names an object that is not there");
        }
    }

    let choices = |file: &Draft, object: usize| {
        let at = file.at(object).unwrap();
        let (start, count) = file.list(at + 56).unwrap();
        let all: Vec<Guid> = (0..count).map(|row| file.imported(start + 8 * row).unwrap().0).collect();
        (all, file.imported(at + 64).unwrap().0)
    };
    let placed: Vec<_> = (0..teams.len()).filter(|&object| kind(&teams, object) == "BFTeamEntityData").map(|object| choices(&teams, object)).collect();
    let both = vec![north.guid(), south.guid()];
    assert!(placed.iter().all(|(all, _)| *all == both), "the game can only pick ours");
    assert_eq!(placed.iter().map(|(_, own)| *own).collect::<HashSet<_>>(), both.iter().copied().collect());

    for (team, (old, name)) in [&north, &south].into_iter().zip([(&old[1], "NORTH"), (&old[2], "SOUTH")]) {
        assert_eq!(team.len(), old.len(), "it has all the gear");
        let at = team.at(0).unwrap();
        let text = |field: usize| team.text(team.target(at + field).unwrap()).unwrap();
        let ids = [format!("ID_LOBBY_{name}_ARMY"), format!("ID_GAMEMODE_TEAM_{name}")];
        assert_eq!([text(88), text(96)], ids);
        for id in &ids {
            let hash = text_hash(id).to_le_bytes();
            let known = (at..at + 232).step_by(8).filter_map(|at| team.target(at)).filter(|to| team.read(to + 24, 4).is_ok_and(|four| four == hash));
            assert_eq!(known.count(), 1, "{id} is there as a number");
        }
        assert_ne!(team.read(at + 64, 4).unwrap(), old.read(old.at(0).unwrap() + 64, 4).unwrap());
    }

    let wires = |file: &Draft| file.list(file.at(0).unwrap() + 40).unwrap().1;
    assert_eq!(wires(&setup) + 1, wires(&old[3]), "only the wire to Portal is gone");
    for (name, file) in [("teams", &teams), ("setup", &setup), ("north", &north), ("south", &south)] {
        let needs = file.needs().count() as u64;
        for at in file.references() {
            let word = u64::from_le_bytes(file.read(at, 8).unwrap().try_into().unwrap());
            assert!(word & 1 == 1 && word >> 1 < needs, "{name} refers to nothing at {at}");
        }
        let ids: Vec<Guid> = (1..file.len()).map_while(|object| file.object_guid(object)).collect();
        assert!(ids.is_sorted(), "the game searches {name} by id");
        says(file, 0).unwrap();
    }

    let map = std::fs::read_to_string(made.with_extension("map")).unwrap();
    let texts: Vec<&str> = map.lines().skip(5).collect();
    assert_eq!(texts, ["mods/teams/teams North South", "ID_LOBBY_NORTH_ARMY Northern Union", "ID_GAMEMODE_TEAM_NORTH NU", "ID_LOBBY_SOUTH_ARMY Southern Union", "ID_GAMEMODE_TEAM_SOUTH SU"]);
}

#[test]
fn a_side_can_call_in_what_the_games_sides_can() {
    let Some(store) = store() else { return };
    let made = made(store);
    let sides = |file: &Draft| -> Vec<(u32, usize)> {
        let (start, count) = file.list(file.at(0).unwrap() + 40).unwrap();
        (0..count).map(|row| start + 16 * row).map(|at| (u32::from_le_bytes(file.read(at + 8, 4).unwrap().try_into().unwrap()), file.list(at).unwrap().1)).collect()
    };
    let teams = open(&made, "teams/teams.ebx");
    let named: HashSet<Guid> = imports(&teams).into_iter().map(|(id, _)| id).collect();
    let mut seen = 0;
    for name in ["deployvehicles_mp_default", "reinforcements_mp_default"] {
        let old = stock(store, &format!("common/gameplay/callin/configs/{name}"));
        assert!(!named.contains(&old.guid()), "a match still has the game's {name}");
        let ours = open(&made, &format!("teams/{name}.ebx"));
        seen += usize::from(named.contains(&ours.guid()));
        let change = |(side, count): (u32, usize)| match side {
            0x2cee_ce9c => (teams::faction_number("North"), count),
            0xafd2_90c7 => (teams::faction_number("South"), count),
            other => (other, count),
        };
        assert_eq!(sides(&ours), sides(&old).into_iter().map(change).collect::<Vec<_>>(), "{name}");
    }
    assert_eq!(seen, 2, "both lists are in use");
}

/// The names in the lists of a row, with how likely each is.
fn people(file: &Draft, row: usize, field: usize) -> Vec<(String, f32)> {
    let (start, count) = file.list(row + field).unwrap();
    (0..count).map(|number| start + 16 * number).map(|at| {
        let weight = f32::from_le_bytes(file.read(at + 8, 4).unwrap().try_into().unwrap());
        (file.text(file.target(at).unwrap()).unwrap(), weight)
    }).collect()
}

fn numbers(file: &Draft, field: usize) -> Vec<u32> {
    let (start, count) = file.list(field).unwrap();
    (0..count).map(|number| u32::from_le_bytes(file.read(start + 4 * number, 4).unwrap().try_into().unwrap())).collect()
}

const NAMES: &str = r#"{
  "first": [["KNOCKER", 5], ["A", 1], ["B", 1], ["C", 1]], "middle": [["SGT", 2], ["GEN", 1]], "last": [["TOKUR", 1], ["BAMTOK", 1]],
  "rare": ["TUNG TUNG TUNG SAHUR IV"], "squads": ["Bedugrad", "Port Pentung"]
}"#;

#[test]
fn bots_of_new_factions_get_names_and_the_others_keep_theirs() {
    let Some(store) = store() else { return };
    let old = stock(store, teams::names::BOT_LIST);
    let mut file = old.clone();
    let names: teams::names::Names = serde_json::from_str(NAMES).unwrap();
    for faction in ["North", "South"] {
        assert!(teams::names::add_bots(&mut file, faction, &names).unwrap());
        assert!(!teams::names::add_bots(&mut file, faction, &names).unwrap(), "twice is once");
    }
    let file = Draft::parse(&file.to_bytes()).unwrap();
    says(&file, 0).unwrap();
    let rows = |file: &Draft| { let (start, count) = file.list(file.at(0).unwrap() + 40).unwrap(); (0..count).map(|row| start + 72 * row).collect::<Vec<_>>() };
    let (before, after) = (rows(&old), rows(&file));
    assert_eq!((before.len(), after.len()), (2, 4));
    for (&a, &b) in before.iter().zip(&after) {
        for field in [0, 8, 24, 32, 40, 48, 56] { assert_eq!(people(&old, a, field), people(&file, b, field)); }
        assert_eq!((numbers(&old, a + 16), old.read(a + 64, 8).unwrap()), (numbers(&file, b + 16), file.read(b + 64, 8).unwrap()));
    }
    for (&row, faction) in after[2..].iter().zip(["North", "South"]) {
        assert_eq!(numbers(&file, row + 16), [teams::faction_number(faction)], "and not that of everybody without names");
        assert_eq!([people(&file, row, 48), people(&file, row, 56), people(&file, row, 32)], [names.first.clone(), names.middle.clone(), names.last.clone()]);
        for field in [0, 24] { assert_eq!(people(&file, row, field), [("TUNG TUNG TUNG SAHUR IV".to_owned(), 1.0)]); }
        for field in [8, 40] { assert!(people(&file, row, field).is_empty()); }
        assert_eq!(file.read(row + 64, 8).unwrap(), [0; 8]);
    }
}

#[test]
fn squads_of_new_factions_get_names_and_the_others_keep_theirs() {
    let Some(store) = store() else { return };
    let old = stock(store, teams::names::SQUAD_LIST);
    let mut file = old.clone();
    for faction in ["North", "South"] { assert!(teams::names::add_squads(&mut file, faction).unwrap()); }
    let file = Draft::parse(&file.to_bytes()).unwrap();
    (0..file.len()).for_each(|object| { says(&file, object).unwrap(); });
    let hashes = |file: &Draft, row: usize| -> Vec<[u32; 2]> {
        let (start, count) = file.list(row + 8).unwrap();
        (0..count).map(|number| [0, 8].map(|part| u32::from_le_bytes(file.read(file.target(start + 16 * number + part).unwrap() + 24, 4).unwrap().try_into().unwrap()))).collect()
    };
    let rows = |file: &Draft| { let (start, count) = file.list(file.at(0).unwrap() + 32).unwrap(); (0..count).map(|row| start + 16 * row).collect::<Vec<_>>() };
    let (before, after) = (rows(&old), rows(&file));
    assert_eq!((before.len(), after.len()), (2, 4));
    for (&a, &b) in before.iter().zip(&after) { assert_eq!((numbers(&old, a), hashes(&old, a)), (numbers(&file, b), hashes(&file, b))); }
    let names: teams::names::Names = serde_json::from_str(NAMES).unwrap();
    for (&row, faction) in after[2..].iter().zip(["North", "South"]) {
        assert_eq!(numbers(&file, row), [teams::faction_number(faction)]);
        let texts: Vec<[u32; 2]> = names.texts(faction).map(|(id, _)| [text_hash(&id); 2]).collect();
        let found = hashes(&file, row);
        assert_eq!((found[0], &found[1..]), (texts[0], texts.as_slice()), "each squad finds the words that the server sends");
    }
}

/// The game registers the vehicles of a side from the row with
/// its faction, and a side without one can call in none.
#[test]
fn a_side_has_the_vehicles_of_the_games_sides() {
    let Some(store) = store() else { return };
    let made = made(store);
    let carried = std::fs::read_to_string(made.join("only.files")).unwrap();
    let carried: HashSet<&str> = carried.lines().filter_map(|line| line.split_once(' ')).map(|(_, name)| name).collect();
    let sides = |file: &Draft, field: usize| -> HashMap<u32, Vec<u8>> {
        let (start, count) = file.list(file.at(0).unwrap() + field).unwrap();
        (0..count).map(|row| start + 16 * row).map(|at| {
            let (things, many) = file.list(at).unwrap();
            // some of the game's other factions have nothing
            let size = if many == 0 { 0 } else { bf2042_explorer::assemble::list_at(file, things).unwrap().unwrap().1 };
            (u32::from_le_bytes(file.read(at + 8, 4).unwrap().try_into().unwrap()), file.read(things, size * many).unwrap().to_vec())
        }).collect()
    };
    let mut seen = 0;
    for entry in &store.index.entries {
        let field = match store.class(entry) {
            "KitLimitationGroup" => 48,
            "VeniceVehicleCustomizationCollectionAsset" => 40,
            _ => continue,
        };
        // the neutral one has no sides
        if !carried.contains(entry.path.as_str()) || entry.path.ends_with("_neutral") { continue }
        let (old, ours) = (stock(store, &entry.path), made.join(format!("{}.ebx", entry.path)));
        let ours = Draft::parse(&std::fs::read(ours).expect("a list knows only the game's sides")).unwrap();
        assert_eq!(ours.guid(), old.guid(), "whatever names {} finds ours", entry.path);
        let (old, ours) = (sides(&old, field), sides(&ours, field));
        for (name, game) in [("North", 0x2cee_ce9c), ("South", 0xafd2_90c7)] {
            let things = &ours[&teams::faction_number(name)];
            assert!(!things.is_empty() && *things == old[&game], "{name} in {}", entry.path);
        }
        assert_eq!(ours.len(), old.len());
        seen += 1;
    }
    assert_eq!(seen, 8 + 5, "limits and collections");
}

/// The loading screen has the faction's number, and finds its
/// name and flag in the menu's list.
#[test]
fn the_menu_knows_new_factions_and_keeps_the_others() {
    let Some(store) = store() else { return };
    let made = made(store);
    let rows = |file: &Draft| -> Vec<(u32, u32, [u32; 2], (Guid, Guid), String)> {
        let (start, count) = file.list(file.at(0).unwrap() + 40).unwrap();
        let number = |at: usize| u32::from_le_bytes(file.read(at, 4).unwrap().try_into().unwrap());
        (0..count).map(|row| file.target(start + 8 * row).unwrap()).map(|at| {
            let texts = [40, 56].map(|field| number(file.target(at + field).unwrap() + 24));
            let name = file.text(file.target(at + 32).unwrap()).unwrap();
            (number(at + 64), number(file.list(at + 24).unwrap().0), texts, file.imported(at + 48).unwrap(), name)
        }).collect()
    };
    let mut file = stock(store, "common/ui/static/metadata/uifactiondescriptionmetadata");
    let before = rows(&file);
    for name in ["North", "South"] {
        assert!(teams::add_to_menu(&mut file, "mods/teams/teams", name).unwrap());
        assert!(!teams::add_to_menu(&mut file, "mods/teams/teams", name).unwrap(), "two maps may share a faction");
    }
    let after = rows(&Draft::parse(&file.to_bytes()).unwrap());
    assert_eq!(after[..before.len()], before, "the US and RU are as before");
    assert_eq!(after.len(), before.len() + 2);
    let mark = before[0].0 ^ before[0].1;
    assert!(after.iter().all(|row| row.0 ^ row.1 == mark), "all numbers are made the same way");
    for (row, name) in after[before.len()..].iter().zip(["North", "South"]) {
        let hash = |id: String| text_hash(&id);
        let upper = name.to_uppercase();
        assert_eq!((row.0, row.4.as_str()), (teams::faction_number(name), name));
        assert_eq!(row.2, [hash(format!("ID_LOBBY_{upper}_ARMY")), hash(format!("ID_GAMEMODE_TEAM_{upper}"))]);
        let end = format!("common/ui/static/uistaticbundle.bundle/mods/teams/teams/{}_emblem.ebx", name.to_lowercase());
        let flag = Draft::parse(&std::fs::read(made.join("add").join(end)).unwrap()).unwrap();
        assert_eq!(row.3, (flag.guid(), flag.object_guid(0).unwrap()), "{name}'s flag is in the menu");
    }
}

fn ebx_in(folder: &Path,out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            ebx_in(&path, out);
        } else if path.extension().is_some_and(|end| end == "ebx") {
            out.push(path);
        }
    }
}

/// The level's bundle loads before the mode's, and the game
/// crashes on a reference to what is not there yet.
#[test]
fn what_a_new_file_needs_is_loaded_before_it() {
    let Some(store) = store() else { return };
    let made = made(store);
    let path = store.archive.tables().into_iter().find(|path| path.ends_with("mp_ridge.toc")).unwrap();
    let table = Toc::open(&path).unwrap();
    let order = ["mp_ridge", "gameplay", "conquestsmall0"];
    let mut homes: HashMap<Guid, usize> = HashMap::new();
    let mut ours: Vec<(usize, PathBuf, Draft)> = Vec::new();
    for (place, world) in order.iter().enumerate() {
        let row = table.bundles.iter().find(|row| row.name.ends_with(&format!("/{world}"))).unwrap();
        for item in table.bundle(&store.archive, row).unwrap().items.iter().filter(|item| item.resource.is_none()) {
            let id = Draft::parse(&store.archive.read(item.place).unwrap()).unwrap().guid();
            homes.entry(id).or_insert(place);
        }
        let folder = made.join(format!("add/{FOLDER}/{world}.bundle"));
        let mut files = Vec::new();
        if folder.is_dir() {
            ebx_in(&folder, &mut files);
        }
        ours.extend(files.into_iter().map(|path| {
            let file = Draft::parse(&std::fs::read(&path).unwrap()).unwrap();
            (place, path, file)
        }));
    }
    homes.extend(ours.iter().map(|(place, _, file)| (file.guid(), *place)));
    assert!(ours.iter().any(|(place, _, _)| *place == 2), "the teams are with the mode");
    let name = |id: &Guid| store.index.entries.iter().find(|entry| entry.guid == Some(*id)).map_or("one of ours", |entry| &entry.path);
    let mut late: Vec<String> = Vec::new();
    for (place, path, file) in &ours {
        let needs = imports(file).into_iter().filter(|(id, _)| homes.get(id).is_some_and(|home| home > place));
        late.extend(needs.map(|(id, _)| format!("{} needs {}", path.file_name().unwrap().display(), name(&id))));
    }
    // boxes name one of these, and were seen to work without
    late.retain(|line| !line.contains("common/lodgroups/"));
    assert!(late.is_empty(), "loaded too late: {late:#?}");
}

/// Read a drawing by the layout that ours are written in, and
/// say how many bytes that took.
fn length(data: &[u8]) -> Option<usize> {
    let number = |at: usize| Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?) as usize);
    let mut at = 12;
    for _ in 0..number(8)? {
        for _ in ["inside", "line"] {
            at += if *data.get(at)? == 0 { 1 } else { 5 };
        }
        at += 4 + 4 + 40 + 1 + 16;
        let lines = number(at)?;
        at += 4;
        for _ in 0..lines {
            at += 4 + 8 * number(at)? + 1 + 16;
        }
    }
    Some(at)
}

#[test]
fn our_emblems_are_written_like_the_games() {
    let Some(store) = store() else { return };
    let drawings: Vec<_> = store.index.entries.iter().filter(|entry| store.kind(entry) == "svg").collect();
    let fit = drawings.par_iter().filter(|entry| {
        let data = store.read(entry).unwrap();
        length(&data) == Some(data.len())
    }).count();
    assert!(drawings.len() > 900 && fit + 10 > drawings.len(), "{fit} of {}", drawings.len());
    let ours = emblem::from_svg(FLAG.as_bytes()).unwrap();
    assert_eq!(length(&ours), Some(ours.len()));
}

#[test]
fn a_plan_with_wrong_factions_is_an_error() {
    let good: serde_json::Value = serde_json::from_str(PLAN).unwrap();
    serde_json::from_value::<Plan>(good.clone()).unwrap().check().unwrap();
    for (field, value) in [("id", "South"), ("id", "FactionRUS"), ("id", "a b"), ("name", " "), ("short", "N\nU")] {
        let mut plan = good.clone();
        plan["factions"][0][field] = value.into();
        assert!(serde_json::from_value::<Plan>(plan).unwrap().check().is_err(), "{field} {value:?} was taken");
    }
}
