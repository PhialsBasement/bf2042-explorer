//! Checks for what is loaded up close, and for worlds that the stock map does
//! not have. A made-up map goes through the same rules as the game's maps.
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use bf2042_explorer::archive::{Archive, Bundle, ChunkItem, Guid, Location, Toc};
use bf2042_explorer::bundle_list::{BundleList, Resource};
use bf2042_explorer::{bytes, ebx_new::{Link, Row}, ebx_write::Draft, kinds, mesh::Mesh, mesh_new, model::Model, names::Names};
use bf2042_explorer::{pictures::{Pictures, Use}, scenery::{Level, Look, NewObject, Place, Source, Surface}, stack::{build_from, Writer}, streaming, texture::Texture};
use glam::{Mat3, Vec2, Vec3};
use image::{Rgba, RgbaImage};
use rayon::prelude::*;
use sha1::{Digest, Sha1};

use crate::store;

const LEVEL: &str = "season01/game/levels/mp_ridge/mp_ridge";
const FOLDER: &str = "season01/game/levels/mp_ridge";
const NEW_FOLDER: &str = "season01/game/levels/mp_empty";
/// A stock world that only has scenery: one dock, and no list of its own for
/// the players.
const SCENERY_WORLD: &str = "mica/game/levels/mp/mp_port/drydock_open";
const WORLDS: [&str; 3] = ["city_1", "city_2", "city_3"];
const BLOCK_SIZE: usize = 0x1_0000;
const POINTER_SIZE: usize = 8;
/// Where a world lists its objects, and a registry its rows.
const OBJECTS_AT: usize = 72;
const ROWS_AT: usize = 32;
const MESH: u32 = 0x49b1_56d4;
const TEXTURE: u32 = 0x6bde_20ba;

/// A table with the archives that it leads to.
struct Map<'a> {
    archive: &'a Archive,
    table: Toc,
}

/// One bundle, and the meta of each of its resources.
struct Opened {
    name: String,
    bundle: Bundle,
    resources: Vec<Resource>,
    /// The hash of the name of each chunk's owner.
    owners: HashMap<Guid, u32>,
    list: Vec<u8>,
}

impl Opened {
    fn chunk(&self, guid: &Guid) -> Option<&ChunkItem> {
        self.bundle.chunks.iter().find(|chunk| chunk.guid == *guid)
    }

    fn first_resource(&self) -> usize {
        self.bundle.items.len() - self.resources.len()
    }

    /// The files of one type, each with its number.
    fn of_kind(&self, kind: u32) -> impl Iterator<Item = (usize, &str, Location)> {
        self.bundle.items.iter().enumerate().filter(move |(_, item)| item.resource == Some(kind)).map(|(number, item)| (number, item.name.as_str(), item.place))
    }

    fn ebx(&self, archive: &Archive, name: &str) -> Option<Draft> {
        let item = self.bundle.items.iter().find(|item| item.resource.is_none() && item.name == name)?;
        Some(Draft::parse(&archive.read(item.place).unwrap()).unwrap())
    }
}

impl Map<'_> {
    fn bundles(&self) -> Vec<Opened> {
        let open = |row| {
            let (list, _, places) = self.table.bundle_parts(self.archive, row).unwrap();
            let parsed = BundleList::parse(&list).unwrap();
            let (resources, owners) = (parsed.resources().copied().collect(), parsed.owners().collect());
            Opened { name: row.name.clone(), bundle: Bundle::parse(&list, &places).unwrap(), resources, owners, list }
        };
        self.table.bundles.par_iter().map(open).collect()
    }

    fn loose(&self) -> HashMap<Guid, Location> {
        self.table.chunks().unwrap().into_iter().collect()
    }
}

/// What is wrong with a texture, by the rules of the game's own.
fn texture_fault(raw: &[u8], meta: &[u8; 16], name: &str, tail: Option<(u32, u32)>, is_loose: bool) -> Option<String> {
    let texture = Texture::parse(raw).ok()?;
    let (streamed, skipped) = (bytes::u16_le(raw, 20).unwrap(), raw[31] as usize);
    if u16::from(meta[4]) != streamed {
        return Some(format!("its header says {streamed}, and the bundle {}", meta[4]));
    }
    if bytes::u32_le(raw, 116).unwrap() != bytes::name_hash(name) {
        return Some("it has the hash of another name".to_owned());
    }
    let skipped_bytes: usize = texture.mips[..skipped].iter().sum();
    let whole: usize = texture.mips.iter().sum();
    match (streamed, tail) {
        (1, _) if !is_loose => Some("it is streamed, and not in the table".to_owned()),
        (1, Some((start, size))) if (start as usize, start as usize + size as usize) != (skipped_bytes, whole) => Some(format!("{skipped} versions are left out, but the bundle starts at {start}")),
        (0 | 1, None) => Some("the bundle has nothing of it".to_owned()),
        (0, _) if skipped > 0 => Some("it leaves out versions that are nowhere".to_owned()),
        _ => None,
    }
}

