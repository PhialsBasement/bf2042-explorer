//! Checks for soldiers of a faction's own.
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::store;
use bf2042_explorer::{archive::{Guid, Toc}, assemble::says, ebx_write::Draft, mesh::Mesh, new_map::{make, plan::Plan}, stack::Writer, store::Store};

const FOLDER: &str = "season01/game/levels/mp_ridge";
const WORLDS: [&str; 3] = ["mp_ridge", "gameplay", "conquestsmall0"];
const FLAG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 9 9"><rect width="9" height="9" fill="#0B5CAD"/></svg>"##;
const TEMPLATE: &str = "cd_gra_ger_assaultpf_gra_ger_assault_body_01_bundle_";
const MODELS: [&str; 4] = ["body0.glb", "body3.glb", "bat.glb", "triple_t.png"];

/// A map whose two sides have the same model.
fn made(store: &Store) -> PathBuf {
    static MADE: OnceLock<tempfile::TempDir> = OnceLock::new();
    let target = MADE.get_or_init(|| {
        let target = tempfile::tempdir().unwrap();
        std::fs::write(target.path().join("flag.svg"), FLAG).unwrap();
        for name in MODELS {
            std::fs::copy(Path::new("examples/sahur/model").join(name), target.path().join(name)).unwrap();
        }
        let side = |id: &str| serde_json::json!({
            "id": id, "name": id, "short": id, "emblem": "flag.svg",
            "soldier": { "bodies": ["body0.glb", "body3.glb"], "arms": "body3.glb", "picture": "triple_t.png", "carries": { "model": "bat.glb", "bone": "Spine2" } }
        });
        let plan: Plan = serde_json::from_value(serde_json::json!({
            "mod_name": "troops", "name": "MP_Troop", "title": "Troops",
            "factions": [side("North"), side("South")],
            "bases": [{ "at": [-20, 10, 0] }, { "at": [20, 10, 0] }],
            "objects": [{ "name": "ground", "shape": { "box": [100, 10, 60] }, "places": [{ "at": [0, 0, 0] }] }]
        })).unwrap();
        make(store, &plan, target.path(), &Writer::at(&target.path().join("made"))).unwrap();
        target
    });
    target.path().join("made")
}

fn files(folder: &Path, end: &str) -> Vec<PathBuf> {
    let (mut out, mut waiting) = (Vec::new(), vec![folder.to_owned()]);
    while let Some(folder) = waiting.pop() {
        for path in std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path()) {
            if path.is_dir() { waiting.push(path) } else if path.to_string_lossy().ends_with(end) { out.push(path) }
        }
    }
    out.sort();
    out
}

fn open(path: &Path) -> Draft {
    Draft::parse(&std::fs::read(path).unwrap()).unwrap()
}

fn imports(file: &Draft) -> Vec<(Guid, Guid)> {
    file.references().into_iter().filter_map(|at| file.imported(at)).collect()
}

fn of_kind<'a>(file: &'a Draft, kind: &'a str) -> impl Iterator<Item = usize> + 'a {
    (0..file.len()).filter(move |&object| file.kind(object).is_some_and(|known| known.name == kind))
}

/// The folder of a soldier's bundle, by its name in the map.
fn bundle(made: &Path, name: &str) -> PathBuf {
    made.join(format!("add/{name}.bundle"))
}

/// The bundles that a character names.
fn bundles_of(character: &Draft) -> Vec<String> {
    let texts = of_kind(character, "DefinitionMesh").flat_map(|object| [64, 192].map(|field| (object, field)));
    texts.filter_map(|(object, field)| {
        let text = character.text(character.target(character.at(object).unwrap() + field)?).unwrap();
        (!text.is_empty()).then_some(text)
    }).collect()
}

fn character(made: &Path, name: &str) -> Draft {
    open(&made.join(format!("add/{FOLDER}/mp_ridge.bundle/{FOLDER}/soldiers/{name}.ebx")))
}

/// Menus lose classes and loadouts when a player's kit is any
/// other than the game's.
#[test]
fn players_have_the_games_own_kits() {
    let Some(store) = store() else { return };
    let made = made(store);
    for (name, stock) in [("north", "team1"), ("south", "team2")] {
        let team = open(&files(&made.join("add"), &format!("teams/{name}.ebx"))[0]);
        let entry = &store.index.entries[store.find(&format!("game/teams/bfteamdata_{stock}"), "ebx").unwrap()];
        let stock = Draft::parse(&store.read(entry).unwrap()).unwrap();
        let kits = |file: &Draft| -> Vec<(Guid, Guid)> {
            let (start, count) = file.list(file.at(0).unwrap() + 56).unwrap();
            (0..count).map(|row| file.imported(start + 8 * row).unwrap()).collect()
        };
        assert_eq!((kits(&team).len(), kits(&team)), (14, kits(&stock)));
        for field in [216, 224] {
            let of = |file: &Draft| file.imported(file.at(0).unwrap() + field);
            assert_eq!(of(&team), of(&stock), "{name} can be told what to wear");
        }
    }
}

