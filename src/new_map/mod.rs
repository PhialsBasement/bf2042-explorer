//! Make a map of its own from a plan.
//!
//! Its worlds are written from nothing. They have the game's rules, two bases,
//! a sky of its own and the objects of the plan; no ground, and nothing of
//! another map. With them come the files that every map loads for a match, and
//! the tables that the game compiled for them.
mod area;
mod blocks;
pub mod briefing;
mod carry;
mod far;
mod level;
pub mod plan;
pub mod shapes;
mod depths;
mod front;
mod leaps;
mod light;
mod looks;
mod paths;
mod sea;
mod sky;
mod soldiers;
mod stands;
pub mod names;
mod push;
pub(crate) mod teams;
mod terrain;
mod vehicles;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use glam::{Mat3, Vec3};
use rayon::prelude::*;
use sha1::{Digest, Sha1};

use crate::archive::Guid;
use crate::boxes::Bounds;
use crate::ebx_write::Draft;
use crate::model::Model;
use crate::scripting::{self, Engine};
use crate::scenery::{File, Level, Look, NewObject, Place, Source, Surface};
use crate::stack::Writer;
use crate::store::Store;
use crate::{kinds, navmesh, Error, Result};
use depths::{Depths, Face};
use level::Worlds;
use plan::{Mode, Object, Plan, Shape};
pub(crate) use carry::REGISTRY;
pub(crate) use front::{flag_of, sector_of};
pub use teams::{add_to_menu, faction_number};

/// The stock map that the compiled tables are read from: the game's shaders,
/// animations and materials, which every map has a copy of. New maps have a
/// name of the same length.
pub(crate) const LIKE: &str = "mp_ridge";
pub(crate) const FOLDER: &str = "season01/game/levels/mp_ridge";
const POINTER_SIZE: usize = 8;
/// How many soldiers can appear around a flag at once.
const SPAWNS_AT_FLAG: usize = 24;
const FACE_LIMIT: usize = 100_000;

impl Mode {
    /// What the file with this mode's part of a map is called.
    fn file(self) -> &'static str {
        match self {
            Mode::ConquestSmall0 => "conquestsmall0",
            Mode::Conquest0 => "conquest0",
            Mode::Breakthrough0 => "breakthrough0",
        }
    }

    fn rules(self) -> &'static str {
        if self.is_breakthrough() { "gamemodes/breakthrough/level/gm_breakthrough" } else { "gamemodes/conquest/level/gm_conquest" }
    }

    /// The playlists that offer the map, by their modes. Its
    /// rules are in the level, so all of these have the same.
    fn listed_in(self) -> &'static str {
        if self.is_breakthrough() { "Breakthrough0" } else { "ConquestSmall0 Conquest0" }
    }
}

/// The game's files, by path and by id.
struct Files<'a> {
    store: &'a Store,
    known: HashMap<Guid, usize>,
}