/// What is wrong with a mesh: where a level says it is, and where it is.
fn mesh_fault(raw: &[u8], in_bundle: impl Fn(&Guid) -> bool, is_loose: impl Fn(&Guid) -> bool) -> Option<String> {
    let mesh = Mesh::parse(raw).unwrap();
    for (level, lod) in mesh.lods.iter().enumerate() {
        let at = bytes::u64_le(raw, 0x20 + 8 * level).unwrap() as usize;
        let says_bundle = bytes::u32_le(raw, at + 0x50).unwrap() & 1 == 1;
        // some have their data in the file itself
        if lod.chunk == [0; 16] {
            continue;
        }
        let place = (in_bundle(&lod.chunk), is_loose(&lod.chunk));
        if place != (says_bundle, !says_bundle) {
            return Some(format!("level {level} says it is in the bundle: {says_bundle}, and in the bundle and table it is {place:?}"));
        }
    }
    None
}

/// A chunk in a bundle has the hash of its owner's name.
fn tag_fault(opened: &Opened, owner: &str, chunk: &Guid) -> Option<String> {
    let tag = opened.owners.get(chunk)?;
    (*tag != bytes::name_hash(owner)).then(|| format!("a chunk of {owner} in {} has another owner", opened.name))
}

/// Faults of the streamed files of a map. Of the game's maps, one file in
/// `step` is enough. Returns how many were checked too.
fn faults(map: &Map, step: usize) -> (usize, Vec<String>) {
    let loose = map.loose();
    let all: Vec<(usize, Vec<String>)> = map.bundles().iter().collect::<Vec<_>>().into_par_iter().map(|opened| {
        let chunks: HashMap<Guid, &ChunkItem> = opened.bundle.chunks.iter().map(|chunk| (chunk.guid, chunk)).collect();
        let first = opened.first_resource();
        let mut wrong = Vec::new();
        let mut checked = 0;
        for (number, name, place) in opened.of_kind(TEXTURE).step_by(step) {
            let raw = map.archive.read(place).unwrap();
            // a few have slices, of which each version has several
            if bytes::u32_le(&raw, 8).unwrap() != 0 {
                continue;
            }
            let chunk: Guid = bytes::array(&raw, 36).unwrap();
            let tail = chunks.get(&chunk).map(|chunk| (chunk.start, chunk.size));
            let fault = texture_fault(&raw, &opened.resources[number - first].meta, name, tail, loose.contains_key(&chunk));
            wrong.extend(fault.map(|fault| format!("{name} in {}: {fault}", opened.name)));
            wrong.extend(tag_fault(opened, name, &chunk));
            checked += 1;
        }
        for (_, name, place) in opened.of_kind(MESH).step_by(step) {
            let raw = map.archive.read(place).unwrap();
            let fault = mesh_fault(&raw, |id| chunks.contains_key(id), |id| loose.contains_key(id));
            wrong.extend(fault.map(|fault| format!("{name} in {}: {fault}", opened.name)));
            wrong.extend(Mesh::parse(&raw).unwrap().lods.iter().filter_map(|lod| tag_fault(opened, name, &lod.chunk)));
            checked += 1;
        }
        let tails = opened.bundle.chunks.iter().filter(|chunk| chunk.start > 0 && !loose.contains_key(&chunk.guid));
        wrong.extend(tails.map(|chunk| format!("{} in {}: only its end is there", bytes::hex(&chunk.guid), opened.name)));
        (checked, wrong)
    }).collect();
    (all.iter().map(|(checked, _)| checked).sum(), all.into_iter().flat_map(|(_, wrong)| wrong).collect())
}

/// The worlds that a world places, by the objects that do it.
fn placed_worlds(world: &Draft) -> Vec<(usize, String)> {
    let places = (0..world.len()).filter(|&object| world.kind(object).unwrap().name == "SubWorldReferenceObjectData");
    places.map(|object| (object, world.text(world.target(world.field(object, "BundleName").unwrap()).unwrap()).unwrap().to_lowercase())).collect()
}

/// Whether a world has collision of its own. That of the
/// terrain and the sea is in files of theirs.
fn has_solid_scenery(world: &Draft) -> bool {
    const PARTS_AT: usize = 96;
    let is_a = |object: &usize, kinds: &[&str]| kinds.contains(&world.kind(*object).unwrap().name.as_str());
    let apart: HashSet<usize> = (0..world.len()).filter(|object| is_a(object, &["TerrainEntityData", "WaterSurfaceEntityData"])).flat_map(|object| {
        let (start, count) = world.list(world.at(object).unwrap() + PARTS_AT).unwrap();
        (0..count).filter_map(move |row| world.target(start + 8 * row))
    }).collect();
    let solid = (0..world.len()).filter(|object| is_a(object, &["FBPhysicsComponentData"]));
    solid.into_iter().any(|object| !apart.contains(&world.at(object).unwrap()))
}