/// Goes the way of the game's code: from what a team is told to
/// wear to its mark, the preset with that, and the bundles.
#[test]
fn every_specialist_can_be_either_soldier() {
    let Some(store) = store() else { return };
    let made = made(store);
    let stock = |path: &str| Draft::parse(&store.read(&store.index.entries[store.find(path, "ebx").unwrap()]).unwrap()).unwrap();
    let rows = stock("heroes/_shared/soldiervisualcustomizationoverrides");
    let names = stock("heroes/_shared/soldiervisualcustomizationoverridecategories");
    // what the backend sends, by the order of the teams
    let marks = [(1i32, "north"), (2, "south")].map(|(number, side)| {
        let (start, count) = rows.list(rows.at(0).unwrap() + 32).unwrap();
        let row = (0..count).map(|row| start + 16 * row).find(|&at| {
            let category = names.number_of(&rows.imported(at).unwrap().1).unwrap();
            // the number that the game's code compares
            names.read(names.at(category).unwrap() + 40, 4).unwrap() == number.to_le_bytes()
        }).unwrap();
        (rows.imported(rows.list(row + 8).unwrap().0).unwrap(), side)
    });
    let specialists: Vec<PathBuf> = files(&made, ".ebx").into_iter().filter(|path| path.to_string_lossy().contains("characters/heroes/") && !path.to_string_lossy().contains(".bundle")).collect();
    assert_eq!(specialists.len(), 14);
    for path in specialists {
        let file = open(&path);
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        let (start, count) = file.list(file.at(0).unwrap() + 32).unwrap();
        let object_at = |at: usize| (0..file.len()).find(|&object| file.at(object).unwrap() == at);
        for (mark, side) in &marks {
            let worn: Vec<usize> = (0..count).map(|row| file.target(start + 8 * row).unwrap()).filter(|preset| {
                let Some(tags) = file.target(preset + 24).filter(|to| object_at(*to).is_some()) else { return false };
                let (start, count) = file.list(tags + 24).unwrap();
                (0..count).any(|row| file.imported(start + 8 * row) == Some(*mark))
            }).collect();
            let [preset] = worn[..] else { panic!("{name} has {} looks for {side}", worn.len()) };
            let unlock = file.imported(preset + 32).unwrap();
            let (others, count) = file.list(preset + 40).unwrap();
            assert_eq!((count, file.imported(others)), (1, Some(unlock)), "one look covers all of {name}");
            let look = of_kind(&file, "DefinitionMesh").map(|object| file.at(object).unwrap()).find(|at| file.list(at + 272).is_ok_and(|(start, count)| count > 0 && file.imported(start) == Some(unlock))).unwrap();
            let bundle = |field: usize| file.text(file.target(look + field).unwrap()).unwrap();
            let ours = |part: &str| format!("season01/game/levels/mp_troop/soldiers/{side}_{part}");
            assert_eq!([bundle(64), bundle(192)], [ours("own"), ours("body")], "{name}");
            assert!(file.target(look + 128).is_none(), "{name} has no hair of its own");
        }
        (0..file.len()).for_each(|object| { says(&file, object).unwrap(); });
    }
}

#[test]
fn every_bot_of_a_team_is_its_own_soldier() {
    let Some(store) = store() else { return };
    let made = made(store);
    let known: HashMap<Guid, PathBuf> = files(&made.join("add"), ".ebx").into_iter().filter(|path| !path.to_string_lossy().contains("bytecode")).map(|path| (open(&path).guid(), path)).collect();
    let mut all = HashSet::new();
    for name in ["north", "south"] {
        let team = open(&files(&made.join("add"), &format!("teams/{name}.ebx"))[0]);
        let ours = character(&made, name);
        let mut kits = 0;
        let (start, count) = team.list(team.at(0).unwrap() + 184).unwrap();
        for row in 0..count {
            let (kit, _) = team.imported(start + 8 * row).unwrap();
            let kit = open(known.get(&kit).expect("a kit is one of the game's"));
            let at = kit.at(0).unwrap();
            assert_eq!(kit.read(at + 112, 4).unwrap(), [0; 4], "the first and only soldier of the list");
            let (list, object) = kit.imported(at + 80).unwrap();
            let list = open(&known[&list]);
            assert_eq!(list.object_guid(0), Some(object));
            let (rows, count) = list.list(list.at(0).unwrap() + 32).unwrap();
            assert_eq!((count, list.imported(rows).unwrap()), (1, (ours.guid(), ours.object_guid(0).unwrap())));
            kits += 1;
        }
        assert_eq!(kits, 4, "{name} has a bot for each class");
        all.extend(bundles_of(&ours));
    }
    assert_eq!(all.len(), 6, "each side has three bundles of its own");
}

