//! Checks for maps that are made from a plan.
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use rayon::prelude::*;

use crate::looks::{shader_table, DEFERRED};
use crate::store;
use bf2042_explorer::{assemble::says, bytes::name_hash, common::collect_one, ebx_write::Draft, material::Surface, new_map::{make, plan::Plan}, physics::Physics, stack::Writer};

const FOLDER: &str = "season01/game/levels/mp_ridge";
const EMPTY: &str = "maps/empty/map.json";
/// Several objects, one of them a model that is turned, in another mode.
const OTHER: &str = r#"{
  "mod_name": "other", "name": "MP_Other", "title": "Other", "mode": "Conquest0", "sea": { "level": 3.5, "dry": [-10, -20, 30, 40] },
  "bases": [{ "at": [-20, 10, 0], "spawns": 5 }, { "at": [20, 10, 0], "spawns": 7 }],
  "objects": [
    { "name": "ground", "shape": { "box": [100, 10, 60] }, "places": [{ "at": [0, 0, 0] }] },
    { "name": "wall", "shape": { "box": [10, 5, 1] }, "places": [{ "at": [0, 10, 10] }, { "at": [0, 10, -10], "turn": 90 }] },
    { "name": "statue", "shape": { "model": "bat.glb" }, "height": 3, "places": [{ "at": [5, 10, 5], "turn": 45 }] }
  ]
}"#;

/// The map in this project, made once for all checks.
pub(crate) fn empty() -> Option<&'static Path> {
    static MADE: OnceLock<Option<tempfile::TempDir>> = OnceLock::new();
    MADE.get_or_init(|| made(&Plan::open(Path::new(EMPTY)).unwrap(), Path::new("maps/empty"))).as_ref().map(|folder| folder.path())
}

fn files(folder: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(folder).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() { out.extend(files(&path)) } else { out.push(path) }
    }
    out
}

fn made(plan: &Plan, folder: &Path) -> Option<tempfile::TempDir> {
    let store = store()?;
    let target = tempfile::tempdir().unwrap();
    make(store, plan, folder, &Writer::at(&target.path().join(&plan.name))).unwrap();
    Some(target)
}

/// One of a map's own files, by the last part of its path.
fn own(target: &Path, map: &str, name: &str) -> Draft {
    Draft::parse(&std::fs::read(target.join(map).join(format!("{FOLDER}/{name}.ebx"))).unwrap()).unwrap()
}

/// The names of the worlds that one places inside of it.
fn worlds_in(file: &Draft) -> Vec<String> {
    let places = (0..file.len()).filter(|&object| file.kind(object).unwrap().name == "SubWorldReferenceObjectData");
    places.map(|object| file.text(file.target(file.field(object, "BundleName").unwrap()).unwrap()).unwrap()).collect()
}

fn count(file: &Draft, kind: &str) -> usize {
    (0..file.len()).filter(|&object| file.kind(object).unwrap().name == kind).count()
}

#[test]
fn a_map_has_the_bases_spawns_and_objects_of_its_plan() {
    let plan: Plan = serde_json::from_str(OTHER).unwrap();
    let Some(target) = made(&plan, Path::new("examples/sahur/model")) else { return };
    let level = own(target.path(), "MP_Other", "mp_ridge");
    let mode = own(target.path(), "MP_Other", "conquest0");
    assert_eq!(count(&mode, "AlternateSpawnEntityData"), 5 + 7);
    let group = (0..level.len()).find(|&object| level.kind(object).unwrap().name == "StaticModelGroupEntityData").unwrap();
    let rows = |field| level.list(level.field(group, field).unwrap()).unwrap().1;
    let (objects, places) = (3, 1 + 2 + 1);
    assert_eq!((rows("MemberDatas"), rows("PartBoundingBoxes")), (objects, places));

    let solid = Physics::parse(&std::fs::read(target.path().join(format!("MP_Other/{FOLDER}/mp_ridge/staticmodelgroup.physics.physics"))).unwrap()).unwrap();
    let parts: BTreeSet<u32> = (0..solid.shape_count()).map(|shape| solid.part(shape).unwrap()).collect();
    assert_eq!(parts, (0..places as u32).collect(), "each thing that stands there is solid");
    // the wall is 10 m wide, and lies the other way where it is turned
    let depths: Vec<f32> = (0..solid.shape_count()).filter(|&shape| solid.part(shape).unwrap() == 2).map(|shape| solid.shape_bounds(shape).unwrap()).map(|b| b.high.z - b.low.z).collect();
    assert!(depths.iter().any(|depth| (depth - 10.0).abs() < 0.1), "{depths:?}");
}