/// What is wrong with a map's worlds: each needs a bundle with its file, and who
/// places it has to list it, for itself and for the players.
fn world_faults(map: &Map) -> Vec<String> {
    let bundles = map.bundles();
    let mut wrong = Vec::new();
    for opened in &bundles {
        let name = opened.name.strip_prefix("win32/").unwrap();
        let Some(world) = opened.ebx(map.archive, name) else {
            wrong.push(format!("{name} has no world"));
            continue;
        };
        let has = |end: &str, resource: Option<u32>| opened.bundle.items.iter().any(|item| item.resource == resource && item.name == format!("{name}{end}"));
        let kinds: HashSet<&str> = (0..world.len()).map(|object| world.kind(object).unwrap().name.as_str()).collect();
        if kinds.contains("StaticModelGroupEntityData") && !has("/meshvariationdb_win32", None) {
            wrong.push(format!("{name} has scenery, and no materials for it"));
        }
        let solid = has("/staticmodelgroup.physics", None) && has("/staticmodelgroup.physics", kinds::resource("physics").unwrap());
        if has_solid_scenery(&world) && !solid {
            wrong.push(format!("{name} is solid, and has no collision"));
        }
        let (start, count) = if world.target(world.at(0).unwrap() + OBJECTS_AT).is_some() { world.list(world.at(0).unwrap() + OBJECTS_AT).unwrap() } else { (0, 0) };
        let listed: HashSet<usize> = (0..count).filter_map(|row| world.target(start + POINTER_SIZE * row)).collect();
        let registry = opened.ebx(map.archive, &format!("{name}_networkregistry_win32"));
        let known: HashSet<(Guid, Guid)> = registry.iter().flat_map(|file| file.needs().copied()).collect();
        for (object, placed) in placed_worlds(&world) {
            if !listed.contains(&world.at(object).unwrap()) {
                wrong.push(format!("{name} does not list {placed}"));
            }
            if !known.contains(&(world.guid(), world.object_guid(object).unwrap())) {
                wrong.push(format!("the players are not told of {placed}"));
            }
            if !bundles.iter().any(|other| other.name == format!("win32/{placed}")) {
                wrong.push(format!("{placed} has no bundle"));
            }
        }
    }
    wrong
}

/// Bytes of all meshes that a map keeps loaded, which are those in its bundles.
fn always_loaded(map: &Map) -> u64 {
    const LEVELS_AT: usize = 0x20;
    const FLAGS: usize = 0x50;
    const IN_BUNDLE: u32 = 1;
    const INDEX_BYTES: usize = 88;
    const VERTEX_BYTES: usize = 92;
    let mut known = HashSet::new();
    let meshes: Vec<(String, Location)> = map.bundles().iter().filter(|opened| !opened.name.contains("zonestreamer"))
        .flat_map(|opened| opened.of_kind(MESH).map(|(_, name, place)| (name.to_owned(), place)).collect::<Vec<_>>())
        .filter(|(name, _)| known.insert(name.clone())).collect();
    meshes.into_par_iter().map(|(_, place)| {
        let raw = map.archive.read(place).unwrap();
        let word = |at: usize| bytes::u32_le(&raw, at).unwrap();
        let levels = (0..6).map(|level| bytes::u64_le(&raw, LEVELS_AT + 8 * level).unwrap() as usize).filter(|at| *at != 0);
        levels.filter(|at| word(at + FLAGS) & IN_BUNDLE != 0).map(|at| u64::from(word(at + INDEX_BYTES)) + u64::from(word(at + VERTEX_BYTES))).sum::<u64>()
    }).sum()
}

/// Meshes that a part of the map lists materials for, and that the map does not
/// have. Every new part still listed those of the world that it is made like.
fn lost_meshes(map: &Map) -> Vec<String> {
    const ROW_SIZE: usize = 32;
    const MESH_AT: usize = 8;
    let bundles = map.bundles();
    let files = || bundles.iter().flat_map(|opened| opened.bundle.items.iter().filter(|item| item.resource.is_none()));
    let open = |place| Draft::parse(&map.archive.read(place).unwrap()).unwrap();
    let there: HashSet<Guid> = files().filter(|item| item.name.ends_with("_mesh")).map(|item| open(item.place).guid()).collect();
    files().filter(|item| item.name.contains("/city_") && item.name.ends_with("/meshvariationdb_win32")).filter_map(|item| {
        let file = open(item.place);
        let (start, count) = file.list(file.field(0, "Entries").unwrap()).unwrap();
        let lost = (0..count).filter(|row| !file.imported(start + ROW_SIZE * row + MESH_AT).is_some_and(|(mesh, _)| there.contains(&mesh))).count();
        (lost > 0).then(|| format!("{}: {lost} of {count}", item.name))
    }).collect()
}

/// Data files that name a resource by a number that nothing has. The server
/// crashed on the collision of a new world, which had another number.
fn lost_resources(map: &Map, others: &HashSet<u64>) -> Vec<String> {
    let bundles = map.bundles();
    let there: HashSet<u64> = bundles.iter().flat_map(|opened| opened.resources.iter().map(|resource| resource.id)).collect();
    let files = bundles.iter().flat_map(|opened| opened.bundle.items.iter().filter(|item| item.resource.is_none()));
    files.collect::<Vec<_>>().into_par_iter().filter_map(|item| {
        let raw = map.archive.read(item.place).unwrap();
        let file = Draft::parse(&raw).unwrap();
        let numbers = (0..raw.len()).step_by(POINTER_SIZE).filter(|&at| file.resource_at(at)).map(|at| bytes::u64_le(file.read(at, POINTER_SIZE).unwrap(), 0).unwrap());
        let lost = numbers.filter(|number| *number != 0 && !there.contains(number) && !others.contains(number)).count();
        (lost > 0).then(|| item.name.clone())
    }).collect()
}

