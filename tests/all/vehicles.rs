//! Checks for the places of vehicles at a base.
use std::collections::HashMap;
use std::sync::OnceLock;

use crate::store;
use bf2042_explorer::{archive::Guid, ebx_write::Draft, new_map::{make, plan::Plan}, stack::Writer, store::Store};

const BASE: &str = "gamemodes/shared/level/gmo_hq";
const PLAN: &str = r#"{
  "mod_name": "parks", "name": "MP_Parks", "title": "Parks",
  "bases": [
    { "at": [-40, 10, 0], "spawns": 3, "vehicles": {
      "planes": [{ "at": [-40, 90, 0], "facing": 90 }], "helicopters": [{ "at": [-60, 80, 40], "facing": 0 }],
      "heavy": [{ "at": [-20, 10, -30], "facing": 180 }], "light": [{ "at": [-20, 10, 30], "facing": 270 }], "amphibious": [{ "at": [-60, 10, -40], "facing": 90 }]
    } },
    { "at": [40, 10, 0], "spawns": 2, "limits": { "light": 9, "air_transport": 3 } }
  ],
  "objects": [{ "name": "ground", "shape": { "box": [200, 10, 120] }, "places": [{ "at": [0, 0, 0] }] }]
}"#;

fn number(file: &Draft, at: usize) -> f32 {
    f32::from_le_bytes(file.read(at, 4).unwrap().try_into().unwrap())
}

/// What a base calls its link for each vehicle that it spawns,
/// by the vehicle that the game has there in the editor.
fn links(store: &Store) -> HashMap<[u8; 4], String> {
    let base = Draft::parse(&store.read(&store.index.entries[store.find(BASE, "ebx").unwrap()]).unwrap()).unwrap();
    let names: HashMap<Guid, &str> = store.index.entries.iter().filter_map(|entry| Some((entry.guid?, entry.path.as_str()))).collect();
    let (start, count) = base.list(base.at(0).unwrap() + 48).unwrap();
    (0..count).map(|row| start + 24 * row).filter_map(|at| {
        let from = base.target(at)?;
        let object = (0..base.len()).find(|&object| base.at(object).unwrap() == from)?;
        if base.kind(object)?.name != "VehicleSpawnReferenceObjectData" { return None }
        let vehicle = (24..base.size(object).unwrap()).step_by(8).find_map(|field| base.imported(from + field)).and_then(|(id, _)| names.get(&id))?;
        Some((base.read(at + 16, 4).unwrap().try_into().unwrap(), (*vehicle).to_owned()))
    }).collect()
}

fn made(store: &Store) -> Draft {
    static MADE: OnceLock<Vec<u8>> = OnceLock::new();
    let file = MADE.get_or_init(|| {
        let target = tempfile::tempdir().unwrap();
        let plan: Plan = serde_json::from_str(PLAN).unwrap();
        make(store, &plan, target.path(), &Writer::at(&target.path().join("made"))).unwrap();
        std::fs::read(target.path().join("made/season01/game/levels/mp_ridge/conquestsmall0.ebx")).unwrap()
    });
    Draft::parse(file).unwrap()
}

/// The numbers that a world's own settings give the rules, by
/// the inputs for team 1 and 2: light, then air transport. Each
/// comes with the wire's flags.
fn limits(file: &Draft, rules: Guid) -> Vec<Option<(u32, u32)>> {
    let word = |at: usize| u32::from_le_bytes(file.read(at, 4).unwrap().try_into().unwrap());
    let interface = (0..file.len()).find(|&object| file.kind(object).unwrap().name == "InterfaceDescriptorData").unwrap();
    let (fields, count) = file.list(file.at(interface).unwrap() + 24).unwrap();
    let (wires, wired) = file.list(file.at(0).unwrap() + 40).unwrap();
    [0xbe8b_e3ba, 0xe5c0_51f9, 0x5cc3_eb82, 0x3217_b6c1].into_iter().map(|input| {
        let wires: Vec<usize> = (0..wired).map(|row| wires + 32 * row).filter(|&wire| word(wire + 20) == input && file.target(wire) == file.at(interface).ok()).collect();
        assert!(wires.len() < 2, "an input has one source");
        let wire = *wires.first()?;
        let to = (0..file.len()).find(|&object| file.at(object).ok() == file.target(wire + 8)).unwrap();
        let places = (24..file.size(to).unwrap()).step_by(8).filter_map(|field| file.imported(file.at(to).unwrap() + field));
        assert!(places.map(|(id, _)| id).any(|id| id == rules), "it goes to the rules");
        let field = (0..count).map(|row| fields + 56 * row).find(|&field| word(field + 52) == word(wire + 24)).unwrap();
        assert_eq!(file.read(field + 8, 8).unwrap(), [0xe7, 1, 0, 0x80, 255, 255, 255, 255], "it is a whole number");
        Some((word(file.target(field + 24).unwrap()), word(wire + 16)))
    }).collect()
}