/// As in the game's maps: the level, in it the gameplay, in that the mode. Each
/// is in a bundle of its own, beside lists of what it has for the players.
#[test]
fn a_map_has_its_worlds_one_inside_the_other() {
    let Some(store) = store() else { return };
    let Some(target) = empty() else { return };
    let carried = std::fs::read_to_string(target.join("MP_Empty/only.files")).unwrap();
    let worlds = ["mp_ridge", "gameplay", "conquestsmall0"];
    let mut objects = HashSet::new();
    for (i, name) in worlds.iter().enumerate() {
        let file = own(target, "MP_Empty", name);
        // a new map's files go by the stock map's name until they are installed
        let inside: Vec<String> = worlds.get(i + 1).map(|next| format!("Season01/Game/Levels/MP_Ridge/{next}").to_lowercase()).into_iter().collect();
        assert_eq!(worlds_in(&file).iter().map(|path| path.to_lowercase()).collect::<Vec<_>>(), inside, "{name}");
        assert!(carried.lines().any(|line| line == format!("bundle {name}")), "{name} has a bundle");
        let stock = Draft::parse(&store.read(&store.index.entries[store.find(&format!("{FOLDER}/{name}"), "ebx").unwrap()]).unwrap()).unwrap();
        let fields = |file: &Draft| {
            let interface = (0..file.len()).find(|&object| file.kind(object).unwrap().name == "InterfaceDescriptorData").unwrap();
            // not the values, as the cameras of a new map are in other places
            let said = says(file, interface).unwrap().into_iter();
            said.filter(|line| ["list ", "type ", "value "].iter().any(|start| line.starts_with(start))).collect::<Vec<_>>()
        };
        assert_eq!(fields(&file), fields(&stock), "{name} offers what the stock one does");
        objects.extend((0..file.len()).filter_map(|object| Some((file.guid(), file.object_guid(object)?))));
    }
    let own_files: HashSet<_> = objects.iter().map(|(file, _)| *file).collect();
    for name in worlds {
        let list = own(target, "MP_Empty", &format!("{name}_networkregistry_win32"));
        let missing = list.references().into_iter().filter_map(|at| list.imported(at)).filter(|object| own_files.contains(&object.0) && !objects.contains(object)).count();
        assert_eq!(missing, 0, "{name} lists objects that are not there");
    }
}

/// The game crashes on a file that names a type it does not have, or that
/// has a reference to nothing.
#[test]
fn a_map_only_has_files_that_the_game_can_read() {
    let Some(store) = store() else { return };
    let Some(target) = empty() else { return };
    let table = store.archive.tables().into_iter().find(|path| path.ends_with("mp_ridge.toc")).unwrap();
    let known: HashSet<_> = {
        // the types in what a stock map loads for a match
        let table = bf2042_explorer::archive::Toc::open(&table).unwrap();
        let rows = table.bundles.iter().filter(|row| ["/mp_ridge", "/gameplay", "/conquestsmall0"].iter().any(|end| row.name.ends_with(end)));
        rows.flat_map(|row| table.bundle(&store.archive, row).unwrap().items).filter(|item| item.resource.is_none())
            .flat_map(|item| Draft::parse(&store.archive.read(item.place).unwrap()).unwrap().types().collect::<Vec<_>>()).collect()
    };
    for path in files(target).into_iter().filter(|path| path.extension().is_some_and(|e| e == "ebx")) {
        let file = Draft::parse(&std::fs::read(&path).unwrap()).unwrap();
        let name = path.display();
        assert!(file.types().all(|kind| known.contains(&kind)), "{name} has a type that no match loads");
        for object in 0..file.len() {
            says(&file, object).unwrap_or_else(|e| panic!("{name}, object {object}: {e}"));
        }
        let needs = file.needs().count() as u64;
        for at in file.references() {
            let word = u64::from_le_bytes(file.read(at, 8).unwrap().try_into().unwrap());
            assert!(word & 1 == 1 && word >> 1 < needs, "{name} refers to nothing at {at}");
        }
    }
    let carried = std::fs::read_to_string(target.join("MP_Empty/only.files")).unwrap();
    assert!(!carried.contains("autotests/") && !carried.contains("autotest_playtest"), "no tests of the game's makers");
    // of the stock map, only what goes by the name of one of the three worlds
    let of_the_stock_map = carried.lines().filter_map(|line| line.split_once("levels/mp_ridge/")).map(|(_, rest)| rest);
    let others: Vec<&str> = of_the_stock_map.filter(|rest| !["mp_ridge", "gameplay", "conquestsmall0"].iter().any(|world| rest.starts_with(world)) || rest.contains("global") || rest.contains("team")).collect();
    assert!(others.is_empty(), "nothing else of another map: {others:?}");
}

/// The game looks at a file's main object, then searches the others by id. It
/// did not find the rules and the bases while their ids were in no order.
#[test]
fn the_game_finds_every_object_of_a_made_file() {
    let Some(target) = empty() else { return };
    for path in files(target).into_iter().filter(|path| path.extension().is_some_and(|e| e == "ebx")) {
        let file = Draft::parse(&std::fs::read(&path).unwrap()).unwrap();
        let ids: Vec<_> = (1..file.len()).map_while(|object| file.object_guid(object)).collect();
        assert!(ids.is_sorted(), "{}", path.display());
    }
}

/// How many parts each entity of a file says that it has, for players and for
/// the server, next to the numbers of the parts that are there.
fn parts(file: &Draft) -> Vec<(String, [(u8, Vec<u8>); 2])> {
    let mut out = Vec::new();
    for object in 0..file.len() {
        let name = file.kind(object).unwrap().name.clone();
        // groups of other parts number those that are inside of them too
        if !["VisualEnvironmentEntityData", "StaticModelGroupEntityData"].contains(&name.as_str()) {
            continue;
        }
        let at = file.at(object).unwrap();
        let list = file.field(object, "Components").unwrap();
        let (start, count) = if file.target(list).is_some() { file.list(list).unwrap() } else { (0, 0) };
        // some have logic beside their parts, which has no number
        let components: HashSet<usize> = (0..file.len()).filter(|&part| file.kind(part).unwrap().name.ends_with("ComponentData")).map(|part| file.at(part).unwrap()).collect();
        let byte = |at: usize| file.read(at, 1).unwrap()[0];
        let side = |count_at: usize, number_at: usize| {
            let parts = (0..count).filter_map(|row| file.target(start + 8 * row)).filter(|part| components.contains(part)).map(|part| byte(part + number_at));
            let mut numbers: Vec<u8> = parts.filter(|number| *number != 0xff).collect();
            numbers.sort();
            (byte(at + count_at), numbers)
        };
        out.push((name, [side(114, 106), side(115, 105)]));
    }
    out
}