/// The numbers of all resources that the game has loaded before any map.
fn early_resources(store: &bf2042_explorer::store::Store) -> HashSet<u64> {
    let early = ["globals", "ui", "prologue", "flow_startuplevel", "characters"];
    let tables = store.archive.tables().into_iter().filter(|path| early.contains(&path.file_stem().unwrap().to_string_lossy().as_ref()));
    tables.flat_map(|path| Map { archive: &store.archive, table: Toc::open(&path).unwrap() }.bundles()).flat_map(|opened| opened.resources.into_iter().map(|resource| resource.id)).collect()
}

fn stock_maps(store: &bf2042_explorer::store::Store) -> Vec<PathBuf> {
    store.archive.tables().into_iter().filter(|path| path.file_stem().unwrap().to_string_lossy().starts_with("mp_")).collect()
}

#[test]
fn streamed_files_of_the_games_maps_are_where_they_say() {
    let Some(store) = store() else { return };
    let one_in = 25; // files, which keeps this to seconds
    let results: Vec<_> = stock_maps(store).iter().map(|path| faults(&Map { archive: &store.archive, table: Toc::open(path).unwrap() }, one_in)).collect();
    let checked: usize = results.iter().map(|(checked, _)| checked).sum();
    let wrong: Vec<&String> = results.iter().flat_map(|(_, wrong)| wrong).collect();
    println!("{checked} files of {} maps", results.len());
    assert!(checked > 5000 && wrong.is_empty(), "{} of {checked}, such as {:?}", wrong.len(), wrong.first());
}

#[test]
fn the_games_world_textures_leave_out_as_many_versions_as_ours_would() {
    let Some(store) = store() else { return };
    let one_in = 10; // textures
    let count = |group: streaming::Group| {
        let textures = store.index.entries.par_iter().filter(|entry| store.kind(entry) == kinds::TEXTURE).collect::<Vec<_>>();
        let fits = |entry: &&bf2042_explorer::index::Entry| {
            let raw = store.read(entry).unwrap();
            let is_of_group = raw[120..136].split(|byte| *byte == 0).next() == Some(group.name.as_bytes());
            let (is_plain, is_streamed) = (bytes::u32_le(&raw, 8).unwrap() == 0, raw[20] == 1);
            if !is_of_group || !is_plain || !is_streamed {
                return None;
            }
            let texture = Texture::parse(&raw).ok()?;
            let skipped = group.skipped(&texture.mips);
            let mark = if skipped > 0 { group.mark } else { 0 };
            Some(raw[31] as usize == skipped && bytes::u32_le(&raw, 32).unwrap() == mark)
        };
        let found: Vec<bool> = textures.into_par_iter().step_by(one_in).filter_map(|entry| fits(&entry)).collect();
        (found.iter().filter(|fits| **fits).count(), found.len())
    };
    for group in [streaming::WORLD_COLOUR, streaming::WORLD_NORMAL] {
        let (fitting, all) = count(group);
        println!("{}: {fitting} of {all}", group.name);
        assert!(all > 200 && fitting * 100 >= all * 98, "{}: {fitting} of {all}", group.name);
    }
}

fn block(size: f32) -> Model {
    let positions = vec![Vec3::ZERO, Vec3::X * size, Vec3::Z * size, Vec3::Y * size];
    Model {
        normals: vec![Vec3::Y; positions.len()],
        uvs: vec![Vec2::ZERO, Vec2::X, Vec2::Y, Vec2::ONE],
        influences: vec![vec![(0, 1.0)]; positions.len()],
        positions,
        indices: vec![0, 1, 2, 0, 3, 1, 0, 2, 3, 1, 3, 2],
        joints: Vec::new(),
    }
}

/// A picture that is different for every number.
fn picture(side: u32, number: u8) -> RgbaImage {
    RgbaImage::from_fn(side, side, |x, y| Rgba([(x / 8) as u8, (y / 8) as u8, number, 80]))
}

fn id_of(name: &str) -> Guid {
    let sum = Sha1::digest(name);
    std::array::from_fn(|i| sum[i])
}