/// As with teams: a reference to what is not loaded yet is a
/// crash. A soldier's bundle comes after the level's.
#[test]
fn a_soldiers_bundle_has_what_it_needs() {
    let Some(store) = store() else { return };
    let made = made(store);
    let carried = std::fs::read_to_string(made.join("only.files")).unwrap();
    let carried: HashSet<&str> = carried.lines().filter_map(|line| line.split_once(' ')).map(|(_, name)| name).collect();
    let names: HashMap<Guid, &str> = store.index.entries.iter().filter_map(|entry| Some((entry.guid?, entry.path.as_str()))).collect();
    let level: HashSet<Guid> = files(&bundle(&made, &format!("{FOLDER}/mp_ridge")), ".ebx").iter().map(|path| open(path).guid()).collect();
    let in_start = |name: &str| ["bf01_system_voiceoversystem", "defaultcategorizationtags"].iter().any(|end| name.ends_with(end));
    for side in ["north", "south"] {
        for name in bundles_of(&character(&made, side)) {
            let folder = bundle(&made, &name);
            assert!(folder.join("new.bundle").exists(), "{name} is a bundle of the map");
            let all: Vec<(PathBuf, Draft)> = files(&folder, ".ebx").into_iter().map(|path| { let file = open(&path); (path, file) }).collect();
            let inside: HashSet<Guid> = all.iter().map(|(_, file)| file.guid()).collect();
            for (path, file) in &all {
                for (id, _) in imports(file) {
                    let stock = names.get(&id).copied().unwrap_or("?");
                    let is_there = inside.contains(&id) || level.contains(&id) || carried.contains(stock) || in_start(stock);
                    assert!(is_there, "{} needs {stock}", path.display());
                    assert!(!stock.contains("grafton"), "{} names another soldier's {stock}", path.display());
                }
                (0..file.len()).for_each(|object| { says(file, object).unwrap(); });
            }
            assert!(all.iter().any(|(path, _)| path.ends_with(format!("{name}.ebx"))), "{name} has a file of its name");
        }
    }
    for path in files(&bundle(&made, &format!("{FOLDER}/mp_ridge")), ".ebx").into_iter().filter(|path| path.to_string_lossy().contains("/soldiers/")) {
        for (id, _) in imports(&open(&path)) {
            let stock = names.get(&id).copied().unwrap_or("?");
            assert!(level.contains(&id) || carried.contains(stock) || in_start(stock), "{} needs {stock}", path.display());
        }
    }
}

/// The game makes a list with room for all meshes of a look, and
/// writes each where its bundle says. It does not check that.
#[test]
fn every_mesh_has_room_in_its_look() {
    let Some(store) = store() else { return };
    let made = made(store);
    let characters = files(&made, ".ebx").into_iter().filter(|path| {
        let path = path.to_string_lossy();
        path.contains("characters/heroes/") && !path.contains(".bundle") || path.contains("mp_ridge.bundle/") && path.contains("mp_ridge/soldiers/")
    });
    let skeleton = store.index.entries[store.find("characters/_soldier/_soldierskeleton", "ebx").unwrap()].guid;
    let mut checked = 0;
    for path in characters {
        let file = open(&path);
        for look in of_kind(&file, "DefinitionMesh").map(|object| file.at(object).unwrap()) {
            let room = u32::from_le_bytes(file.read(look + 332, 4).unwrap().try_into().unwrap());
            let mut places = HashSet::new();
            for name in [64, 192].into_iter().filter_map(|field| file.text(file.target(look + field)?).ok()).filter(|name| name.contains("/soldiers/")) {
                let name = name.replace("mp_troop", "mp_ridge");
                let placed = open(&bundle(&made, &name).join(format!("{name}.ebx")));
                let shown = of_kind(&placed, "DataContainerCollectionBlueprint").next().unwrap();
                let (start, count) = placed.list(placed.at(shown).unwrap() + 104).unwrap();
                for row in 0..count {
                    let mesh = placed.target(start + 8 * row).unwrap();
                    let place = u32::from_le_bytes(placed.read(mesh + 168, 4).unwrap().try_into().unwrap());
                    assert!(place < room, "{name} puts a mesh at {place}, and {} has room for {room}", path.display());
                    assert!(places.insert(place), "{name} has two meshes at {place}");
                    checked += 1;
                }
            }
            if places.is_empty() { continue }
            // as with all 748 looks that the game has
            assert_eq!(places.len() as u32, room, "{} has an empty place", path.display());
            for field in [232, 248] {
                assert_eq!(file.list(look + field).unwrap().1 as u32, room, "{}", path.display());
            }
            // the game follows the second half of each row, also
            // where nothing is in the list that it leads to
            let (start, _) = file.list(look + 248).unwrap();
            for row in 0..room as usize {
                assert!(file.target(start + 16 * row + 8).is_some(), "{} row {row} leads nowhere", path.display());
                // a mark would hide it, such as without a wingsuit
                assert_eq!(file.list(start + 16 * row).unwrap().1, 0, "{} row {row} has a mark", path.display());
            }
            // and each mesh has a whole row about its skeleton
            let (start, _) = file.list(look + 232).unwrap();
            for row in 0..room as usize {
                let named = file.imported(start + 96 * row + 80).map(|(id, _)| id);
                assert_eq!(named, skeleton, "{} row {row} has no skeleton", path.display());
            }
        }
    }
    // both sides' three for each specialist, and a bot's four
    assert_eq!(checked, 2 * (14 * 3 + 4));
}