/// The client crashed on a sky that said it had 25 parts, and had 4.
#[test]
fn entities_have_the_parts_that_they_say() {
    let Some(target) = empty() else { return };
    let store = store().unwrap();
    let fits = |(count, numbers): &(u8, Vec<u8>)| *numbers == (0..*count).collect::<Vec<u8>>();
    let classes = ["VisualEnvironmentBlueprint", "SubWorldData", "LevelData"];
    let stock: Vec<_> = store.index.entries.par_iter().filter(|entry| store.kind(entry) == "ebx" && classes.contains(&store.class(entry)))
        .flat_map_iter(|entry| parts(&Draft::parse(&store.read(entry).unwrap()).unwrap()).into_iter().map(|part| (entry.path.clone(), part))).collect();
    let odd: Vec<_> = stock.iter().filter(|(_, (_, sides))| !sides.iter().all(fits)).collect();
    assert!(stock.len() > 500 && odd.is_empty(), "{} of the game's {} do not fit: {:?}", odd.len(), stock.len(), odd.first());

    let ours: Vec<_> = files(target).into_iter().filter(|path| path.extension().is_some_and(|e| e == "ebx"))
        .flat_map(|path| parts(&Draft::parse(&std::fs::read(path).unwrap()).unwrap())).collect();
    assert_eq!(ours.len(), 2, "the sky and the scenery");
    assert!(ours.iter().all(|(_, sides)| sides.iter().all(fits)), "{ours:?}");
}

/// The weather that a sky asks all shaders for, as their keys have it. Skies
/// that say nothing get the first.
fn weather(sky: &Draft) -> u32 {
    const NAME: usize = 160;
    const CHOICE: usize = 188;
    let value = |name: &str| {
        let parts = (0..sky.len()).filter(|&object| sky.kind(object).unwrap().name == "ShaderParamsComponentData").map(|object| sky.at(object).unwrap());
        let mut named = parts.filter(|at| sky.text(sky.target(at + NAME).unwrap()).unwrap() == name);
        named.next().map_or(0, |at| u32::from_le_bytes(sky.read(at + CHOICE, 4).unwrap().try_into().unwrap()))
    };
    value("WeatheringType") << 8 | value("WeatheringRain") << 10
}

/// Palm leaves, grass and lamp posts were not drawn: the level's table had them
/// for another weather than the sky asked for.
#[test]
fn a_sky_asks_for_the_weather_that_the_levels_shaders_are_for() {
    let Some(target) = empty() else { return };
    let store = store().unwrap();
    let read = |path: &str, kind: &str| store.read(&store.index.entries[store.find(path, kind).unwrap_or_else(|| panic!("{path}"))]).unwrap();
    // the weather of all surfaces that are drawn in the main pass
    let compiled = |level: &str| -> BTreeSet<u32> {
        let ways = [Surface::Solid, Surface::Cutout, Surface::Glow].map(|surface| surface.way().number);
        shader_table(&read(&format!("{level}/shaderdb"), "shader database")).iter().filter(|one| one.mode == DEFERRED && ways.contains(&one.way)).map(|one| one.weather).collect()
    };
    let stock = [
        ("mica/game/levels/mp/mp_rural/mp_rural", "mica/game/levels/mp/mp_rural/lighting/ve_mp_rural_base_01"),
        ("mica/game/levels/mp/mp_frost/mp_frost", "mica/game/levels/mp/mp_frost/lighting/ve_mp_frost_base_01"),
        ("mica/game/levels/mp/mp_port/mp_port", "mica/game/levels/mp/mp_port/lighting/ve_mp_port_base_02"),
        ("mica/game/levels/mp/mp_harbor/mp_harbor", "mica/game/levels/mp/mp_harbor/lighting/ve_mp_habor_base_02"),
    ];
    for (level, sky) in stock {
        let sky = Draft::parse(&read(sky, "ebx")).unwrap();
        assert_eq!(compiled(level), BTreeSet::from([weather(&sky)]), "{level}");
    }
    let skies = files(target).into_iter().filter(|path| path.extension().is_some_and(|end| end == "ebx")).map(|path| Draft::parse(&std::fs::read(path).unwrap()).unwrap());
    let asked: Vec<u32> = skies.filter(|file| count(file, "VisualEnvironmentEntityData") > 0).map(|sky| weather(&sky)).collect();
    assert_eq!(asked.len(), 1, "the map has one sky");
    assert_eq!(compiled(&format!("{FOLDER}/mp_ridge")), BTreeSet::from([asked[0]]), "our map");
}