/// Save a world with one object and nothing else, like the stock world that only
/// has scenery: its file, its materials and its collision.
fn save_world(output: &Writer, name: &str, at: Vec3) {
    let store = store().unwrap();
    let path = format!("{FOLDER}/{name}");
    let look = Look { name: "Stone".to_owned(), kind: Surface::Solid, colour: picture(8, 1), normal: None, shine: None, glow: None };
    let source = Source { levels: vec![vec![block(4.0)]; 3], looks: vec![look], for_soldiers: block(4.0), for_bullets: block(4.0) };
    let object = NewObject::new(store, &format!("mods/test/{name}_block"), source).unwrap();
    let mut level = Level::open(store, SCENERY_WORLD).unwrap();
    level.replace(&object, &[Place { turn: Mat3::IDENTITY, at }]).unwrap();
    output.new_bundle(&path).unwrap();
    object.save(output, &path).unwrap();

    // the level writes files that go by the stock world's name
    let draft = tempfile::tempdir().unwrap();
    level.save(&Writer::at(draft.path())).unwrap();
    let collision = "/staticmodelgroup.physics";
    let mut files = ["", "/meshvariationdb_win32", collision].map(|end| (end, Draft::parse(&std::fs::read(draft.path().join(format!("{SCENERY_WORLD}{end}.ebx"))).unwrap()).unwrap()));
    let world = &mut files[0].1;
    // its one layer is another file of the stock map
    let objects = world.at(0).unwrap() + OBJECTS_AT;
    world.keep_rows(objects, POINTER_SIZE, &|file, row| (0..file.len()).any(|object| Some(file.at(object).unwrap()) == file.target(row) && !file.kind(object).unwrap().name.contains("Layer"))).unwrap();
    let own_name = world.at(0).unwrap() + 24;
    world.put_row(own_name, &Row { data: vec![0; POINTER_SIZE], links: vec![(0, Link::Text(path.clone()))] }).unwrap();

    let old_ids: Vec<Guid> = files.iter().flat_map(|(_, file)| [Some(file.guid()), file.object_guid(0)]).flatten().collect();
    let resource = Resource { kind: kinds::resource("physics").flatten().unwrap(), id: u64::from_le_bytes(std::array::from_fn(|i| id_of(&path)[i])) | 1, meta: [0; 16] };
    for (end, file) in &files {
        let mut data = file.to_bytes();
        for id in &old_ids {
            bytes::replace(&mut data, id, &id_of(&format!("{path} {}", bytes::hex(id))));
        }
        output.new_ebx(&path, &format!("{path}{end}"), &data).unwrap();
    }
    let shapes = std::fs::read(draft.path().join(format!("{SCENERY_WORLD}{collision}.physics"))).unwrap();
    output.new_resource(&path, &format!("{path}{collision}"), resource, &shapes).unwrap();
}

/// Place the new worlds in the level, and tell the players.
fn place_worlds(map: &Path) {
    let open = |end: &str| (map.join(format!("{LEVEL}{end}.ebx")), Draft::parse(&std::fs::read(map.join(format!("{LEVEL}{end}.ebx"))).unwrap()).unwrap());
    let ((level_path, mut level), (registry_path, mut registry)) = (open(""), open("_networkregistry_win32"));
    for name in WORLDS {
        let id = id_of(&format!("place {name}"));
        let (gameplay, _) = placed_worlds(&level).into_iter().find(|(_, path)| path.ends_with("/gameplay")).unwrap();
        let new = level.copy(gameplay, id).unwrap();
        let text = Row { data: vec![0; POINTER_SIZE], links: vec![(0, Link::Text(format!("Season01/Game/Levels/MP_Ridge/{name}")))] };
        level.put_row(level.field(new, "BundleName").unwrap(), &text).unwrap();
        let row = level.grow(level.at(0).unwrap() + OBJECTS_AT, 1, POINTER_SIZE).unwrap();
        level.point(row, level.at(level.number_of(&id).unwrap()).unwrap()).unwrap();
        let row = registry.grow(registry.at(0).unwrap() + ROWS_AT, 1, POINTER_SIZE).unwrap();
        registry.import(row, level.guid(), id).unwrap();
    }
    std::fs::write(level_path, level.to_bytes()).unwrap();
    std::fs::write(registry_path, registry.to_bytes()).unwrap();
}

fn copy_folder(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let (path, target) = (entry.path(), to.join(entry.file_name()));
        if path.is_dir() { copy_folder(&path, &target) } else { std::fs::copy(path, target).map(|_| ()).unwrap() }
    }
}

const TOWER: &str = "mods/test/tower_mesh";
const TOWER_LEVELS: usize = 4;

/// The mod of the made-up map: MP_Empty with new worlds in it, a mesh with many
/// levels of detail, and pictures of several sizes.
fn save_mod(mods: &Path) {
    let store = store().unwrap();
    let maps = mods.join("test/maps");
    copy_folder(crate::new_map::empty().unwrap(), &maps);
    let output = Writer::at(&maps.join("MP_Empty"));
    for (number, name) in WORLDS.iter().enumerate() {
        save_world(&output, name, Vec3::X * 100.0 * number as f32);
    }
    place_worlds(&maps.join("MP_Empty"));

    let models: Vec<Model> = (0..TOWER_LEVELS).map(|level| block(10.0 - level as f32)).collect();
    let levels: Vec<mesh_new::Level> = models.iter().map(|model| mesh_new::Level { parts: vec![mesh_new::Part { name: "Stone", surface: Surface::Solid, material: 0, model }] }).collect();
    let ids: Vec<Guid> = (0..TOWER_LEVELS).map(|level| id_of(&format!("{TOWER}/{level}"))).collect();
    let mesh = mesh_new::build(TOWER, &levels, &ids).unwrap();
    output.new_mesh(LEVEL, TOWER, Resource { kind: MESH, id: 0x1234_5679, meta: mesh.meta }, mesh.file, &mesh.chunks).unwrap();

    let mut pictures = Pictures::new(store, &output, LEVEL, "mods/test/pictures");
    for side in [2048, 512, 64] {
        pictures.add(&picture(side, 0), Use::Colour).unwrap();
    }
}

struct Made {
    /// A folder like the game's, with the game's own files and the new overlay.
    root: tempfile::TempDir,
    archive: Archive,
}

impl Made {
    fn live(&self) -> PathBuf {
        self.root.path().join("Mods")
    }

    fn map(&self) -> Map<'_> {
        Map { archive: &self.archive, table: Toc::open(&self.live().join(format!("Data/Win32/{NEW_FOLDER}/mp_empty.toc"))).unwrap() }
    }
}

