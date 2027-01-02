//! Checks for maps of Breakthrough, against the stock one.
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::store;
use bf2042_explorer::{archive::{Guid, Toc}, ebx_write::Draft, new_map::{make, plan::Plan}, stack::Writer, store::Store};

const FOLDER: &str = "season01/game/levels/mp_ridge";
const WORLD: &str = "breakthrough0";
const FLAG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 9 9"><rect width="9" height="9" fill="#0B5CAD"/></svg>"##;
const PLAN: &str = r#"{
  "mod_name": "pushed", "name": "MP_Pushd", "title": "Pushed", "mode": "Breakthrough0", "terrain": true,
  "factions": [
    { "id": "North", "name": "Northern Union", "short": "NU", "emblem": "flag.svg" },
    { "id": "South", "name": "Southern Union", "short": "SU", "emblem": "flag.svg" }
  ],
  "bases": [
    { "at": [-130, 10, 0], "spawns": 4, "zone": [[-150, -50], [-110, -50], [-110, 50], [-150, 50]], "limits": { "heavy_transport": 8 } },
    { "at": [20, 10, 0], "spawns": 4 },
    { "at": [-60, 10, 0], "spawns": 4, "limits": { "heavy_transport": 4, "air_transport": 3 } },
    { "at": [130, 10, 0], "spawns": 4, "zone": [[110, -50], [150, -50], [150, 50], [110, 50]] }
  ],
  "sectors": [
    { "name": "First Hill", "zone": [[-110, -50], [0, -50], [0, 50], [-110, 50]], "flags": [{ "at": [-50, 10, 0] }] },
    { "name": "Last Hill", "zone": [[0, -50], [110, -50], [110, 50], [0, 50]], "flags": [{ "at": [50, 10, -20] }, { "at": [50, 10, 20] }] }
  ],
  "objects": [{ "name": "ground", "shape": { "box": [320, 10, 120] }, "places": [{ "at": [0, 0, 0] }] }]
}"#;

const TAKEN: u32 = 0xa9a7_4d8d;
const BEFORE: u32 = 0xfbc5_087d;
const ON: u32 = 0x0028_a000;
const ZONE: u32 = 0xa09e_87fa;
const NEXT_ZONE: u32 = 0xeaa7_c4e4;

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

fn own(made: &Path, name: &str) -> Draft {
    Draft::parse(&std::fs::read(made.join(format!("{name}.ebx"))).unwrap()).unwrap()
}

fn word(file: &Draft, at: usize) -> u32 {
    u32::from_le_bytes(file.read(at, 4).unwrap().try_into().unwrap())
}

/// An object, by the number of its file here and its own.
type Node = (usize, usize);

/// A wire, an event, or a link, which only says what it is.
struct Edge {
    list: usize,
    from: Node,
    to: Node,
    flags: u32,
    out: u32,
    into: u32,
}

/// A world with the layers that it has its objects from.
struct World {
    files: Vec<Draft>,
    names: HashMap<Guid, String>,
}

impl World {
    fn stock(store: &Store) -> World {
        let names: HashMap<Guid, String> = store.index.entries.iter().filter_map(|entry| Some((entry.guid?, entry.path.clone()))).collect();
        let open = |path: &str| Draft::parse(&store.read(&store.index.entries[store.find(path, "ebx").unwrap()]).unwrap()).unwrap();
        let world = open(&format!("{FOLDER}/{WORLD}"));
        let layers: BTreeSet<Guid> = world.needs().map(|(id, _)| *id).filter(|id| names.get(id).is_some_and(|path| path.starts_with(FOLDER) && store.class(&store.index.entries[store.find(path, "ebx").unwrap()]) == "LayerData")).collect();
        let layers: Vec<Draft> = layers.iter().map(|id| open(&names[id])).collect();
        World { files: [vec![world], layers].into_iter().flatten().collect(), names }
    }

    fn ours(store: &Store) -> World {
        let made = made(store);
        let mut names: HashMap<Guid, String> = store.index.entries.iter().filter_map(|entry| Some((entry.guid?, entry.path.clone()))).collect();
        for (name, path) in [("limits", "mods/pushed/limits"), ("teams", "mods/pushed/teams/teams")] {
            let file = own(&made.join(format!("add/{FOLDER}/{WORLD}.bundle")), path);
            names.insert(file.guid(), name.to_owned());
        }
        World { files: vec![own(&made, &format!("{FOLDER}/{WORLD}"))], names }
    }