#[test]
fn a_map_has_the_sea_of_its_plan() {
    const OBJECTS: usize = 72;
    const TRANSFORM: usize = 32;
    const COMPONENTS: usize = 96;
    let folder = tempfile::tempdir().unwrap();
    std::fs::copy("examples/sahur/model/bat.glb", folder.path().join("bat.glb")).unwrap();
    let Some(target) = made(&serde_json::from_str(OTHER).unwrap(), folder.path()) else { return };
    let level = own(target.path(), "MP_Other", "mp_ridge");
    let (objects, listed) = level.list(level.at(0).unwrap() + OBJECTS).unwrap();
    let listed: HashSet<usize> = (0..listed).filter_map(|row| level.target(objects + 8 * row)).collect();
    let of_kind = |kind: &str| -> Vec<usize> {
        let all: Vec<usize> = (0..level.len()).filter(|&object| level.kind(object).unwrap().name == kind).map(|object| level.at(object).unwrap()).collect();
        assert!(all.iter().all(|at| listed.contains(at)), "the game makes an entity of each {kind}");
        all
    };
    let surfaces = of_kind("WaterSurfaceEntityData");
    let float = |at: usize| f32::from_le_bytes(level.read(at, 4).unwrap().try_into().unwrap());
    let waters_at = |x: f32, z: f32| surfaces.iter().filter(|&&surface| {
        let at = surface + TRANSFORM;
        let (width, depth, middle_x, level_of_plan, middle_z) = (float(at), float(at + 40), float(at + 48), float(at + 52), float(at + 56));
        assert_eq!(level_of_plan, 3.5);
        assert_eq!([float(surface + 176), float(surface + 184)], [width / 2.0, depth / 2.0], "its two sizes are the same");
        (x - middle_x).abs() < width / 2.0 && (z - middle_z).abs() < depth / 2.0
    }).count();
    for (place, [x, z]) in [("west", [-11.0, 0.0]), ("east", [31.0, 0.0]), ("south", [0.0, -21.0]), ("north", [0.0, 41.0]), ("a far corner", [4000.0, -4000.0])] {
        assert_eq!(waters_at(x, z), 1, "water to the {place}");
    }
    assert_eq!(waters_at(0.0, 0.0), 0, "water in the dry place");

    // the game does not draw a surface that is not linked to both kinds of waves
    let waves = of_kind("WaterOceanSimulationEntityData");
    let (links, linked) = level.list(level.at(0).unwrap() + 48).unwrap();
    let rows: Vec<usize> = (0..linked).map(|row| links + 24 * row).collect();
    for surface in &surfaces {
        let own = rows.iter().filter(|&&row| level.target(row) == Some(*surface));
        let kinds: HashMap<&[u8], usize> = own.map(|row| (level.read(row + 20, 4).unwrap(), level.target(row + 8).unwrap())).collect();
        for kind in [[0xdf, 0xaf, 0x57, 0xf1], [0xc7, 0xc4, 0x1b, 0x38]] {
            assert!(waves.contains(&kinds[kind.as_slice()]), "a surface has waves of kind {kind:x?}");
        }
        assert_eq!(kinds.values().collect::<HashSet<_>>().len(), 2, "its two kinds of waves are different ones");
    }

    let components: HashSet<usize> = surfaces.iter().flat_map(|surface| {
        let (start, count) = level.list(surface + COMPONENTS).unwrap();
        (0..count).map(move |row| start + 8 * row)
    }).map(|row| level.target(row).unwrap()).collect();
    assert_eq!(components.len(), 2 * surfaces.len(), "each surface has its own two components");

    let Some(empty) = empty() else { return };
    assert_eq!(count(&own(empty, "MP_Empty", "mp_ridge"), "WaterSurfaceEntityData"), 0, "a plan without a sea has none");
}

/// Nothing in the shade had a colour: the game only gives it the light of the sky
/// in a level with a grid for that. An empty one will do, as some of its own have.
#[test]
fn a_level_has_one_empty_grid_for_the_light_in_the_shade() {
    const GRIDS: usize = 40;
    const GRID_SIZE: usize = 48;
    const GRID_ID: usize = 24;
    const PLACES: usize = 16;
    const MORE: usize = 48;
    const MORE_ROWS: usize = 24;
    const OBJECTS: usize = 72;
    let Some(target) = empty() else { return };
    let level = own(target, "MP_Empty", "mp_ridge");
    let grid = (0..level.len()).filter(|&object| level.kind(object).unwrap().name == "GiGridLevelEntityData").map(|object| level.at(object).unwrap()).collect::<Vec<_>>();
    assert_eq!(grid.len(), 1, "one object has the grid");
    let (rows, count) = level.list(grid[0] + GRIDS).unwrap();
    let places = level.list(rows + PLACES).map_or(0, |(_, places)| places);
    assert_eq!((count, places), (1, 0), "one grid, without places");
    let more = level.target(grid[0] + MORE).unwrap();
    assert_eq!(level.list(more + MORE_ROWS).unwrap().1, count, "both halves have as many");
    // the server crashed on a half that was copied with rows of the wrong size
    let store = store().unwrap();
    let stock = store.find("mica/game/levels/mp/mp_rural/mp_rural", "ebx").unwrap();
    let stock = Draft::parse(&store.read(&store.index.entries[stock]).unwrap()).unwrap();
    let described = |file: &Draft, kind: &str| says(file, (0..file.len()).find(|&object| file.kind(object).unwrap().name == kind).unwrap()).unwrap();
    // behind its type and the length of the list, all is as in the last of the game's three
    let (ours, game) = (described(&level, "GiGridProbesLevelCustomData"), described(&stock, "GiGridProbesLevelCustomData"));
    assert!(ours.len() > 10 && game.ends_with(&ours[2..]), "{ours:?} is not the end of {game:?}");
    let (ours, game) = (level.read(rows + GRID_ID, 20).unwrap(), stock.at((0..stock.len()).find(|&object| stock.kind(object).unwrap().name == "GiGridLevelEntityData").unwrap()).unwrap());
    let (stock_rows, grids) = stock.list(game + GRIDS).unwrap();
    assert_eq!(ours, stock.read(stock_rows + GRID_SIZE * (grids - 1) + GRID_ID, 20).unwrap(), "the id and kind of the grid");
    let (objects, listed) = level.list(level.at(0).unwrap() + OBJECTS).unwrap();
    assert!((0..listed).any(|row| level.target(objects + 8 * row) == Some(grid[0])), "the game makes an entity of it");
}

