//! Checks for the engine that match scripts run on, in modes that are not
//! Portal's.
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::store;
use bf2042_explorer::{ebx_write::Draft, kinds, new_map::{make, plan::Plan}, scripting, stack::Writer, store::Store};

const WRAPPER: &str = "mica/gamemodes/modbuilder/logic/modbuilder_objectives_capturepoint";
const ENGINE: &str = "mica/gamemodes/modbuilder/ffa/gm_modbuilder_ffa";
const NAMES: &str = "mica/modbuilder/library/enums/modbuilder_enum_capturepoints";
/// The wrapper's input that says which flag it is.
const WHICH_FLAG: u32 = 0xdab7_45c0;
const WIRES_AT: usize = 40;
const WIRE_SIZE: usize = 32;
const FIELDS_AT: usize = 24;
const FIELD_SIZE: usize = 56;
const FIELD_VALUE_AT: usize = 24;
const FIELD_ID_AT: usize = 52;
const LETTERS: usize = 10;
const FLAGS_IN_SECTOR: usize = 5;

/// Three sectors with 1, 2 and 5 flags: more than Portal has names for in one.
const PLAN: &str = r#"{
  "mod_name": "scripted", "name": "MP_Scrpt", "title": "Scripted", "mode": "ConquestSmall0", "terrain": true, "scripts": true,
  "bases": [{ "at": [-90, 10, 0], "spawns": 4 }, { "at": [90, 10, 0], "spawns": 4 }],
  "sectors": [
    { "zone": [[-110, -50], [-40, -50], [-40, 50], [-110, 50]], "flags": [{ "at": [-60, 10, 0] }] },
    { "zone": [[-40, -50], [20, -50], [20, 50], [-40, 50]], "flags": [{ "at": [-10, 10, -20] }, { "at": [-10, 10, 20] }] },
    { "zone": [[20, -50], [110, -50], [110, 50], [20, 50]], "flags": [
      { "at": [40, 10, -40] }, { "at": [40, 10, -20] }, { "at": [40, 10, 0] }, { "at": [40, 10, 20] }, { "at": [40, 10, 40] }] }
  ],
  "objects": [{ "name": "ground", "shape": { "box": [240, 10, 120] }, "places": [{ "at": [0, 0, 0] }] }]
}"#;

fn read(root: &Path, path: &str) -> Draft {
    let path = root.join(format!("{path}.ebx"));
    Draft::parse(&std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))).unwrap()
}

fn number(file: &Draft, at: usize) -> u32 {
    u32::from_le_bytes(file.read(at, 4).unwrap().try_into().unwrap())
}

fn text(file: &Draft, object: usize, field: &str) -> String {
    file.text(file.target(file.field(object, field).unwrap()).unwrap()).unwrap()
}

/// The names in a list of flags, by the ids that other files use.
fn names(list: &Draft) -> BTreeMap<[u8; 16], String> {
    (1..list.len()).map(|object| (list.object_guid(object).unwrap(), text(list, object, "Name"))).collect()
}

/// The names that a mode tells its wrapped flags, one for each.
fn told(world: &Draft, list: &Draft) -> Vec<String> {
    let names = names(list);
    let interface = (0..world.len()).find(|&object| world.kind(object).unwrap().name == "InterfaceDescriptorData").unwrap();
    let (start, count) = world.list(world.at(interface).unwrap() + FIELDS_AT).unwrap();
    let fields: BTreeMap<u32, usize> = (0..count).map(|row| start + row * FIELD_SIZE).map(|row| (number(world, row + FIELD_ID_AT), row)).collect();
    let (start, count) = world.list(world.at(0).unwrap() + WIRES_AT).unwrap();
    let wires = (0..count).map(|row| start + row * WIRE_SIZE).filter(|row| number(world, row + 20) == WHICH_FLAG);
    let mut out: Vec<String> = wires.map(|wire| {
        let value = world.target(fields[&number(world, wire + 24)] + FIELD_VALUE_AT).unwrap();
        names[&world.imported(value).unwrap().1].clone()
    }).collect();
    out.sort();
    out
}