    fn node(&self, file: usize, at: usize) -> Option<Node> {
        let here = &self.files[file];
        if let Some((id, object)) = here.imported(at) {
            let file = self.files.iter().position(|other| other.guid() == id)?;
            return Some((file, self.files[file].number_of(&object)?));
        }
        let place = here.target(at)?;
        (0..here.len()).find(|&object| here.at(object).ok() == Some(place)).map(|object| (file, object))
    }

    /// What an object is for.
    fn role(&self, (file, object): Node) -> &'static str {
        let here = &self.files[file];
        let blueprint = here.field(object, "Blueprint").ok().and_then(|at| here.imported(at)).and_then(|(id, _)| self.names.get(&id));
        let name = blueprint.map_or("", |path| path.rsplit('/').next().unwrap());
        match (name, here.kind(object).unwrap().name.as_str()) {
            ("gm_breakthrough", _) => "rules",
            ("gmo_breakthrough_sector", _) => "sector",
            ("gmo_breakthrough_objective_capture", _) => "flag",
            ("gmo_hq", _) => "base",
            ("limits" | "gmo_bt_vehiclelimit_ridge", _) => "limits",
            (_, "InterfaceDescriptorData" | "GetTweakableEntityData") => "setting",
            (_, "CheckedLocalizedStringEntityData") => "text",
            (_, "VolumeVectorShapeData") => "shape",
            _ => "",
        }
    }

    fn edges(&self) -> Vec<Edge> {
        let mut out = Vec::new();
        for (number, file) in self.files.iter().enumerate() {
            for (list, size) in [(40, 32), (64, 32), (48, 24)] {
                let Ok((start, count)) = file.list(file.at(0).unwrap() + list) else { continue };
                for row in (0..count).map(|row| start + size * row) {
                    let (Some(from), Some(to)) = (self.node(number, row), self.node(number, row + 8)) else { continue };
                    let [flags, into, out_of] = if size == 32 { [16, 20, 24].map(|at| word(file, row + at)) } else { [0, word(file, row + 20), 0] };
                    out.push(Edge { list, from, to, flags, out: out_of, into });
                }
            }
        }
        out
    }
}

/// All that the stock map's rules, sectors, flags and bases
/// say to each other, ours do too, and nothing else.
#[test]
fn a_push_is_wired_like_the_games() {
    let Some(store) = store() else { return };
    let says = |world: &World| -> BTreeSet<(usize, &'static str, u32, &'static str, u32, u32)> {
        world.edges().into_iter().filter_map(|edge| {
            let (from, to) = (world.role(edge.from), world.role(edge.to));
            if from.is_empty() || to.is_empty() { return None }
            // which id a setting has is up to each map
            Some((edge.list, from, if from == "setting" { 0 } else { edge.out }, to, edge.into, if from == "setting" { edge.flags & 2 } else { edge.flags }))
        }).collect()
    };
    let (stock, ours) = (says(&World::stock(store)), says(&World::ours(store)));
    let about_limits = |row: &&(usize, &str, u32, &str, u32, u32)| row.1 == "limits" || row.3 == "limits";
    let only = |a: &BTreeSet<_>, b: &BTreeSet<_>| a.difference(b).filter(|row| !about_limits(row)).copied().collect::<Vec<_>>();
    let missing: Vec<_> = only(&stock, &ours).into_iter().filter(|row| {
        // what a base of the stock map has that others have not
        !(row.3 == "base" && row.1 == "setting") && !(row.1 == "sector" && row.3 == "rules") && !(row.3 == "flag" && row.1 == "setting")
    }).collect();
    assert!(missing.is_empty(), "missing: {missing:08x?}");
    let extra = only(&ours, &stock);
    assert!(extra.is_empty(), "not in the stock map: {extra:08x?}");
    // the rules take the same numbers from both kinds of limits
    let taken = |rows: &BTreeSet<(usize, &'static str, u32, &'static str, u32, u32)>| rows.iter().filter(|row| row.1 == "limits" && row.3 == "rules").map(|row| row.4).collect::<BTreeSet<u32>>();
    let (theirs, mine) = (taken(&stock), taken(&ours));
    assert_eq!(mine.len(), 16);
    assert!(theirs.iter().filter(|id| !mine.contains(id)).count() <= 1, "{theirs:08x?} {mine:08x?}");
    assert!(ours.iter().any(|row| row.0 == 64 && row.1 == "rules" && row.3 == "limits"), "the limits hear of the next sector");
}