/// The client crashed on the first shader of the level's table that the map did
/// not have. The table names them by the id in their file's name.
#[test]
fn a_map_has_all_shaders_of_its_table() {
    let Some(target) = empty() else { return };
    let store = store().unwrap();
    let carried = std::fs::read_to_string(target.join("MP_Empty/only.files")).unwrap();
    let carried: HashSet<&str> = carried.lines().filter_map(|line| line.strip_prefix("shader_bytecode ")).collect();
    let of_name = |path: &str| -> Option<[u8; 16]> {
        let text = path.rsplit('/').next()?.replace('-', "");
        let mut id = u128::from_str_radix(&text, 16).ok()?.to_be_bytes();
        // the first three numbers of such an id are written the other way around
        id[..4].reverse();
        id[4..6].reverse();
        id[6..8].reverse();
        Some(id)
    };
    let shaders: HashMap<[u8; 16], &str> = store.index.entries.iter().filter(|entry| store.kind(entry) == "shader bytecode")
        .filter_map(|entry| Some((of_name(&entry.path)?, entry.path.as_str()))).collect();
    let table = store.find(&format!("{FOLDER}/mp_ridge/shaderdb"), "shader database").unwrap();
    let table = store.read(&store.index.entries[table]).unwrap();
    let named: HashSet<&str> = table.array_windows().filter_map(|id: &[u8; 16]| shaders.get(id).copied()).collect();
    assert!(named.len() > 1000, "the table names its shaders, here {}", named.len());
    // the rest are in files that are not the map's, such as those of characters
    let of_a_match = collect_one(store, "mp_ridge", "gamemodes/conquest/level/gm_conquest").unwrap().files;
    let of_a_match: HashSet<&str> = of_a_match.keys().map(|(_, name)| name.as_str()).collect();
    let missing = named.iter().filter(|name| of_a_match.contains(*name) && !carried.contains(*name)).count();
    assert_eq!(missing, 0, "of {} shaders", named.len());

    // it names textures by the hash of their path
    let of_hash: HashMap<u32, &str> = of_a_match.iter().filter(|name| store.find(name, "texture").is_some()).map(|name| (name_hash(name), *name)).collect();
    let textures: HashSet<&str> = table.array_windows().filter_map(|hash| of_hash.get(&u32::from_le_bytes(*hash)).copied()).collect();
    let all = std::fs::read_to_string(target.join("MP_Empty/only.files")).unwrap();
    let all: HashSet<&str> = all.lines().filter_map(|line| line.strip_prefix("texture ")).collect();
    assert!(!textures.is_empty());
    assert_eq!(textures.difference(&all).count(), 0, "of {} textures", textures.len());
}

/// Most shaders are loaded before any map, so a map does not carry them. They
/// were cleared as missing, among them the one of every new object.
#[test]
fn a_map_keeps_the_shaders_of_its_materials() {
    let Some(target) = empty() else { return };
    let store = store().unwrap();
    for world in ["mp_ridge", "gameplay", "conquestsmall0"] {
        let name = format!("{world}/meshvariationdb_win32");
        let stock = store.find(&format!("{FOLDER}/{name}"), "ebx").unwrap();
        let stock = Draft::parse(&store.read(&store.index.entries[stock]).unwrap()).unwrap();
        let without_shader = |file: &Draft| -> HashSet<_> {
            let (start, rows) = file.list(file.field(0, "Entries").unwrap()).unwrap();
            let meshes = (0..rows).map(|row| start + 32 * row);
            meshes.flat_map(|mesh| {
                let (start, materials) = file.list(mesh).unwrap();
                (0..materials).filter_map(move |row| {
                    let variation = file.target(start + 40 * row + 8)?;
                    file.imported(variation + 32).is_none().then(|| file.imported(start + 40 * row).unwrap())
                })
            }).collect()
        };
        let (ours, known) = (without_shader(&own(target, "MP_Empty", &name)), without_shader(&stock));
        let lost = ours.difference(&known).count();
        assert_eq!(lost, 0, "{world}");
    }
}

/// The game makes an entity of each listed object. It crashed on spawn points
/// and shapes, which none of its own files list.
#[test]
fn a_map_only_lists_objects_that_the_game_lists() {
    let Some(target) = empty() else { return };
    let store = store().unwrap();
    let listed = |file: &Draft| -> Vec<&'static str> {
        let list = file.at(0).unwrap() + 72;
        let Some(_) = file.target(list) else { return Vec::new() };
        let (start, count) = file.list(list).unwrap();
        let places: HashSet<usize> = (0..count).filter_map(|i| file.target(start + 8 * i)).collect();
        (1..file.len()).filter(|&object| places.contains(&file.at(object).unwrap())).map(|object| file.kind(object).unwrap().name.as_str()).collect()
    };
    let is_level = |entry: &&bf2042_explorer::index::Entry| ["LevelData", "SubWorldData", "LayerData"].contains(&store.class(entry));
    let known: HashSet<&str> = store.index.entries.par_iter().filter(is_level)
        .flat_map_iter(|entry| listed(&Draft::parse(&store.read(entry).unwrap()).unwrap())).collect();
    for world in ["mp_ridge", "gameplay", "conquestsmall0"] {
        let unknown: Vec<_> = listed(&own(target, "MP_Empty", world)).into_iter().filter(|kind| !known.contains(kind)).collect();
        assert!(unknown.is_empty(), "{world} lists {unknown:?}");
    }
}

