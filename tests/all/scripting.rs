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

/// The ids on a file's interface: of its values, and of events in and out.
fn ways(file: &Draft) -> [BTreeSet<u32>; 3] {
    let at = file.at((0..file.len()).find(|&object| file.kind(object).unwrap().name == "InterfaceDescriptorData").unwrap()).unwrap();
    [(FIELDS_AT, FIELD_SIZE, FIELD_ID_AT), (40, 4, 0), (48, 4, 0)].map(|(list, size, id)| {
        let (start, count) = file.list(at + list).unwrap_or_default();
        (0..count).map(|row| number(file, start + row * size + id)).collect()
    })
}

/// How many wires lead to or from objects with `inner` as their blueprint. Each
/// has to end at something that `inner` has.
fn checked_wires(file: &Draft, blueprint: [u8; 16], inner: &Draft) -> usize {
    let [values, events_in, events_out] = ways(inner);
    let is_it = |object: &usize| file.field(*object, "Blueprint").ok().and_then(|at| file.imported(at)).is_some_and(|(id, _)| id == blueprint);
    let places: Vec<usize> = (0..file.len()).filter(is_it).map(|object| file.at(object).unwrap()).collect();
    let mut count = 0;
    for (list, known_in, known_out) in [(40, &values, &values), (64, &events_in, &events_out)] {
        let (start, rows) = file.list(file.at(0).unwrap() + list).unwrap_or_default();
        for row in (0..rows).map(|row| start + row * WIRE_SIZE) {
            for (end, id_at, known) in [(8, 20, known_in), (0, 24, known_out)] {
                if file.target(row + end).is_some_and(|to| places.contains(&to)) {
                    let id = number(file, row + id_at);
                    assert!(known.contains(&id), "a wire ends at {id:08x}, which is not there");
                    count += 1;
                }
            }
        }
    }
    count
}

/// Flags of every mode are made around the same one, so none of this is about
/// a mode by name.
#[test]
fn flags_of_any_mode_are_joined_to_the_engine() {
    let Some(store) = store() else { return };
    let stock = |path: &str| Draft::parse(&store.read(&store.index.entries[store.find(path, kinds::EBX).unwrap()]).unwrap()).unwrap();
    for (mode, flag) in [("conquestsmall0", "gamemodes/conquest/level/gmo_conquest_objective_capture"), ("breakthrough0", "gamemodes/breakthrough/level/gmo_breakthrough_objective_capture")] {
        let target = tempfile::tempdir().unwrap();
        let given = scripting::overlay(store, "MP_Orbital", &[mode.to_owned()], &Writer::at(target.path())).unwrap();
        let bundle = format!("game/levels/mp/mp_orbital/{mode}");
        let wrapper = read(target.path(), &format!("add/{bundle}.bundle/{WRAPPER}"));
        let changed = target.path().join(format!("{flag}.ebx")).exists();
        let flag = if changed { read(target.path(), flag) } else { stock(flag) };
        let inside = checked_wires(&wrapper, flag.guid(), &flag);
        let [_, events_in, _] = ways(&flag);
        let names = told(&read(target.path(), &bundle), &read(target.path(), &format!("add/{bundle}.bundle/{NAMES}")));
        eprintln!("{mode}: {inside} wires to the flag inside, {} events into it, flags {names:?}", events_in.len());
        assert!(inside > 0 && given[0].flags > 0);
        assert_eq!(names.len(), given[0].flags);
        // such as its owner, which scripts set
        for event in [0xe5a9_af1b, 0x7993_980e, 0x0db4_b330, 0xe2ce_bc2a, 0xe2ce_bc29] {
            assert!(events_in.contains(&event), "{mode}: {event:08x} does not get to its flags");
        }
    }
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

#[test]
fn vehicles_and_soldiers_tell_the_engine_in_all_modes() {
    let Some(store) = store() else { return };
    for (path, data) in scripting::woken(store).unwrap() {
        let file = Draft::parse(&data).unwrap();
        let gates = (0..file.len()).filter(|&object| file.kind(object).unwrap().name == "InclusionSettingEntityData");
        let lists: Vec<BTreeSet<String>> = gates.map(|object| {
            let (start, count) = file.list(file.field(object, "Settings").unwrap()).unwrap();
            (0..count).map(|row| file.text(file.target(start + row * 8).unwrap()).unwrap()).collect()
        }).collect();
        eprintln!("{path}: {lists:?}");
        for mode in ["ConquestSmall0", "Conquest0", "Breakthrough0", "Rush0", "Conquest", "Breakthrough"] {
            assert!(lists.iter().any(|list| list.contains(mode)), "{path} sleeps in {mode}");
        }
    }
}