/// The game crashes on a shader that is not there.
#[test]
fn no_shader_of_a_soldier_is_left_out() {
    let Some(store) = store() else { return };
    let made = made(store);
    let carried = std::fs::read_to_string(made.join("only.files")).unwrap();
    let carried: HashSet<&str> = carried.lines().filter_map(|line| line.split_once(' ')).map(|(_, name)| name).collect();
    let path = store.archive.tables().into_iter().find(|path| path.ends_with("characters.toc")).unwrap();
    let table = Toc::open(&path).unwrap();
    for (like, part) in [("3p", "body"), ("3p", "head"), ("1p", "own")] {
        let row = table.bundles.iter().find(|row| row.name.ends_with(&format!("{TEMPLATE}{like}"))).unwrap();
        let folder = bundle(&made, &format!("{FOLDER}/soldiers/north_{part}"));
        for item in table.bundle(&store.archive, row).unwrap().items {
            // what is a soldier's own, and the cloth it wears
            if item.name.contains("grafton") || item.name.starts_with(TEMPLATE) { continue }
            let kind = bf2042_explorer::kinds::extension(&bf2042_explorer::kinds::name(item.resource));
            assert!(carried.contains(item.name.as_str()) || folder.join(format!("{}.{kind}", item.name)).exists(), "{part} lacks {kind} {}", item.name);
        }
    }
}

#[test]
fn a_soldier_is_drawn_with_our_model() {
    let Some(store) = store() else { return };
    let made = made(store);
    let chunks: HashMap<String, PathBuf> = files(&made, ".chunk").into_iter().map(|path| (path.file_stem().unwrap().to_string_lossy().into_owned(), path)).collect();
    let mut seen = 0;
    for path in files(&made.join("add"), "mesh.mesh").into_iter().filter(|path| path.to_string_lossy().contains("soldiers/north")) {
        let mesh = Mesh::parse(&std::fs::read(&path).unwrap()).unwrap();
        assert!(mesh.name.starts_with("mods/troops/soldiers/north_"), "{}", mesh.name);
        for (level, lod) in mesh.lods.iter().enumerate() {
            let data = std::fs::read(&chunks[&bf2042_explorer::bytes::hex(&lod.chunk)]).unwrap();
            let shapes = lod.shapes_in(&data).unwrap();
            let triangles: usize = shapes.iter().map(|shape| shape.indices.len() / 3).sum();
            let points = || shapes.iter().flat_map(|shape| &shape.positions);
            if triangles <= lod.sections.len() { continue }
            seen += 1;
            let tall = points().map(|at| at[1]).fold(f32::MIN, f32::max) - points().map(|at| at[1]).fold(f32::MAX, f32::min);
            assert!((0.2..2.3).contains(&tall), "{} level {level} is {tall} m tall", mesh.name);
        }
    }
    assert_eq!(seen, 5 + 1, "a body at five levels, and the arms");
}

#[test]
fn a_level_lists_its_soldiers() {
    let Some(store) = store() else { return };
    let made = made(store);
    for list in ["networkregistry", "unlocks"] {
        let file = open(&made.join(format!("{FOLDER}/{}_{list}_win32.ebx", WORLDS[0])));
        let all: HashSet<(Guid, Guid)> = imports(&file).into_iter().collect();
        for name in ["north", "south"] {
            let ours = character(&made, name);
            let owned = of_kind(&ours, "OwnedUnlockAsset").next().unwrap();
            assert!(all.contains(&(ours.guid(), ours.object_guid(owned).unwrap())), "{list} lacks the unlock of {name}");
        }
    }
}