/// The deploy screen and the cameras of the round's scenes look at this map, not
/// at places of the stock one.
#[test]
fn a_map_is_seen_from_above() {
    let plan: Plan = serde_json::from_str(OTHER).unwrap();
    let Some(target) = made(&plan, Path::new("examples/sahur/model")) else { return };
    let mode = own(target.path(), "MP_Other", "conquest0");
    let view = (0..mode.len()).find(|&object| mode.kind(object).unwrap().name == "WorldLocatorEntityData").unwrap();
    let at = mode.at(view).unwrap() + 32;
    let place: [f32; 3] = bytemuck::pod_read_unaligned(mode.read(at + 48, 12).unwrap());
    // the ground is 100 m by 60 m with its top at 10 m
    assert!(place[1] > 100.0 && place[0].abs() < 200.0 && place[2].abs() < 200.0, "{place:?}");

    let transform = mode.read(at, 64).unwrap();
    let whole = mode.to_bytes();
    let same = whole.windows(transform.len()).filter(|bytes| *bytes == transform).count();
    let (views, scenes) = (1, 4);
    assert_eq!(same, views + scenes);
}

/// The game crashed on `teams_team1vsteam2class_schematics`, as the file that
/// defines its type was not there: files name a type only by its id.
#[test]
fn a_map_has_the_files_that_define_its_types() {
    let Some(target) = empty() else { return };
    let store = store().unwrap();
    let carried = std::fs::read_to_string(target.join("MP_Empty/only.files")).unwrap();
    let carried: HashSet<&str> = carried.lines().filter_map(|line| line.strip_prefix("ebx ")).collect();
    let files: Vec<(&str, Draft)> = store.index.entries.par_iter().filter(|entry| store.kind(entry) == "ebx")
        .map(|entry| (entry.path.as_str(), Draft::parse(&store.read(entry).unwrap()).unwrap())).collect();
    let defined: HashMap<_, &str> = files.iter().filter_map(|(path, file)| Some((file.object_guid(0)?, *path))).collect();
    let used: HashSet<&str> = files.iter().filter(|(path, _)| carried.contains(path))
        .flat_map(|(_, file)| file.type_ids()).filter_map(|id| defined.get(id).copied()).collect();
    assert!(used.contains("game/teams/teams_team1vsteam2class"), "the teams have a type of their own");
    let missing: Vec<_> = used.difference(&carried).collect();
    assert!(missing.is_empty(), "{} files that define types are not there: {missing:?}", missing.len());
}

#[test]
fn a_plan_that_cannot_be_a_map_is_an_error() {
    let good: serde_json::Value = serde_json::from_str(OTHER).unwrap();
    let bad = [
        ("name", serde_json::json!("MP_TooLongAName")),
        ("name", serde_json::json!("../../x")),
        ("mod_name", serde_json::json!("../x")),
        ("title", serde_json::json!("")),
        ("sea", serde_json::json!({ "level": 9e9 })),
        ("sea", serde_json::json!({ "level": 1, "dry": [10, 0, -10, 5] })),
        ("bases", serde_json::json!([])),
        ("objects", serde_json::json!([])),
        ("objects", serde_json::json!([{ "name": "a", "shape": { "box": [0, 1, 1] }, "places": [{ "at": [0, 0, 0] }] }])),
        ("objects", serde_json::json!([{ "name": "a", "shape": { "box": [1, 1, 1] }, "places": [{ "at": [9e9, 0, 0] }] }])),
        ("objects", serde_json::json!([{ "name": "a", "shape": { "box": [1, 1, 1] }, "places": [] }])),
    ];
    serde_json::from_value::<Plan>(good.clone()).unwrap().check().unwrap();
    for (field, value) in bad {
        let mut plan = good.clone();
        plan[field] = value.clone();
        let result = serde_json::from_value::<Plan>(plan).map(|plan| plan.check());
        assert!(!matches!(result, Ok(Ok(()))), "{field} {value} was taken");
    }
}

/// The game looks for it in the level's list of objects,
/// and waits until all of the chunk is there.
#[test]
fn a_level_names_the_meshes_that_bots_use() {
    const SIZE_AT: usize = 8;
    const LAYER_AT: usize = 52;
    let number = |data: &[u8]| u32::from_le_bytes(data[..4].try_into().unwrap());
    let Some(target) = empty() else { return };
    let map = target.join("MP_Empty");
    let level = own(target, "MP_Empty", "mp_ridge");
    let system = (0..level.len()).find(|&object| level.kind(object).unwrap().name == "PathfindingSystemEntityData");
    let system = level.at(system.unwrap()).unwrap();
    let (types, count) = level.list(system + 40).unwrap();
    let types: BTreeSet<u32> = (0..count).map(|row| number(level.read(types + 4 * row, 4).unwrap())).collect();
    let all = BTreeSet::from([0, 1, 2, 5]);
    assert_eq!(types, all, "helicopters stayed on the ground without theirs");
    let (objects, listed) = level.list(level.at(0).unwrap() + 72).unwrap();
    assert!((0..listed).any(|row| level.target(objects + 8 * row) == Some(system)), "the game finds no mesh");

    let asset = files(&map).into_iter().find(|path| path.ends_with("mods/empty/paths.ebx")).expect("no asset");
    let asset = Draft::parse(&std::fs::read(asset).unwrap()).unwrap();
    assert_eq!(level.imported(system + 48), Some((asset.guid(), asset.object_guid(0).unwrap())));
    let at = asset.at(0).unwrap();
    let id = bf2042_explorer::bytes::hex(asset.read(at + 40, 16).unwrap());
    let mesh = files(&map).into_iter().find(|path| path.ends_with(format!("{id}.chunk"))).expect("no mesh");
    let mesh = std::fs::read(mesh).unwrap();
    let (sizes, rows) = asset.list(at + 32).unwrap();
    assert_eq!(number(asset.read(at + 56, 4).unwrap()) as usize, mesh.len());
    let (mut start, mut layers) = (0, BTreeSet::new());
    for row in 0..rows {
        let size = number(asset.read(sizes + 4 * row, 4).unwrap());
        assert_eq!(number(&mesh[start + SIZE_AT..]), size - 24, "each mesh says its own size");
        layers.insert(number(&mesh[start + LAYER_AT..]));
        start += size as usize;
    }
    assert_eq!((start, layers), (mesh.len(), all));
}