impl<'a> Files<'a> {
    fn new(store: &'a Store) -> Files<'a> {
        Files { store, known: store.index.entries.iter().enumerate().filter_map(|(i, entry)| Some((entry.guid?, i))).collect() }
    }

    fn open(&self, path: &str) -> Result<Draft> {
        let file = self.store.find(path, kinds::EBX).ok_or_else(|| Error::new(format!("the game has no {path}")))?;
        Draft::parse(&self.store.read(&self.store.index.entries[file])?)
    }

    fn path(&self, guid: &Guid) -> Option<&str> {
        self.known.get(guid).map(|&file| self.store.index.entries[file].path.as_str())
    }

    /// The name of the file that an object places.
    fn placed(&self, file: &Draft, object: usize) -> Option<&str> {
        let at = file.field(object, "Blueprint").ok()?;
        self.path(&file.imported(at)?.0)?.rsplit('/').next()
    }
}

/// An id that is always the same for a name, so that a map that is made twice
/// has the same files.
pub(crate) fn id_of(name: &str) -> Guid {
    let sum = Sha1::digest(name);
    std::array::from_fn(|i| sum[i])
}

/// Ids for the objects behind a file's main one, in the order they must have.
fn ordered_ids(names: impl Iterator<Item = String>) -> Vec<Guid> {
    let mut ids: Vec<Guid> = names.map(|name| id_of(&name)).collect();
    ids.sort();
    ids
}

fn is_a(file: &Draft, object: usize, kind: &str) -> bool {
    file.kind(object).is_some_and(|known| known.name == kind)
}

/// What was made, to tell the maker.
pub struct Summary {
    pub files: usize,
    pub objects: usize,
    pub copies: usize,
    pub spawns: usize,
    /// For bots on foot, and then in vehicles.
    pub ways: Vec<Ways>,
}

/// Where one kind of bot can go.
pub struct Ways {
    pub name: &'static str,
    pub areas: usize,
    /// Vaults, climbs and drops.
    pub leaps: usize,
    /// Of its mesh.
    pub bytes: usize,
    /// Bases and flags with no way from the first base.
    pub cut_off: Vec<[f32; 3]>,
}

/// Make the map and save it. `folder` is where the plan's models and pictures
/// are.
pub fn make(store: &Store, plan: &Plan, folder: &Path, output: &Writer) -> Result<Summary> {
    plan.check()?;
    let files = Files::new(store);
    let bundle = format!("{FOLDER}/{LIKE}");
    let own_path = |name: &str| format!("mods/{}/{}", plan.mod_name, name).to_lowercase();

    // all of it before anything is saved, so that a bad plan leaves no half map
    let mut objects = Vec::new();
    let solid = area::solid_faces(plan, folder)?;
    // the plan's own objects, which bots walk on and around
    let mut placed: Vec<Face> = Vec::new();
    for object in &plan.objects {
        let named = |e: Error| Error::new(format!("{}: {e}", object.name));
        let source = source(object, folder).map_err(named)?;
        let places: Vec<Place> = object.places.iter().map(|place| Place { turn: Mat3::from_rotation_y(place.turn.to_radians()), at: Vec3::from(place.at) }).collect();
        let shape = &source.for_soldiers;
        for place in &places {
            placed.extend(shape.indices.as_chunks().0.iter().map(|face: &[u32; 3]| face.map(|corner| place.turn * shape.positions[corner as usize] + place.at)));
        }
        objects.push((NewObject::new(store, &own_path(&object.name), source).map_err(named)?, places));
    }
    let scan = plan.sky.as_deref().map(|name| inside(folder, name)).transpose()?;
    let sky = sky::make(&files, &own_path("sky"), &plan.sun, scan.as_deref())?;
    let mut scenery = Level::open(store, &bundle)?;
    if !objects.is_empty() {
        scenery.replace_all(&objects)?;
    }
    let to_walk_on = [solid.as_slice(), &placed].concat();
    let (city, paths) = rayon::join(|| area::build(store, plan, folder, output), || Paths::make(plan, &to_walk_on, &own_path("paths")));
    let (city, paths) = (city?, paths?);
    let corners = objects.iter().flat_map(|(object, places)| {
        let corners = object.bounds().corners();
        places.iter().flat_map(move |place| corners.map(|corner| place.turn * corner + place.at))
    });
    let reach = Bounds::around(corners.chain(plan.bases.iter().map(|base| Vec3::from(base.at))));
    let reach = city.reach.map_or(reach, |city| city.with(&reach));
    let art = own_path("menu");
    let menu = plan.menu.as_ref().map(|menu| looks::menu(&files, menu, folder, &art)).transpose()?;
    let minimap = plan.minimap.as_ref().map(|name| looks::minimap(&files, folder, name, &own_path("minimap"))).transpose()?;
    let tops = objects.iter().flat_map(|(object, places)| places.iter().flat_map(|place| level_face(object.bounds(), place, true)));
    let floors: Vec<Face> = solid.iter().copied().chain(tops).collect();
    let spots = vehicles::spots(&plan.bases, &floors, plan.sea.as_ref())?;
    let front = (!plan.sectors.is_empty()).then(|| {
        front::make(&files, plan, &own_path("limits"), &|flag| stands::around(&floors, flag, SPAWNS_AT_FLAG))
    }).transpose()?;
    let terrain = plan.terrain.then(|| {
        let bottoms = objects.iter().flat_map(|(object, places)| places.iter().flat_map(|place| level_face(object.bounds(), place, false)));
        let faces: Vec<Face> = solid.iter().copied().chain(bottoms).collect();
        terrain::make(&own_path("terrain"), &Depths::under(&faces, plan.sea.as_ref().map(|sea| sea.level)))
    }).transpose()?;
    let push = front.as_ref().and_then(|front| front.push.as_ref());
    let rules = plan.mode.rules();
    let has = crate::common::collect_one(store, LIKE, rules)?.files.into_keys().map(|(_, name)| name).collect();
    let teams = teams::make(&files, plan, folder, &own_path("teams"), &has)?;
    let team_files = || teams.iter().flat_map(|teams| teams.files.iter().chain(&teams.emblems).chain(&teams.level_files).chain(teams.soldiers.iter().flat_map(|soldier| soldier.files())));
    let mut own = level::write(&files, plan, reach, scenery.file(), sky.ids, terrain.as_ref().map(|terrain| &terrain.entity), minimap.as_ref(), front.as_ref(), &spots, teams.as_ref())?;
    if !paths.mesh.is_empty() {
        own.set_paths(paths.ids, &paths.layers)?;
    }
    let engine = plan.scripts.then(|| add_engine(store, plan.mode, &mut own)).transpose()?;
    let new_files = objects.iter().flat_map(|(object, _)| object.data()).chain(sky.files.iter().filter_map(File::data)).chain(city.data()).chain(team_files().filter_map(File::data));
    let new_files = new_files.chain(push.iter().flat_map(|push| &push.files).filter_map(File::data)).chain(engine.iter().flat_map(Engine::data));
    let (mut wanted, left_out) = carry::wanted(&files, plan.mode, own.files().chain(new_files), rules)?;
    if objects.is_empty() {
        wanted.files.retain(|(_, name)| *name != format!("{bundle}{}", carry::COLLISION));
    }
    carry::trim_materials(scenery.materials(), &left_out)?;
    let mut lists = carry::lists(&files, plan.mode, &own, &left_out)?;

    sky.files.iter().try_for_each(|file| file.save(output, &bundle))?;
    let mode = format!("{FOLDER}/{}", plan.mode.file());
    push.iter().flat_map(|push| &push.files).try_for_each(|file| file.save(output, &mode))?;
    if let Some(engine) = &engine {
        share_engine(store, engine, &mode, &mut lists)?;
        engine.save(output, &mode)?;
        for (path, data) in scripting::woken(store)? {
            output.file(path, kinds::EBX, &data)?;
        }
    }
    if let Some(teams) = &teams {
        teams.level_files.iter().try_for_each(|file| file.save(output, &bundle))?;
        teams.soldiers.iter().try_for_each(|soldier| soldier.save(output))?;
        teams.changed.iter().try_for_each(|(path, data)| output.file(path, kinds::EBX, data))?;
        teams.spoken.changed.iter().try_for_each(|(path, kind, data)| output.file(path, kind, data))?;
        teams.spoken.chunks.iter().try_for_each(|(chunk, data)| output.loose_chunk(chunk, data))?;
        teams.files.iter().chain(&teams.emblems).try_for_each(|file| file.save(output, &mode))?;
        teams.emblems.iter().try_for_each(|file| file.save(output, crate::menu::MENU_BUNDLE))?;
    }
    objects.iter().try_for_each(|(object, _)| object.save(output, &bundle))?;
    if objects.is_empty() {
        output.file(&format!("{bundle}/meshvariationdb_win32"), kinds::EBX, &scenery.materials().to_bytes())?;
    } else {
        scenery.save(output)?;
    }
    city.save(output)?;
    if let Some(terrain) = &terrain {
        terrain.save(output, &bundle)?;
    }
    if !paths.mesh.is_empty() {
        output.new_ebx(&bundle, &paths.path, &paths.asset)?;
        // the game streams it, so the level's bundle is without
        output.loose_chunk(&paths.chunk, &paths.mesh)?;
    }
    minimap.iter().flat_map(|minimap| &minimap.files).try_for_each(|file| file.save(output, &bundle))?;
    menu.iter().try_for_each(|menu| menu.save(output))?;
    for world in &own.all {
        output.file(&format!("{FOLDER}/{}", world.name), kinds::EBX, &world.file)?;
    }
    for (path, data) in lists {
        output.file(&path, kinds::EBX, &data)?;
    }
    output.only(&wanted)?;
    if let Some(teams) = teams.as_ref().filter(|teams| !teams.names.is_empty()) {
        output.names(&teams.names)?;
    }
    output.prune()?;
    // each line has its meaning by its place, so they all stay
    let place = plan.menu.as_ref().map_or("\n\n".to_owned(), |menu| format!("{}\n{art}\n", menu.place.trim()));
    let sides = plan.factions.as_ref().map_or(String::new(), |[one, other]| {
        let soldiers = if one.soldier.is_some() { " soldiers" } else { "" };
        // in the order of the teams, of which the first attacks
        let [first, second, swapped] = if plan.mode.is_breakthrough() { [&other.id, &one.id, " swapped"] } else { [&one.id, &other.id, ""] };
        format!("{} {first} {second}{soldiers}{swapped}", own_path("teams"))
    });
    let mut texts: String = teams.iter().flat_map(|teams| &teams.texts).map(|(id, words)| format!("{id} {words}\n")).collect();
    for (name, id) in plan.sectors.iter().filter_map(|sector| sector.name.as_ref()).zip(push.iter().flat_map(|push| push.names.iter().flatten())) {
        texts.push_str(&format!("{id} {}\n", name.trim()));
    }
    output.map(&format!("{LIKE}\n{}\n{}\n{place}{sides}\n{texts}", plan.title.trim(), plan.mode.listed_in()))?;
    Ok(Summary {
        files: wanted.files.len(),
        objects: objects.len() + city.objects,
        copies: objects.iter().map(|(_, places)| places.len()).sum::<usize>() + city.copies,
        spawns: plan.bases.iter().map(|base| base.spawns).sum(),
        ways: paths.ways,
    })
}

/// Put the engine of match scripts in the world with the mode's rules.
fn add_engine(store: &Store, mode: Mode, own: &mut Worlds) -> Result<Engine> {
    let world = own.all.iter_mut().find(|world| world.name == mode.file()).ok_or_else(|| Error::new("the map has no mode"))?;
    let (engine, file) = scripting::for_new_map(store, LIKE, mode.file(), &world.file)?;
    world.file = file;
    Ok(engine)
}

/// Put what the engine shares with players on the mode's list of that.
fn share_engine(store: &Store, engine: &Engine, mode: &str, lists: &mut [(String, Vec<u8>)]) -> Result<()> {
    let path = format!("{mode}{REGISTRY}");
    let (_, list) = lists.iter_mut().find(|(name, _)| *name == path).ok_or_else(|| Error::new("the mode shares nothing"))?;
    let mut file = Draft::parse(list)?;
    engine.register(store, &mut file)?;
    *list = file.to_bytes();
    Ok(())
}

/// The files of the meshes that bots find their way on.
struct Paths {
    path: String,
    /// Of its asset: the file, and the object in it.
    ids: (Guid, Guid),
    asset: Vec<u8>,
    chunk: Guid,
    /// All meshes, one behind the other.
    mesh: Vec<u8>,
    /// The game's numbers for who they are for.
    layers: Vec<u32>,
    ways: Vec<Ways>,
}

impl Paths {
    fn make(plan: &Plan, solid: &[Face], path: &str) -> Result<Paths> {
        let flags = plan.sectors.iter().flat_map(|sector| &sector.flags).map(|flag| flag.at);
        // bots have to get away from where their vehicles are
        let parks = plan.bases.iter().flat_map(|base| base.vehicles.heavy.iter().chain(&base.vehicles.light)).map(|park| park.at);
        let starts: Vec<Vec3> = plan.bases.iter().map(|base| base.at).chain(flags).chain(parks).map(Vec3::from).collect();
        let (mut mesh, mut layers, mut sizes, mut ways) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let all = paths::WALKERS.par_iter().map(|walker| paths::make(walker, solid, plan.sea.as_ref(), &starts)).collect::<Result<Vec<_>>>()?;
        for (walker, found) in paths::WALKERS.iter().zip(all) {
            // none, when no base or flag is near a floor
            let data = if found.areas.is_empty() { Vec::new() } else { navmesh::write(&walker.kind, &found.areas, &found.leaps)? };
            if !data.is_empty() {
                layers.push(walker.kind.layer);
                sizes.push(data.len());
            }
            ways.push(Ways {
                name: walker.name,
                areas: found.areas.len(),
                leaps: found.leaps.len(),
                bytes: data.len(),
                cut_off: found.cut_off.iter().map(|at| at.to_array()).collect(),
            });
            mesh.extend(data);
        }
        let ids = (id_of(path), id_of(&format!("{path}/asset")));
        let chunk = id_of(&format!("{path}/mesh"));
        let asset = navmesh::asset(path, ids.0, ids.1, chunk, &sizes)?;
        Ok(Paths { path: path.to_owned(), ids, asset, chunk, mesh, layers, ways })
    }
}

/// The top of a thing, or the lowest that it reaches, as two faces.
fn level_face(bounds: Bounds, place: &Place, is_top: bool) -> [Face; 2] {
    let Bounds { low, high } = Bounds::around(bounds.corners().map(|corner| place.turn * corner + place.at));
    let height = if is_top { high.y } else { low.y };
    let corner = |x: f32, z: f32| Vec3::new(x, height, z);
    let [across, along] = [corner(high.x, low.z), corner(low.x, high.z)];
    [[corner(low.x, low.z), across, along], [across, along, corner(high.x, high.z)]]
}

/// Where a file is that the plan names.
fn inside(folder: &Path, name: &str) -> Result<PathBuf> {
    let path = Path::new(name);
    let is_plain = path.components().all(|part| matches!(part, std::path::Component::Normal(_)));
    if is_plain { Ok(folder.join(path)) } else { Err(Error::new(format!("{name} has to be beside the plan"))) }
}

fn source(object: &Object, folder: &Path) -> Result<Source> {
    let colour = match &object.picture {
        Some(name) => {
            let mut picture = image::open(inside(folder, name)?).map_err(|e| Error::new(format!("{name}: {e}")))?.into_rgba8();
            // alpha holds how smooth the surface is
            picture.pixels_mut().for_each(|pixel| pixel.0[3] = shapes::SMOOTHNESS);
            picture
        }
        None => shapes::grid(),
    };
    let (seen, solid) = match &object.shape {
        Shape::Box(size) => (shapes::tiled_box(Vec3::from(*size)), shapes::plain_box(Vec3::from(*size))),
        Shape::Model(name) => {
            let model = solid_model(Model::load(&inside(folder, name)?)?, object.height)?;
            (model.clone(), model)
        }
    };
    let looks = vec![Look { name: "Surface".to_owned(), kind: Surface::Solid, colour, normal: None, shine: None, glow: None }];
    Ok(Source { levels: vec![vec![seen]; 2], looks, for_soldiers: solid.clone(), for_bullets: solid })
}

fn solid_model(mut model: Model, height: Option<f32>) -> Result<Model> {
    let faces = model.indices.len() / 3;
    if faces == 0 || faces > FACE_LIMIT {
        return Err(Error::new(format!("the model has {faces} faces; from 1 to {FACE_LIMIT} will do")));
    }
    if !model.positions.iter().all(|point| point.is_finite()) {
        return Err(Error::new("the model has points that are nowhere"));
    }
    let size = Bounds::around(model.positions.iter().copied());
    let scale = height.map_or(1.0, |height| height / (size.high.y - size.low.y).max(f32::EPSILON));
    let feet = Vec3::new((size.low.x + size.high.x) / 2.0, size.low.y, (size.low.z + size.high.z) / 2.0);
    model.positions.iter_mut().for_each(|point| *point = (*point - feet) * scale);
    // scenery does not bend, but every point has to follow something
    model.influences = vec![vec![(0, 1.0)]; model.positions.len()];
    model.tidy();
    Ok(model)
}
