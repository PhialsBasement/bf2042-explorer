//! Checks for the places of vehicles at a base.
use std::collections::HashMap;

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
    { "at": [40, 10, 0], "spawns": 2 }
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

#[test]
fn each_sort_of_vehicle_has_its_own_places() {
    let Some(store) = store() else { return };
    let target = tempfile::tempdir().unwrap();
    let plan: Plan = serde_json::from_str(PLAN).unwrap();
    make(store, &plan, target.path(), &Writer::at(&target.path().join("made"))).unwrap();
    let rules = target.path().join("made/season01/game/levels/mp_ridge/conquestsmall0.ebx");
    let file = Draft::parse(&std::fs::read(rules).unwrap()).unwrap();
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