/// As a stock map does it: Stadium has 7 light vehicles and 2
/// aircraft for each team.
#[test]
fn a_team_has_as_many_vehicles_as_the_plan_says() {
    let Some(store) = store() else { return };
    let rules = store.index.entries[store.find("gamemodes/conquest/level/gm_conquest", "ebx").unwrap()].guid.unwrap();
    assert_eq!(limits(&made(store), rules), [None, Some((9, 0x13)), None, Some((3, 0x13))], "and the other team what the game gives it");

    let stadium = store.find("season07_1/game/levels/mp/mp_stadium/conquest0", "ebx").unwrap();
    let stadium = Draft::parse(&store.read(&store.index.entries[stadium]).unwrap()).unwrap();
    let word = |at: usize| u32::from_le_bytes(stadium.read(at, 4).unwrap().try_into().unwrap());
    let (wires, count) = stadium.list(stadium.at(0).unwrap() + 40).unwrap();
    let light: Vec<u32> = (0..count).map(|row| wires + 32 * row).filter(|&wire| word(wire + 20) == 0xbe8b_e3ba).map(|wire| word(wire + 16)).collect();
    assert!(light.contains(&0x13), "the game's own wire is like ours");
}

#[test]
fn each_sort_of_vehicle_has_its_own_places() {
    let Some(store) = store() else { return };
    let file = made(store);
    let known = links(store);
    assert_eq!(known.len(), 5);
    let (start, count) = file.list(file.at(0).unwrap() + 48).unwrap();
    let mut found: Vec<(&str, f32, [f32; 3], [f32; 3])> = Vec::new();
    for at in (0..count).map(|row| start + 24 * row) {
        let Some(vehicle) = known.get(file.read(at + 20, 4).unwrap()) else { continue };
        let spot = file.target(at + 8).unwrap();
        let object = (0..file.len()).find(|&object| file.at(object).unwrap() == spot).unwrap();
        assert_eq!(file.kind(object).unwrap().name, "AlternateSpawnEntityData");
        assert_eq!(file.field(object, "Priority").unwrap(), spot + 104);
        assert_eq!(number(&file, spot + 96), -1.0, "it has no number");
        let row = |row: usize| [0, 4, 8].map(|part| number(&file, spot + 32 + 16 * row + part).round() + 0.0);
        let vehicle = vehicle.split('/').find(|part| part.starts_with("veh_")).unwrap();
        found.push((vehicle,number(&file, spot + 104), row(3), row(2)));
    }
    let expected = [
        ("veh_airplane__f35b_01", "veh_helicopter__littlebird_01", [-40.0, 90.0, 0.0], [1.0, 0.0, 0.0]),
        ("veh_helicopter__littlebird_01", "veh_airplane__f35b_01", [-60.0, 80.0, 40.0], [0.0, 0.0, -1.0]),
        ("veh_tank__t14_armata_01", "veh_car__hdt_storm_01", [-20.0, 11.0, -30.0], [0.0, 0.0, 1.0]),
        ("veh_car__hdt_storm_01", "veh_tank__t14_armata_01", [-20.0, 11.0, 30.0], [-1.0, 0.0, 0.0]),
    ];
    for (own, other, at, ahead) in expected {
        assert!(found.contains(&(own, 100.0, at, ahead)), "{own}: {found:?}");
        assert!(found.contains(&(other, 1.0, at, ahead)), "{other} may use it too: {found:?}");
    }
    assert!(found.contains(&("veh_boat__usn_rhib_01", 100.0, [-60.0, 11.0, -40.0], [1.0, 0.0, 0.0])), "{found:?}");
    assert_eq!(found.len(), 9);
}