fn files_placed(store: &Store, file: &Draft) -> Vec<String> {
    let places = (0..file.len()).filter_map(|object| file.imported(file.field(object, "Blueprint").ok()?));
    places.filter_map(|(id, _)| Some(store.index.entries[store.by_guid(&id, kinds::EBX)?].path.clone())).collect()
}

#[test]
fn flags_of_a_stock_map_have_the_names_that_players_see() {
    let Some(store) = store() else { return };
    let target = tempfile::tempdir().unwrap();
    let modes = ["conquestsmall0".to_owned()];
    scripting::overlay(store, "MP_Orbital", &modes, &Writer::at(target.path())).unwrap();
    let mode = "game/levels/mp/mp_orbital/conquestsmall0";
    let list = read(target.path(), &format!("add/{mode}.bundle/{NAMES}"));
    assert_eq!(told(&read(target.path(), mode), &list), ["A1", "A2", "B1", "B2", "C1", "C2"]);
}

#[test]
fn the_same_mod_is_made_every_time() {
    let Some(store) = store() else { return };
    let modes = ["conquestsmall0".to_owned()];
    let made = [(); 2].map(|()| {
        let target = tempfile::tempdir().unwrap();
        scripting::overlay(store, "MP_Orbital", &modes, &Writer::at(target.path())).unwrap();
        let wrapper = format!("add/game/levels/mp/mp_orbital/conquestsmall0.bundle/{WRAPPER}.ebx");
        std::fs::read(target.path().join(wrapper)).unwrap()
    });
    assert!(made[0] == made[1], "players and the server each make their own");
}

#[test]
fn a_mode_that_is_not_there_leaves_the_last_mod_alone() {
    let Some(store) = store() else { return };
    let target = tempfile::tempdir().unwrap();
    std::fs::write(target.path().join("kept"), "").unwrap();
    assert!(scripting::overlay(store, "MP_Orbital", &["nothing0".to_owned()], &Writer::at(target.path())).is_err());
    assert!(target.path().join("kept").exists());
}

#[test]
fn a_new_map_gets_the_engine_only_when_its_plan_says_so() {
    let Some(store) = store() else { return };
    for scripts in [true, false] {
        let mut plan: Plan = serde_json::from_str(PLAN).unwrap();
        plan.scripts = scripts;
        let target = tempfile::tempdir().unwrap();
        make(store, &plan, Path::new("."), &Writer::at(target.path())).unwrap();
        let mode = "season01/game/levels/mp_ridge/conquestsmall0";
        let world = read(target.path(), mode);
        let placed = files_placed(store, &world);
        let wrapped = placed.iter().filter(|path| *path == WRAPPER).count();
        let engines = placed.iter().filter(|path| *path == ENGINE).count();
        let flags = 1 + 2 + 5;
        assert_eq!((engines, wrapped), if scripts { (1, flags) } else { (0, 0) }, "scripts: {scripts}");
        let folder = target.path().join(format!("add/{mode}.bundle"));
        assert_eq!(folder.join(format!("{ENGINE}.ebx")).exists(), scripts);
        if !scripts {
            continue;
        }
        let list = read(target.path(), &format!("add/{mode}.bundle/{NAMES}"));
        assert_eq!(told(&world, &list), ["A1", "B1", "B2", "C1", "C2", "C3", "C4", "C5"]);
        let all: BTreeSet<String> = names(&list).into_values().collect();
        assert_eq!(all.len(), LETTERS * FLAGS_IN_SECTOR);
        for object in 1..list.len() {
            let hash = text(&list, object, "Name").bytes().fold(5381u32, |hash, byte| hash.wrapping_mul(33) ^ byte as u32);
            assert_eq!(number(&list, list.field(object, "NameHash").unwrap()), hash, "as the game's own names have it");
        }
    }
}