/// The made-up map, built once for all checks. Only links to the game's files
/// are in its folder, which are read and never written.
#[cfg(unix)]
fn made() -> Option<&'static Made> {
    static MADE: OnceLock<Option<Made>> = OnceLock::new();
    MADE.get_or_init(|| {
        let store = store()?;
        let root = tempfile::tempdir().unwrap();
        for part in ["Data", "Patch"] {
            std::os::unix::fs::symlink(store.archive.root.join(part), root.path().join(part)).unwrap();
        }
        save_mod(&root.path().join("Overlays"));
        build_from(store, &root.path().join("Overlays"), &root.path().join("Mods")).unwrap();
        let archive = Archive::open(root.path()).unwrap().with_mods();
        Some(Made { root, archive })
    }).as_ref()
}

#[test]
#[cfg(unix)]
fn a_map_can_have_worlds_that_its_stock_map_does_not() {
    let Some(made) = made() else { return };
    let map = made.map();
    let names: HashSet<String> = map.table.bundles.iter().map(|row| row.name.clone()).collect();
    let wanted = ["mp_empty", "gameplay", "conquestsmall0"].iter().chain(&WORLDS).map(|name| format!("win32/{NEW_FOLDER}/{name}")).collect();
    assert_eq!(names, wanted);
    assert_eq!(world_faults(&map), Vec::<String>::new());

    let level = map.bundles().into_iter().find(|opened| opened.name.ends_with("/mp_empty")).unwrap().ebx(&made.archive, &format!("{NEW_FOLDER}/mp_empty")).unwrap();
    let placed: HashSet<String> = placed_worlds(&level).into_iter().map(|(_, name)| name).collect();
    assert_eq!(placed, ["gameplay"].iter().chain(&WORLDS).map(|name| format!("{NEW_FOLDER}/{name}")).collect());
}

/// The same rules for the worlds of the game's maps, but that some place worlds
/// for other machines, which are not in this copy of the game.
#[test]
fn worlds_of_the_games_maps_follow_the_rules_for_ours() {
    let Some(store) = store() else { return };
    for name in ["mp_ridge.toc", "mp_port.toc", "mp_rural.toc"] {
        let path = stock_maps(store).into_iter().find(|path| path.ends_with(name)).unwrap();
        let faults = world_faults(&Map { archive: &store.archive, table: Toc::open(&path).unwrap() });
        let of_others = ["_gen4 has no bundle", "_small has no bundle"];
        let wrong: Vec<_> = faults.iter().filter(|fault| !of_others.iter().any(|end| fault.ends_with(end))).collect();
        assert!(wrong.is_empty(), "{name}: {wrong:?}");
    }
}

#[test]
#[cfg(unix)]
fn streamed_files_of_a_new_map_are_where_they_say() {
    let Some(made) = made() else { return };
    let (checked, wrong) = faults(&made.map(), 1);
    assert!(checked > 1000 && wrong.is_empty(), "{} of {checked}, such as {:?}", wrong.len(), wrong.first());
}

/// A bundle only has the small versions of a large picture, and the map's table
/// has all of it.
#[test]
#[cfg(unix)]
fn a_large_picture_is_streamed() {
    let Some(made) = made() else { return };
    let map = made.map();
    let level = map.bundles().into_iter().find(|opened| opened.name.ends_with("/mp_empty")).unwrap();
    let found = |side: usize| {
        let of_ours = level.of_kind(TEXTURE).filter(|(_, name, _)| name.starts_with("mods/test/pictures/"));
        of_ours.map(|(_, _, place)| made.archive.read(place).unwrap()).find(|raw| Texture::parse(raw).unwrap().width == side).unwrap()
    };
    // in bytes: 256 by 256 and all smaller ones
    let small_versions = 87_408;
    for (side, skipped, in_bundle) in [(2048, 3, small_versions), (512, 1, small_versions), (64, 0, 5_488)] {
        let raw = found(side);
        let chunk = level.chunk(&Texture::parse(&raw).unwrap().chunk).unwrap();
        assert_eq!((raw[31], chunk.size), (skipped, in_bundle), "{side}");
    }

    let texture = Texture::parse(&found(2048)).unwrap();
    let whole = made.archive.read(map.loose()[&texture.chunk]).unwrap();
    let seen = texture.picture(&whole, 0).unwrap();
    let (x, y) = (1000, 300);
    let (wanted, got) = (picture(2048, 0).get_pixel(x, y).0, seen.get_pixel(x, y).0);
    assert!(wanted.iter().zip(got).all(|(a, b)| a.abs_diff(b) <= 2), "{wanted:?} {got:?}");
    let chunk = level.chunk(&texture.chunk).unwrap();
    assert!(whole.ends_with(&made.archive.read(chunk.place).unwrap()), "the bundle has the end of it");
    assert_eq!(chunk.start as usize % BLOCK_SIZE, 0);
}

