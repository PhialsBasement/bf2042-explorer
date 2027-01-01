//! Make a map of its own from a plan.
//!
//! Its worlds are written from nothing. They have the game's rules, two bases,
//! a sky of its own and the objects of the plan; no ground, and nothing of
//! another map. With them come the files that every map loads for a match, and
//! the tables that the game compiled for them.
mod area;
mod blocks;
mod carry;
mod far;
mod level;
pub mod plan;
pub mod shapes;
mod depths;
mod front;
mod light;
mod looks;
mod sea;
mod sky;
mod stands;
mod terrain;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use glam::{Mat3, Vec3};
use sha1::{Digest, Sha1};

use crate::archive::Guid;
use crate::boxes::Bounds;
use crate::ebx_write::Draft;
use crate::model::Model;
use crate::scenery::{File, Level, Look, NewObject, Place, Source, Surface};
use crate::stack::Writer;
use crate::store::Store;
use crate::{kinds, Error, Result};
use depths::{Depths, Face};
use plan::{Mode, Object, Plan, Shape};

/// The stock map that the compiled tables are read from: the game's shaders,
/// animations and materials, which every map has a copy of. New maps have a
/// name of the same length.
const LIKE: &str = "mp_ridge";
const FOLDER: &str = "season01/game/levels/mp_ridge";
const RULES: &str = "gamemodes/conquest/level/gm_conquest";
/// The playlists that a map is offered in, by their modes. Its rules are in
/// the level itself, so they are the same in all of these.
const LISTED_IN: &str = "ConquestSmall0 Conquest0";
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
        }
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
fn id_of(name: &str) -> Guid {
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
    for object in &plan.objects {
        let made = source(object, folder).and_then(|source| NewObject::new(store, &own_path(&object.name), source));
        let made = made.map_err(|e| Error::new(format!("{}: {e}", object.name)))?;
        let places = object.places.iter().map(|place| Place { turn: Mat3::from_rotation_y(place.turn.to_radians()), at: Vec3::from(place.at) });
        objects.push((made, places.collect::<Vec<_>>()));
    }
    let scan = plan.sky.as_deref().map(|name| inside(folder, name)).transpose()?;
    let sky = sky::make(&files, &own_path("sky"), &plan.sun, scan.as_deref())?;
    let mut scenery = Level::open(store, &bundle)?;
    if !objects.is_empty() {
        scenery.replace_all(&objects)?;
    }
    let city = area::build(store, plan, folder, output)?;
    let corners = objects.iter().flat_map(|(object, places)| {
        let corners = object.bounds().corners();
        places.iter().flat_map(move |place| corners.map(|corner| place.turn * corner + place.at))
    });
    let reach = Bounds::around(corners.chain(plan.bases.iter().map(|base| Vec3::from(base.at))));
    let reach = city.reach.map_or(reach, |city| city.with(&reach));
    let art = own_path("menu");
    let menu = plan.menu.as_ref().map(|menu| looks::menu(&files, menu, folder, &art)).transpose()?;
    let minimap = plan.minimap.as_ref().map(|name| looks::minimap(&files, folder, name, &own_path("minimap"))).transpose()?;
    let solid = if plan.terrain || !plan.sectors.is_empty() { area::solid_faces(plan, folder)? } else { Vec::new() };
    let front = (!plan.sectors.is_empty()).then(|| {
        let tops = objects.iter().flat_map(|(object, places)| places.iter().flat_map(|place| level_face(object.bounds(), place, true)));
        let floors: Vec<Face> = solid.iter().copied().chain(tops).collect();
        front::make(&files, plan, &|flag| stands::around(&floors, flag, SPAWNS_AT_FLAG))
    }).transpose()?;
    let terrain = plan.terrain.then(|| {
        let bottoms = objects.iter().flat_map(|(object, places)| places.iter().flat_map(|place| level_face(object.bounds(), place, false)));
        let faces: Vec<Face> = solid.iter().copied().chain(bottoms).collect();
        terrain::make(&own_path("terrain"), &Depths::under(&faces, plan.sea.as_ref().map(|sea| sea.level)))
    }).transpose()?;
    let own = level::write(&files, plan, reach, scenery.file(), sky.ids, terrain.as_ref().map(|terrain| &terrain.entity), minimap.as_ref(), front.as_ref())?;
    let new_files = objects.iter().flat_map(|(object, _)| object.data()).chain(sky.files.iter().filter_map(File::data)).chain(city.data());
    let (mut wanted, left_out) = carry::wanted(&files, plan.mode, own.files().chain(new_files), RULES)?;
    if objects.is_empty() {
        wanted.files.retain(|(_, name)| *name != format!("{bundle}{}", carry::COLLISION));
    }
    carry::trim_materials(scenery.materials(), &left_out)?;
    let lists = carry::lists(&files, plan.mode, &own, &left_out)?;

    sky.files.iter().try_for_each(|file| file.save(output, &bundle))?;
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
    minimap.iter().flat_map(|minimap| &minimap.files).try_for_each(|file| file.save(output, &bundle))?;
    menu.iter().try_for_each(|menu| menu.save(output))?;
    for world in &own.all {
        output.file(&format!("{FOLDER}/{}", world.name), kinds::EBX, &world.file)?;
    }
    for (path, data) in lists {
        output.file(&path, kinds::EBX, &data)?;
    }
    output.only(&wanted)?;
    output.prune()?;
    let place = plan.menu.as_ref().map_or(String::new(), |menu| format!("{}\n{art}\n", menu.place.trim()));
    output.map(&format!("{LIKE}\n{}\n{LISTED_IN}\n{place}", plan.title.trim()))?;
    Ok(Summary {
        files: wanted.files.len(),
        objects: objects.len() + city.objects,
        copies: objects.iter().map(|(_, places)| places.len()).sum::<usize>() + city.copies,
        spawns: plan.bases.iter().map(|base| base.spawns).sum(),
    })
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