/// What the stock map tells most of its flags and bases,
/// all of ours are told too.
#[test]
fn flags_and_bases_have_the_settings_that_most_have() {
    let Some(store) = store() else { return };
    let told = |world: &World, role: &str| -> Vec<BTreeSet<u32>> {
        let mut out: BTreeMap<Node, BTreeSet<u32>> = BTreeMap::new();
        for edge in world.edges().iter().filter(|edge| edge.list == 40 && world.role(edge.to) == role && world.role(edge.from) == "setting") {
            out.entry(edge.to).or_default().insert(edge.into);
        }
        out.into_values().collect()
    };
    let (stock, ours) = (World::stock(store), World::ours(store));
    for (role, many, least) in [("base", 4, 10), ("flag", 3, 10)] {
        let theirs = told(&stock, role);
        let most = |id: &u32| 2 * theirs.iter().filter(|one| one.contains(id)).count() > theirs.len();
        // one is a switch that the stock map has on some alone
        let common: BTreeSet<u32> = theirs.iter().flatten().copied().filter(|id| ![ON, 0xbddd_1aa7].contains(id) && most(id)).collect();
        assert_eq!(common.len(), least, "{role}: {common:08x?}");
        let all = told(&ours, role);
        assert_eq!(all.len(), many, "{role}");
        for one in all { assert!(one.is_superset(&common), "{role} lacks {:08x?}", &common - &one); }
    }
}

/// The front moves on without a gap.
#[test]
fn each_sector_leads_to_the_next() {
    let Some(store) = store() else { return };
    let world = World::ours(store);
    let edges = world.edges();
    let of = |role: &str| -> Vec<Node> { (0..world.files[0].len()).map(|object| (0, object)).filter(|node| world.role(*node) == role).collect() };
    let sectors = of("sector");
    assert_eq!((sectors.len(), of("flag").len(), of("base").len(), of("rules").len()), (2, 3, 4, 1));
    let follows: Vec<(Node, Node)> = edges.iter().filter(|edge| edge.out == TAKEN && edge.into == BEFORE).map(|edge| (edge.from, edge.to)).collect();
    assert_eq!(follows, [(sectors[0], sectors[1])]);
    let zone = |sector: Node, kind: u32| edges.iter().find(|edge| edge.list == 48 && edge.from == sector && edge.into == kind).map(|edge| edge.to);
    assert_eq!(zone(sectors[0], NEXT_ZONE), zone(sectors[1], ZONE), "both are the same zone");
    assert!(zone(sectors[1], ZONE).is_some() && zone(sectors[1], NEXT_ZONE).is_none());

    let place = |node: Node| world.files[0].transform(world.files[0].at(node.1).unwrap() + 32).unwrap().1.x;
    for (sector, [attackers, defenders]) in sectors.iter().zip([[-130.0, 20.0], [-60.0, 130.0]]) {
        let on = |out: u32| edges.iter().filter(|edge| edge.from == *sector && edge.out == out && edge.into == ON).map(|edge| place(edge.to)).collect::<Vec<_>>();
        assert_eq!((on(0xe5d5_e566), on(0x7f4f_e425)), (vec![attackers], vec![defenders]));
    }
    let numbers: HashSet<u32> = [of("sector"), of("flag"), of("base"), of("limits"), of("text")].concat().iter().map(|node| word(&world.files[0], world.files[0].at(node.1).unwrap() + 24) & 0x01ff_ffff).collect();
    assert_eq!(numbers.len(), 2 + 3 + 4 + 2 + 2, "each has a number of its own");
}

/// What the settings give each input of an object.
fn given(world: &World, edges: &[Edge], node: Node) -> BTreeMap<u32, u32> {
    let file = &world.files[0];
    let interface = (0..file.len()).find(|&object| file.kind(object).unwrap().name == "InterfaceDescriptorData").unwrap();
    let (fields, count) = file.list(file.at(interface).unwrap() + 24).unwrap();
    let value = |id: u32| (0..count).map(|row| fields + 56 * row).find(|&row| word(file, row + 52) == id).map(|row| word(file, file.target(row + 24).unwrap())).unwrap();
    edges.iter().filter(|edge| edge.list == 40 && edge.to == node && edge.from == (0, interface)).map(|edge| (edge.into, value(edge.out))).collect()
}

#[test]
fn each_sector_has_as_many_vehicles_as_the_plan_says() {
    let Some(store) = store() else { return };
    let world = World::ours(store);
    let edges = world.edges();
    // the inputs of IFVs and transport aircraft for A to C
    let (ifvs, aircraft) = ([0xa0fe_9429, 0xa0fe_942a, 0xa0fe_942b], [0x5db4_a650, 0x5db4_a653, 0x5db4_a652]);
    for (to_rules, many, flying) in [(0x31bf_e23b, [8, 4, 0], [1, 3, 0]), (0x9210_6958, [0, 0, 0], [0, 0, 0])] {
        let limits = edges.iter().find(|edge| edge.into == to_rules).unwrap().from;
        let given = given(&world, &edges, limits);
        assert_eq!(given.len(), 8 * 7, "every class in every sector");
        assert_eq!((ifvs.map(|input| given[&input]), aircraft.map(|input| given[&input])), (many, flying));
    }
}