/// The list has the sum of each file as its archive has it. For a chunk it is
/// that of the whole chunk, as in the game's lists.
#[test]
#[cfg(unix)]
fn sums_in_the_lists_are_those_of_the_data() {
    let Some(made) = made() else { return };
    let map = made.map();
    let loose = map.loose();
    let is_new = |place: Location| made.live().join(made.archive.cas_inside(place.cas).unwrap()).exists();
    let mut checked = 0;
    for opened in map.bundles() {
        let files = opened.bundle.items.iter().map(|item| (item.name.clone(), item.place));
        let chunks = opened.bundle.chunks.iter().map(|chunk| (bytes::hex(&chunk.guid), if chunk.start > 0 { loose[&chunk.guid] } else { chunk.place }));
        for (number, (name, place)) in files.chain(chunks).enumerate().filter(|(_, (_, place))| is_new(*place)) {
            let sum: [u8; 20] = bytes::array(&opened.list, 36 + 20 * number).unwrap();
            assert_eq!(sum[..], Sha1::digest(made.archive.read_packed(place).unwrap())[..], "{name} in {}", opened.name);
            checked += 1;
        }
    }
    assert!(checked > 50, "{checked}");
}

#[test]
#[cfg(unix)]
fn the_near_levels_of_a_mesh_are_streamed() {
    let Some(made) = made() else { return };
    let map = made.map();
    let level = map.bundles().into_iter().find(|opened| opened.name.ends_with("/mp_empty")).unwrap();
    let (_, _, place) = level.of_kind(MESH).find(|(_, name, _)| *name == TOWER).unwrap();
    let mesh = Mesh::parse(&made.archive.read(place).unwrap()).unwrap();
    let loose = map.loose();
    let is_streamed: Vec<bool> = mesh.lods.iter().map(|lod| loose.contains_key(&lod.chunk)).collect();
    assert_eq!(is_streamed, [true, true, false, false]);
    for (number, lod) in mesh.lods.iter().enumerate() {
        let place = loose.get(&lod.chunk).copied().unwrap_or_else(|| level.chunk(&lod.chunk).unwrap().place);
        let shapes = lod.shapes_in(&made.archive.read(place).unwrap()).unwrap();
        let widest = shapes[0].positions.iter().map(|point| point[0]).fold(0.0, f32::max);
        assert_eq!(widest, 10.0 - number as f32, "level {number}");
    }
}

#[test]
fn a_picture_gets_the_nearest_sides_that_textures_can_have() {
    for (side, wanted) in [(1, 1), (64, 64), (1025, 1024), (700, 512), (800, 1024)] {
        let texture = Texture::like(&RgbaImage::new(side, side), true, [1; 16]).unwrap();
        assert_eq!((texture.width, texture.height), (wanted, wanted), "{side}");
    }
}

#[test]
fn a_picture_is_saved_once_however_often_it_is_used() {
    let Some(store) = store() else { return };
    let folder = tempfile::tempdir().unwrap();
    let output = Writer::at(folder.path());
    let mut pictures = Pictures::new(store, &output, LEVEL, "mods/test/pictures");
    let first = pictures.add(&picture(16, 1), Use::Colour).unwrap();
    assert_eq!(pictures.add(&picture(16, 1), Use::Colour).unwrap(), first);
    assert_ne!(pictures.add(&picture(16, 1), Use::Normal).unwrap(), first, "a colour is read in another way");
    assert_ne!(pictures.add(&picture(16, 2), Use::Colour).unwrap(), first);
    assert_eq!(pictures.count(), 3);
}

#[test]
fn a_map_that_is_made_again_keeps_what_is_the_same_and_drops_the_rest() {
    let Some(store) = store() else { return };
    let folder = tempfile::tempdir().unwrap();
    let chunks = || {
        let mut out = Vec::new();
        let mut waiting = vec![folder.path().to_owned()];
        while let Some(path) = waiting.pop() {
            for path in std::fs::read_dir(path).unwrap().map(|entry| entry.unwrap().path()) {
                if path.is_dir() { waiting.push(path) } else if path.extension().is_some_and(|end| end == "chunk") { out.push((std::fs::metadata(&path).unwrap().modified().unwrap(), path)) }
            }
        }
        out.sort();
        out
    };
    let make = |numbers: &[u8]| {
        let output = Writer::at(folder.path());
        let mut pictures = Pictures::new(store, &output, LEVEL, "mods/test/pictures");
        numbers.iter().for_each(|number| assert!(pictures.add(&picture(16, *number), Use::Colour).is_ok()));
        output.prune().unwrap();
    };
    make(&[1, 2]);
    let before = chunks();
    make(&[2, 3]);
    let after = chunks();
    assert_eq!((before.len(), after.len()), (2, 2));
    assert_eq!(after.iter().filter(|file| before.contains(file)).count(), 1, "picture 2 was not written again");
}

#[test]
fn names_that_the_game_cannot_tell_apart_are_an_error() {
    let Some(store) = store() else { return };
    let mut names = Names::of(store);
    // among 2^32 hashes, two of about 80,000 names have the same one
    let (first, second) = (0u32..).map(|number| format!("mods/test/{number:x}")).scan(HashMap::new(), |known, name| {
        Some(known.insert(bytes::name_hash(&name), name.clone()).map(|other| (other, name)))
    }).flatten().next().unwrap();
    names.claim(TEXTURE, &first).unwrap();
    names.claim(TEXTURE, &first).unwrap();
    assert!(names.claim(TEXTURE, &second).is_err(), "{first} and {second}");
    assert!(!names.is_free("common/shaders/textures/debug/ta_debugnormal"), "a texture of the game's");
}