/// Ours is written from nothing. A stock map's terrain that only got our heights
/// kept the rest of its data, and the city was hidden from afar.
#[test]
fn a_terrain_is_our_own_and_has_our_heights() {
    const SIDE: usize = 265;
    const HIGHEST: f32 = 512.0;
    // the terrain stays 40 m below the lowest that the objects reach
    const BOTTOM: f32 = 10.0;
    const TILES: usize = 16;
    // behind the heights, in bytes: their lowest and highest, the grids that hide
    // what is behind the land, marks, and a picture of the ground
    const HIDING_AT: usize = 2 * SIDE * SIDE + 1364;
    const HIDING_SIZE: usize = 2994;
    const TILE_SIZE: usize = HIDING_AT + HIDING_SIZE + 67 * 67 + 132 * 132;
    let mut plan: serde_json::Value = serde_json::from_str(OTHER).unwrap();
    plan["terrain"] = true.into();
    plan["sea"] = serde_json::Value::Null;
    plan["objects"] = serde_json::json!([{ "name": "ground", "shape": { "box": [100, 10, 60] }, "places": [{ "at": [0, 50, 0] }] }]);
    let folder = tempfile::tempdir().unwrap();
    let Some(target) = made(&serde_json::from_value(plan).unwrap(), folder.path()) else { return };
    let map = target.path().join("MP_Other");

    let level = own(target.path(), "MP_Other", "mp_ridge");
    let terrain = (0..level.len()).find(|&object| level.kind(object).unwrap().name == "TerrainEntityData").map(|object| level.at(object).unwrap());
    let (objects, listed) = level.list(level.at(0).unwrap() + 72).unwrap();
    assert!((0..listed).any(|row| terrain.is_some() && level.target(objects + 8 * row) == terrain), "the game makes an entity of the terrain");

    assert_eq!(level.read(terrain.unwrap() + 176, 1).unwrap(), [0], "the client crashes when it draws a terrain without a shader");

    let carried = std::fs::read_to_string(map.join("only.files")).unwrap();
    let ours = files(&map).into_iter().map(|path| path.to_string_lossy().into_owned());
    let stock: Vec<String> = carried.lines().map(str::to_owned).chain(ours).filter(|name| name.contains("ridge_terrain")).collect();
    assert!(stock.is_empty(), "files of a stock terrain: {stock:?}");

    assert!(files(&map).iter().any(|path| path.ends_with("terrain.decals.terrain_decals")), "the client crashes on a terrain without decals");
    let tree = files(&map).into_iter().find(|path| path.ends_with("terrain.streamingtree.terrain_tree")).expect("no tree");
    let tree = std::fs::read(tree).unwrap();
    let in_tree: HashSet<&[u8]> = tree.windows(16).collect();
    let id = |path: &PathBuf| bf2042_explorer::bytes::from_hex(path.file_stem().unwrap().to_str().unwrap()).unwrap();
    let chunks = files(&map).into_iter().filter(|path| path.extension().is_some_and(|end| end == "chunk"));
    let tiles: Vec<PathBuf> = chunks.filter(|path| in_tree.contains(id(path).as_slice())).collect();
    assert_eq!(tiles.len(), TILES);
    for tile in tiles {
        let data = std::fs::read(&tile).unwrap();
        assert_eq!(data.len(), TILE_SIZE, "a tile has all parts that stock tiles have");
        assert!(data[HIDING_AT..HIDING_AT + HIDING_SIZE].iter().all(|byte| *byte == 0), "the terrain hides nothing");
        let heights: Vec<u16> = data[..2 * SIDE * SIDE].as_chunks().0.iter().map(|height| u16::from_le_bytes(*height)).collect();
        let wrong = heights.iter().find(|height| (f32::from(**height) / 65536.0 * HIGHEST - BOTTOM).abs() > 0.05);
        assert!(wrong.is_none(), "{} is {wrong:?} high", tile.display());
    }
}