/// The game always has team 1 attack.
#[test]
fn the_attackers_are_team_1() {
    let Some(store) = store() else { return };
    let world = World::ours(store);
    let edges = world.edges();
    let teams: Vec<u32> = (0..world.files[0].len()).filter(|&object| world.role((0, object)) == "base").map(|object| given(&world, &edges, (0, object))[&0x7c88_5558]).collect();
    assert_eq!(teams, [1, 2, 1, 2]);

    let folder = made(store).join(format!("add/{FOLDER}/{WORLD}.bundle"));
    let [teams, north, south] = ["teams", "north", "south"].map(|name| own(&folder, &format!("mods/pushed/teams/{name}")));
    let placed: BTreeMap<u32, Guid> = (0..teams.len()).filter(|&object| teams.kind(object).unwrap().name == "BFTeamEntityData").map(|object| teams.at(object).unwrap())
        .map(|at| (word(&teams, at + 76), teams.imported(at + 64).unwrap().0)).collect();
    assert_eq!(placed, BTreeMap::from([(1, south.guid()), (2, north.guid())]));

    let map = std::fs::read_to_string(made(store).with_extension("map")).unwrap();
    let lines: Vec<&str> = map.lines().collect();
    assert_eq!((lines[2], lines[5]), ("Breakthrough0", "mods/pushed/teams South North swapped"));
    assert!(lines.ends_with(&["ID_SECTOR_MP_PUSHD_1 First Hill", "ID_SECTOR_MP_PUSHD_2 Last Hill"]), "{lines:?}");
}

/// The level's bundle loads first, and the game crashes on
/// what is not there yet.
#[test]
fn what_the_mode_needs_is_loaded_with_it() {
    let Some(store) = store() else { return };
    let path = store.archive.tables().into_iter().find(|path| path.ends_with("mp_ridge.toc")).unwrap();
    let table = Toc::open(&path).unwrap();
    let mut loaded: HashSet<Guid> = HashSet::new();
    for world in ["mp_ridge", "gameplay", WORLD] {
        let row = table.bundles.iter().find(|row| row.name.ends_with(&format!("/{world}"))).unwrap();
        loaded.extend(table.bundle(&store.archive, row).unwrap().items.iter().filter(|item| item.resource.is_none()).map(|item| Draft::parse(&store.archive.read(item.place).unwrap()).unwrap().guid()));
    }
    let limits = own(&made(store).join(format!("add/{FOLDER}/{WORLD}.bundle")), "mods/pushed/limits");
    let known: HashMap<Guid, &str> = store.index.entries.iter().filter_map(|entry| Some((entry.guid?, entry.path.as_str()))).collect();
    let late: Vec<&str> = limits.needs().filter(|(id, _)| *id != limits.guid() && !loaded.contains(id)).filter_map(|(id, _)| known.get(id).copied()).collect();
    assert!(late.is_empty(), "never loaded: {late:?}");
    let carried = std::fs::read_to_string(made(store).join("only.files")).unwrap();
    for name in ["gamemodes/breakthrough/level/gm_breakthrough", "gamemodes/breakthrough/level/gmo_breakthrough_sector", "gamemodes/breakthrough/level/gm_breakthrough_logic"] {
        assert!(carried.lines().any(|line| line == format!("ebx {name}")), "{name} stays behind");
    }
}

#[test]
fn a_push_that_cannot_be_is_an_error() {
    let good: serde_json::Value = serde_json::from_str(PLAN).unwrap();
    serde_json::from_value::<Plan>(good.clone()).unwrap().check().unwrap();
    let wrong: [(&str, fn(&mut serde_json::Value)); 5] = [
        ("needs 4 bases", |plan| { plan["bases"].as_array_mut().unwrap().pop(); }),
        ("have a zone", |plan| plan["bases"][1]["zone"] = plan["bases"][0]["zone"].clone()),
        ("factions", |plan| { plan.as_object_mut().unwrap().remove("factions"); }),
        ("one line", |plan| plan["sectors"][0]["name"] = " ".into()),
        ("only Breakthrough", |plan| {
            plan["mode"] = "ConquestSmall0".into();
            plan["bases"].as_array_mut().unwrap().truncate(2);
        }),
    ];
    for (says, change) in wrong {
        let mut plan = good.clone();
        change(&mut plan);
        let error = serde_json::from_value::<Plan>(plan).unwrap().check().err().expect(says).to_string();
        assert!(error.contains(says), "{error}");
    }
}