/// Everything about a new bundle that would only fail in the game.
#[test]
fn a_new_bundle_that_cannot_work_is_an_error() {
    let Some(store) = store() else { return };
    let build = |fill: &dyn Fn(&Writer)| {
        let folder = tempfile::tempdir().unwrap();
        let output = Writer::at(&folder.path().join("Overlays/test/maps/MP_Empty"));
        fill(&output);
        output.map("mp_ridge\nTest\n").unwrap();
        build_from(store, &folder.path().join("Overlays"), &folder.path().join("Mods")).map(|_| ()).map_err(|e| e.to_string())
    };
    let world = format!("{FOLDER}/city");
    let ebx = store.read(&store.index.entries[store.find(SCENERY_WORLD, kinds::EBX).unwrap()]).unwrap();
    let error = |fill: &dyn Fn(&Writer)| build(fill).unwrap_err();
    assert!(error(&|output| output.new_bundle(&world).unwrap()).contains("no world of its name"));
    assert!(error(&|output| output.new_ebx(&world, &world, &ebx).unwrap()).contains("has no bundle"));
    assert!(error(&|output| {
        output.new_bundle("mods/city").unwrap();
        output.new_ebx("mods/city", "mods/city", &ebx).unwrap();
    }).contains("cannot be a new bundle"));
    assert!(error(&|output| {
        output.new_bundle(&world).unwrap();
        output.new_ebx(&world, &world, &ebx).unwrap();
    }).contains("no world of the map places"));
    assert!(error(&|output| output.streamed_chunk(LEVEL, TOWER, &[1; 16], &[0; 100], 50).unwrap()).contains("cannot be cut"));
}

/// The city that is converted on this PC, when it is there: the same rules as
/// for the game's maps, on all of its files.
#[test]
fn a_converted_city_follows_the_rules_of_the_games_maps() {
    let Some(store) = store() else { return };
    let work = PathBuf::from(std::env::var("HOME").unwrap()).join(".cache/bf2042-work");
    let mods = work.join("citymods");
    if !mods.exists() {
        return;
    }
    // beside the game's own data, which is only linked
    let root = work.join("cityroot");
    std::fs::create_dir_all(&root).unwrap();
    if !root.join("Data").exists() {
        std::os::unix::fs::symlink(store.archive.root.join("Data"), root.join("Data")).unwrap();
    }
    build_from(store, &mods, &root.join("Mods")).unwrap();
    let archive = Archive::open(&root).unwrap().with_mods();
    let table = root.join("Mods/Data/Win32/season01/game/levels/mp_vicec/mp_vicec.toc");
    let map = Map { archive: &archive, table: Toc::open(&table).unwrap() };
    let lost = lost_resources(&map, &early_resources(store));
    assert!(lost.is_empty(), "{} files name a resource that is not there, such as {:?}", lost.len(), &lost[..lost.len().min(4)]);
    let lost = lost_meshes(&map);
    assert!(lost.is_empty(), "{} parts list materials of missing meshes: {:?}", lost.len(), &lost[..lost.len().min(4)]);
    // the client crashed on a city of 12,158 meshes
    let meshes: HashSet<String> = map.bundles().iter().flat_map(|opened| opened.of_kind(MESH).map(|(_, name, _)| name.to_owned()).collect::<Vec<_>>()).collect();
    let (room, characters) = (4096, 1299);
    println!("{} meshes", meshes.len());
    assert!(meshes.len() + characters < room, "{} meshes", meshes.len());
    // rooms were grey where a mesh had 30 surfaces and more: 20 pictures and the plain colours fit
    let most_surfaces = 21;
    let crowded: Vec<String> = map.bundles().iter().flat_map(|opened| opened.of_kind(MESH).filter(|(_, name, _)| name.starts_with("mods/"))
        .map(|(_, name, place)| (name.to_owned(), Mesh::parse(&archive.read(place).unwrap()).unwrap())).collect::<Vec<_>>())
        .filter(|(_, mesh)| mesh.lods.iter().flat_map(|lod| &lod.sections).any(|section| section.material >= most_surfaces)).map(|(name, _)| name).collect();
    assert!(crowded.is_empty(), "{} meshes have more than {most_surfaces} surfaces, such as {:?}", crowded.len(), crowded.first());
    // houses across the street showed their farthest version when this was 276 MB
    let game = ["mp_hourglass", "mp_kaleidoscope", "mp_ridge"].map(|name| {
        let table = store.archive.tables().into_iter().find(|path| path.file_stem().unwrap().to_string_lossy() == name).unwrap();
        always_loaded(&Map { archive: &store.archive, table: Toc::open(&table).unwrap() })
    });
    let (ours, most) = (always_loaded(&map), game.into_iter().max().unwrap());
    println!("{} MB of meshes are always loaded, and at most {} MB in the game's maps", ours >> 20, most >> 20);
    assert!(ours < most, "{ours} bytes of meshes are always loaded, and {most} in the game's maps");
    let wrong = world_faults(&map);
    assert!(wrong.is_empty(), "{} faults of worlds, such as {:?}", wrong.len(), &wrong[..wrong.len().min(4)]);
    let (checked, wrong) = faults(&map, 1);
    println!("{checked} textures and meshes, {} bundles", map.table.bundles.len());
    assert!(wrong.is_empty(), "{} of {checked}, such as {:?}", wrong.len(), &wrong[..wrong.len().min(4)]);
}