/// Each tile has another grey, so that a wrong place shows.
#[test]
fn a_minimap_shows_each_part_of_the_picture_in_its_place() {
    use bf2042_explorer::texture::Texture;
    let folder = tempfile::tempdir().unwrap();
    let grey = |column: u32, row: u32| (column * 15 + row) as u8;
    image::RgbaImage::from_fn(4096, 4096, |x, y| image::Rgba([grey(x / 256, y / 256), 0, 0, 255])).save(folder.path().join("above.png")).unwrap();
    let mut plan: serde_json::Value = serde_json::from_str(OTHER).unwrap();
    plan["minimap"] = "above.png".into();
    plan["objects"] = serde_json::json!([{ "name": "ground", "shape": { "box": [100, 10, 60] }, "places": [{ "at": [0, 50, 0] }] }]);
    let Some(target) = made(&serde_json::from_value(plan).unwrap(), folder.path()) else { return };
    assert_eq!(count(&own(target.path(), "MP_Other", "mp_ridge"), "Minimap2DEntityData"), 1);
    let all = files(&target.path().join("MP_Other"));
    let find = |end: &str| std::fs::read(all.iter().find(|path| path.to_string_lossy().ends_with(end)).unwrap_or_else(|| panic!("no {end}"))).unwrap();
    for (column, row) in [(0, 0), (15, 0), (3, 12), (15, 15)] {
        let texture = Texture::parse(&find(&format!("minimap_0_{column}_{row}.texture"))).unwrap();
        let pixels = find(&format!("{}.chunk", bf2042_explorer::bytes::hex(&texture.chunk)));
        let seen = texture.picture(&pixels, 0).unwrap().get_pixel(128, 128).0[0];
        assert!(seen.abs_diff(grey(column, row)) <= 2, "column {column}, row {row} is {seen} and not {}", grey(column, row));
    }
    let level = own(target.path(), "MP_Other", "mp_ridge");
    let (links, linked) = level.list(level.at(0).unwrap() + 48).unwrap();
    let minimap = (0..level.len()).find(|&object| level.kind(object).unwrap().name == "Minimap2DEntityData").map(|object| level.at(object).unwrap());
    let boxes: Vec<usize> = (0..linked).map(|row| links + 24 * row).filter(|&row| level.target(row) == minimap).map(|row| level.target(row + 8).unwrap()).collect();
    assert_eq!(boxes.len(), 2, "what the picture shows, and where the map opens");
    for at in boxes {
        let sizes = [80, 88, 96, 104].map(|field| f32::from_le_bytes(level.read(at + field, 4).unwrap().try_into().unwrap()));
        assert_eq!(sizes, [0.0, 0.0, 2048.0, 2048.0], "the whole world, 4096 m wide");
    }

    let rows = Draft::parse(&find("mods/other/minimap.ebx")).unwrap();
    assert_eq!(rows.list(rows.at(0).unwrap() + 32).unwrap().1, 341, "16 by 16 tiles and all that are coarser");
}

/// Water without its waves was not drawn, and a minimap without its boxes was
/// empty: the stock map links such objects to others, and we had left that out.
#[test]
fn a_level_keeps_all_links_of_the_objects_it_takes() {
    use bf2042_explorer::{archive::Guid, kinds};
    const LINKS: usize = 48;
    const LINK_SIZE: usize = 24;
    let folder = tempfile::tempdir().unwrap();
    image::RgbaImage::new(4096, 4096).save(folder.path().join("above.png")).unwrap();
    let mut plan: serde_json::Value = serde_json::from_str(OTHER).unwrap();
    plan["minimap"] = "above.png".into();
    plan["terrain"] = true.into();
    plan["objects"] = serde_json::json!([{ "name": "ground", "shape": { "box": [100, 10, 60] }, "places": [{ "at": [0, 50, 0] }] }]);
    let Some(target) = made(&serde_json::from_value(plan).unwrap(), folder.path()) else { return };
    let level = own(target.path(), "MP_Other", "mp_ridge");
    let store = store().unwrap();

    // a copied object keeps its type and its number, which is behind its head
    type Name = (String, Vec<u8>);
    let name = |file: &Draft, object: usize| -> Name { (file.kind(object).unwrap().name.clone(), file.read(file.at(object).unwrap() + 24, 4).unwrap().to_vec()) };
    let links = |file: &Draft| -> Vec<usize> {
        let (start, count) = file.list(file.at(0).unwrap() + LINKS).unwrap_or_default();
        (0..count).map(|row| start + LINK_SIZE * row).collect()
    };
    let kind = |file: &Draft, at: usize| file.read(at + 20, 4).unwrap().to_vec();
    let ours: HashSet<Name> = (1..level.len()).map(|object| name(&level, object)).collect();
    let object_at: HashMap<usize, usize> = (0..level.len()).map(|object| (level.at(object).unwrap(), object)).collect();
    let linked: HashSet<(Name, Vec<u8>)> = links(&level).into_iter().filter_map(|at| Some((name(&level, object_at[&level.target(at)?]), kind(&level, at)))).collect();

    let worlds = store.index.entries.par_iter().filter(|entry| store.kind(entry) == kinds::EBX && entry.path.starts_with(&format!("{FOLDER}/")));
    let stock: HashMap<Guid, Draft> = worlds.filter_map(|entry| Draft::parse(&store.read(entry).ok()?).ok()).map(|file| (file.guid(), file)).collect();
    let mut checked = 0;
    let mut missing = BTreeSet::new();
    for file in stock.values().filter(|file| file.kind(0).is_some_and(|kind| ["SubWorldData", "LevelData", "WorldData"].contains(&kind.name.as_str()))) {
        for at in links(file) {
            let Some((from, id)) = file.imported(at) else { continue };
            let Some(from) = stock.get(&from) else { continue };
            let Some(object) = (0..from.len()).find(|&object| from.object_guid(object) == Some(id)) else { continue };
            let object = name(from, object);
            if object.1 == [0; 4] || !ours.contains(&object) {
                continue;
            }
            checked += 1;
            if !linked.contains(&(object.clone(), kind(file, at))) {
                missing.insert((object.0, bf2042_explorer::bytes::hex(&kind(file, at))));
            }
        }
    }
    assert!(checked >= 4, "the links of the water and of the minimap are seen, but only {checked} were");
    assert!(missing.is_empty(), "objects of the level without a link of theirs: {missing:?}");
}
