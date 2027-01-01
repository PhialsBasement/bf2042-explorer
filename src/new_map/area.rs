//! The parts of a large map: each is a world of its own with only scenery,
//! which the game loads from a bundle of its own.
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use glam::{Mat3, Vec3};
use rayon::prelude::*;

use super::blocks::{self, Block};
use super::depths::Face;
use super::far::{self, Cost, Mean};
use super::plan::{Area, Plan, Shape, Stand, Thing};
use super::{id_of, inside, FOLDER, LIKE, POINTER_SIZE};
use crate::archive::Guid;
use crate::boxes::Bounds;
use crate::bundle_list::Resource;
use crate::city_model::{Detailed, Paint, Shell};
use crate::ebx_new::{Link, Row};
use crate::ebx_write::Draft;
use crate::material::{Look, Surface};
use crate::names::Names;
use crate::physics::{Solid, STOPS_ALL};
use crate::pictures::{Pictures, Use};
use crate::scenery::{resource_id, shading_of, Dressed, Level, NewObject, Parts, Place};
use crate::stack::Writer;
use crate::store::Store;
use crate::{bytes, kinds, material, Error, Result};

/// A world of the game that only has scenery, which the new ones are like.
const WORLD_LIKE: &str = "mica/game/levels/mp/mp_port/drydock_open";
const COLLISION: &str = "/staticmodelgroup.physics";
const ENDS: [&str; 3] = ["", "/meshvariationdb_win32", COLLISION];
const NAME_AT: usize = 24;
const SHORT_NAME_AT: usize = 32;
const DISTANCES_LIKE: &str = "common/lodgroups/architecture_large";
/// From a block's edge, in metres: where each further level of detail begins.
const EDGE_DISTANCES: [f32; 6] = [80.0, 160.0, 320.0, 600.0, 800.0, 1000.0];
/// Where the levels of small things begin, as in the game's setting for them.
const SMALL_DISTANCES: [f32; 5] = [8.0, 16.0, 30.0, 50.0, 75.0];
/// Entries of the table that the game fills for each frame and does not check.
/// A city that took 292,000 ran, and the client crashed on one with 327,000.
const DRAW_LIMIT: u32 = 200_000;
/// Blocks reach up to 128 m from their middle, in steps of this.
const REACH_STEP: f32 = 32.0;
const REACH_STEPS: usize = 4;
/// Things that reach no further than this from their middle are small.
const SMALL_REACH: f32 = 5.0;
/// The part of the screen that a block is still drawn at. The game's own houses
/// have 0.015, which would take blocks away that are 800 m off.
const SMALLEST_BLOCK: f32 = 0.0005;
const OBJECTS_AT: usize = 72;
const RESOURCE_AT: usize = 56;
const PICTURES: &str = "pictures";
/// The game makes room for 300,000 shapes of all parts of a map together, and
/// does not check.
const SHAPE_LIMIT: usize = 150_000;
/// The game has room for 4,096 meshes, and crashes on the next. A match has 363
/// of them, and all characters of the game together 1,299.
const MESH_LIMIT: usize = 2_400;
/// Pictures that are read at once.
const PICTURES_AT_ONCE: usize = 64;
/// More than this many names that clash is no chance any more.
const NAME_TRIES: usize = 16;
/// Half of what can be seen through.
const HALF: u8 = 128;

/// What drawing a mesh takes, and where it stands.
type Drawn = (Cost, Vec<Vec3>);

/// The game measures to the middle of a mesh, and this from its edge.
fn from_middle(distance: f32, step: usize) -> f32 {
    distance + step as f32 * REACH_STEP
}

/// Something that gets a mesh of its own.
struct Piece {
    /// What tells it from all others. The same thing in two areas has the same.
    key: String,
    name: String,
    what: What,
    places: Vec<Place>,
}

enum What {
    /// An object that stands in several places, by its number in the area.
    Thing(usize),
    /// What stands once, with the ground around it by number.
    Block(Block, Vec<usize>),
}

pub struct Built {
    pub name: String,
    world: [Vec<u8>; 3],
    physics: Vec<u8>,
    objects: Vec<(String, Arc<NewObject>)>,
}

pub struct City {
    pub areas: Vec<Built>,
    /// What all of it takes up.
    pub reach: Option<Bounds>,
    pub objects: usize,
    pub copies: usize,
}

impl City {
    /// The data files that are made for it, which name others.
    pub fn data(&self) -> impl Iterator<Item = &[u8]> {
        self.areas.iter().flat_map(|area| area.world.iter().map(Vec::as_slice).chain(area.objects.iter().flat_map(|(_, object)| object.data())))
    }

    /// What several areas use is in the level's bundle, which is there first.
    pub fn save(&self, output: &Writer) -> Result<()> {
        let mut uses: HashMap<&String, usize> = HashMap::new();
        self.areas.iter().flat_map(|area| &area.objects).for_each(|(key, _)| *uses.entry(key).or_default() += 1);
        let mut shared = HashSet::new();
        for area in &self.areas {
            let bundle = format!("{FOLDER}/{}", area.name);
            output.new_bundle(&bundle)?;
            for (key, object) in &area.objects {
                if uses[key] == 1 {
                    object.save(output, &bundle)?;
                } else if shared.insert(key) {
                    object.save(output, &format!("{FOLDER}/{LIKE}"))?;
                }
            }
            for (end, data) in ENDS.iter().zip(&area.world) {
                output.new_ebx(&bundle, &format!("{bundle}{end}"), data)?;
            }
            let id = resource_id(&format!("{bundle}{COLLISION}"));
            let kind = kinds::resource("physics").flatten().ok_or_else(|| Error::new("collision has no type"))?;
            output.new_resource(&bundle, &format!("{bundle}{COLLISION}"), Resource { kind, id, meta: [0; 16] }, &area.physics)?;
        }
        Ok(())
    }
}

/// Make all areas of a plan. Their pictures are saved at once, as there are too
/// many to hold.
pub fn build(store: &Store, plan: &Plan, folder: &Path, output: &Writer) -> Result<City> {
    if plan.areas.is_empty() {
        return Ok(City { areas: Vec::new(), reach: None, objects: 0, copies: 0 });
    }
    let models = models(plan, folder)?;
    let (dressed, means, names) = dress(store, plan, folder, output, &models)?;
    let pieces = pieces(plan, &models)?;
    let paths = paths(names, &plan.mod_name, &pieces)?;
    if paths.len() > MESH_LIMIT {
        return Err(Error::new(format!("the map has {} meshes of its own, and {MESH_LIMIT} are safe", paths.len())));
    }
    let distances = distances(store, plan, output)?;
    let maker = Maker { store, folder, models: &models, dressed: &dressed, means: &means, paths: &paths, distances };
    let made = plan.areas.par_iter().zip(pieces).map(|(area, pieces)| maker.area(area, pieces).map_err(|e| Error::new(format!("{}: {e}", area.name)))).collect::<Result<Vec<_>>>()?;
    let shapes: usize = made.iter().map(|area| area.2).sum();
    if shapes > SHAPE_LIMIT {
        return Err(Error::new(format!("the map's collision has {shapes} shapes, and {SHAPE_LIMIT} are safe")));
    }
    let reach = made.iter().map(|area| area.1).reduce(|all, one| all.with(&one));
    let (areas, drawn): (Vec<Built>, Vec<Vec<Drawn>>) = made.into_iter().map(|(area, _, _, drawn)| (area, drawn)).unzip();
    let heaviest = far::heaviest(&drawn.into_iter().flatten().collect::<Vec<_>>());
    println!("the heaviest place takes {heaviest} of the game's table of textures for a frame");
    if heaviest > DRAW_LIMIT {
        return Err(Error::new(format!("one place in the map takes {heaviest} of the game's table of textures, and {DRAW_LIMIT} are safe")));
    }
    let things = || plan.areas.iter().flat_map(|area| &area.objects);
    Ok(City { areas, reach, objects: paths.len(), copies: things().map(|thing| thing.places.len()).sum() })
}

fn model_of(thing: &Thing) -> Result<&str> {
    match &thing.shape {
        Shape::Model(name) => Ok(name),
        Shape::Box(_) => Err(Error::new(format!("{}: an area only has models", thing.name))),
    }
}

fn models(plan: &Plan, folder: &Path) -> Result<HashMap<String, Detailed>> {
    let names = plan.areas.iter().flat_map(|area| &area.objects).map(model_of).collect::<Result<HashSet<_>>>()?;
    names.into_par_iter().map(|name| Ok((name.to_owned(), Detailed::load(&inside(folder, name)?)?))).collect()
}

/// Save the pictures of all surfaces, each once. Returns the names that are
/// taken then too.
fn dress(store: &Store, plan: &Plan, folder: &Path, output: &Writer, models: &HashMap<String, Detailed>) -> Result<(HashMap<Paint, Dressed>, HashMap<Paint, Mean>, Names)> {
    let plain = far::plain();
    let mut paints: Vec<&Paint> = models.values().flat_map(|model| &model.paints).chain([&plain]).collect::<HashSet<_>>().into_iter().collect();
    paints.sort_by_key(|paint| (&paint.colour, &paint.kind, &paint.normal, &paint.shine, &paint.glow));
    let mut pictures = Pictures::new(store, output, &format!("{FOLDER}/{LIKE}"), &format!("mods/{}/{PICTURES}", plan.mod_name));
    let mut out = HashMap::new();
    let mut means = HashMap::new();
    for some in paints.chunks(PICTURES_AT_ONCE) {
        let looks = some.par_iter().map(|paint| look(folder, paint).map(|look| (mean(&look), look.surface(), look.values(), look.paint()))).collect::<Result<Vec<_>>>()?;
        for (paint, (mean, surface, values, painted)) in some.iter().zip(looks) {
            let mut save = |painted: &material::Painted| {
                let used = if painted.is_colour { Use::Colour } else { Use::Normal };
                Ok((painted.parameter.to_owned(), pictures.add(&painted.image, used)?))
            };
            let textures = painted.iter().map(&mut save).collect::<Result<Vec<_>>>()?;
            let shading = shading_of(store, surface, textures, values)?;
            means.insert((*paint).clone(), mean);
            out.insert((*paint).clone(), Dressed { name: String::new(), surface, shading });
        }
    }
    Ok((out, means, pictures.into_names()))
}

fn mean(look: &Look) -> Mean {
    let count = look.colour.pixels().len().max(1) as f32;
    let there = look.colour.pixels().filter(|pixel| pixel.0[3] >= HALF).count() as f32;
    let can_see_through = look.kind.has_holes() || matches!(look.kind, Surface::Glass | Surface::Decal);
    Mean { colour: material::mean_colour(&look.colour), cover: if can_see_through { there / count } else { 1.0 } }
}

fn look(folder: &Path, paint: &Paint) -> Result<Look> {
    if paint.colour == far::PLAIN {
        return Ok(Look { name: String::new(), kind: Surface::Solid, colour: far::picture(), normal: None, shine: None, glow: None });
    }
    let open = |name: &String| -> Result<image::RgbaImage> {
        let picture = image::open(inside(&folder.join(PICTURES), name)?).map_err(|e| Error::new(format!("{name}: {e}")))?;
        Ok(picture.into_rgba8())
    };
    let other = |name: &Option<String>| name.as_ref().map(open).transpose();
    Ok(Look { name: String::new(), kind: Surface::named(&paint.kind)?, colour: open(&paint.colour)?, normal: other(&paint.normal)?, shine: other(&paint.shine)?, glow: other(&paint.glow)? })
}

struct Maker<'a> {
    store: &'a Store,
    folder: &'a Path,
    models: &'a HashMap<String, Detailed>,
    dressed: &'a HashMap<Paint, Dressed>,
    means: &'a HashMap<Paint, Mean>,
    paths: &'a HashMap<String, String>,
    /// For blocks, by how far they reach in steps.
    distances: Vec<(Guid, Guid)>,
}

impl Maker<'_> {
    /// One area, what it takes up, and how many shapes its collision has.
    fn area(&self, area: &Area, pieces: Vec<Piece>) -> Result<(Built, Bounds, usize, Vec<Drawn>)> {
        let made = pieces.par_iter().map(|piece| {
            let made = self.object(area, piece).map_err(|e| Error::new(format!("{}: {e}", piece.name)))?;
            Ok((made, piece.places.clone()))
        }).collect::<Result<Vec<((NewObject, Cost), Vec<Place>)>>>()?;
        let (objects, drawn): (Vec<_>, Vec<_>) = made.into_iter().map(|((object, cost), places)| {
            let at = places.iter().map(|place| place.at).collect();
            ((object, places), (cost, at))
        }).unzip();

        let corners = objects.iter().flat_map(|(object, places)| {
            let corners = object.bounds().corners();
            places.iter().flat_map(move |place| corners.map(|corner| place.turn * corner + place.at))
        });
        let reach = Bounds::around(corners);
        let mut level = Level::open(self.store, WORLD_LIKE)?;
        level.replace_all(&objects)?;
        level.forget_others(&objects)?;
        let shapes = level.physics().shape_count();
        let (world, physics) = world_files(&level, &format!("{FOLDER}/{}", area.name))?;
        let objects = pieces.into_iter().zip(objects).map(|(piece, (object, _))| (piece.key, Arc::new(object))).collect();
        Ok((Built { name: area.name.clone(), world, physics, objects }, reach, shapes, drawn))
    }

    /// An object, and what drawing it takes.
    fn object(&self, area: &Area, piece: &Piece) -> Result<(NewObject, Cost)> {
        let (mut model, shell) = match &piece.what {
            What::Thing(number) => (self.models[model_of(&area.objects[*number])?].clone(), self.shell(&area.objects[*number])?),
            What::Block(block, ground) => (blocks::join(block, area, self.models), self.block_shell(area, block, ground)?),
        };
        let around = Bounds::around(model.levels.iter().flatten().flat_map(|model| model.positions.iter().copied()));
        let reach = (around.high - around.low).length() / 2.0;
        // benches and the like keep the game's own distances, which suit their size
        let step = (reach > SMALL_REACH || matches!(piece.what, What::Block(..))).then(|| ((reach / REACH_STEP) as usize).min(self.distances.len() - 1));
        let begins = match step {
            Some(step) => {
                far::simplify(&mut model, self.means)?;
                EDGE_DISTANCES.iter().map(|distance| from_middle(*distance, step + 1)).collect()
            }
            None => SMALL_DISTANCES.to_vec(),
        };
        let looks = model.paints.iter().enumerate().map(|(i, paint)| Dressed { name: format!("s{i}"), ..self.dressed[paint].clone() }).collect();
        let solids = if shell.triangles.is_empty() { Vec::new() } else { Solid::divide(&shell.points, &shell.triangles, &shell.kinds, STOPS_ALL)? };
        let solid_bounds = (!solids.is_empty()).then(|| Bounds::around(shell.points.iter().copied()));
        let surfaces: Vec<Surface> = model.paints.iter().map(|paint| self.dressed[paint].surface).collect();
        let cost = Cost::of(&model.levels, &surfaces, begins);
        let distances = step.map(|step| self.distances[step]);
        let object = NewObject::assemble(self.store, &self.paths[&piece.key], Parts { levels: model.levels, looks, solids, distances, solid_bounds })?;
        Ok((object, cost))
    }

    fn shell(&self, thing: &Thing) -> Result<Shell> {
        thing.solid.as_ref().map_or(Ok(Shell::default()), |name| Shell::load(&inside(self.folder, name)?))
    }

    /// The collision of all in a block, and of the ground that it holds.
    fn block_shell(&self, area: &Area, block: &Block, ground: &[usize]) -> Result<Shell> {
        let mut out = Shell::default();
        for thing in block.members.iter().filter(|_| block.is_solid).map(|&number| &area.objects[number]) {
            let Place { turn, at } = place(&thing.places[0]);
            out.join(&self.shell(thing)?, |point| turn * point + at - block.middle);
        }
        for ground in ground.iter().map(|&number| &area.ground[number]) {
            let at = Vec3::from(ground.at) - block.middle;
            out.join(&Shell::load(&inside(self.folder, &ground.solid)?)?, |point| point + at);
        }
        Ok(out)
    }
}

/// All that stops somebody in the areas of a plan.
pub fn solid_faces(plan: &Plan, folder: &Path) -> Result<Vec<Face>> {
    let of_things = plan.areas.iter().flat_map(|area| &area.objects).filter_map(|thing| {
        Some((thing.solid.as_ref()?, thing.places.iter().map(place).collect::<Vec<_>>()))
    });
    let of_ground = plan.areas.iter().flat_map(|area| &area.ground).map(|ground| {
        (&ground.solid, vec![Place { turn: Mat3::IDENTITY, at: Vec3::from(ground.at) }])
    });
    let all: Vec<_> = of_things.chain(of_ground).collect();
    let faces = all.par_iter().map(|(name, places)| {
        let shell = Shell::load(&inside(folder, name)?)?;
        let faces = shell.triangles.iter().map(|corners| corners.map(|corner| shell.points[corner as usize]));
        Ok(places.iter().flat_map(|place| faces.clone().map(|face| face.map(|point| place.turn * point + place.at))).collect::<Vec<_>>())
    }).collect::<Result<Vec<_>>>()?;
    Ok(faces.concat())
}

/// Save how far away blocks are drawn in which detail. The game measures to the
/// middle of a mesh, and its own settings are for single houses: beside a block
/// one saw what is meant for the other end of the city.
fn distances(store: &Store, plan: &Plan, output: &Writer) -> Result<Vec<(Guid, Guid)>> {
    let like = store.find(DISTANCES_LIKE, kinds::EBX).ok_or_else(|| Error::new(format!("the game has no {DISTANCES_LIKE}")))?;
    let like = Draft::parse(&store.read(&store.index.entries[like])?)?;
    let old = (like.guid(), like.object_guid(0).ok_or_else(|| Error::new("a setting has no id"))?);
    (1..=REACH_STEPS).map(|step| {
        let path = format!("mods/{}/block_distances_{step}", plan.mod_name).to_lowercase();
        let new = (id_of(&path), id_of(&format!("{path}/asset")));
        let mut file = like.clone();
        for (number, distance) in EDGE_DISTANCES.iter().enumerate() {
            let at = file.field(0, &format!("Lod{}Distance", number + 1))?;
            file.put(at, &from_middle(*distance, step).to_le_bytes())?;
        }
        let smallest = file.field(0, "CullScreenArea")?;
        file.put(smallest, &SMALLEST_BLOCK.to_le_bytes())?;
        for at in [NAME_AT, SHORT_NAME_AT] {
            let name = file.at(0)? + at;
            file.put_row(name, &Row { data: vec![0; POINTER_SIZE], links: vec![(0, Link::Text(path.clone()))] })?;
        }
        let mut data = file.to_bytes();
        bytes::replace(&mut data, &old.0, &new.0);
        bytes::replace(&mut data, &old.1, &new.1);
        output.new_ebx(&format!("{FOLDER}/{LIKE}"), &path, &data)?;
        Ok(new)
    }).collect()
}

/// What gets a mesh in each area. What stands once in the whole map is joined
/// with what is around it.
fn pieces(plan: &Plan, models: &HashMap<String, Detailed>) -> Result<Vec<Vec<Piece>>> {
    let mut places: HashMap<&str, usize> = HashMap::new();
    for thing in plan.areas.iter().flat_map(|area| &area.objects) {
        *places.entry(model_of(thing)?).or_default() += thing.places.len();
    }
    let is_single = |thing: &Thing| model_of(thing).is_ok_and(|model| places[model] == 1);
    plan.areas.iter().map(|area| {
        let mut out = Vec::new();
        for (number, thing) in area.objects.iter().enumerate().filter(|(_, thing)| !is_single(thing)) {
            out.push(Piece { key: format!("{} {:?}", model_of(thing)?, thing.solid), name: thing.name.clone(), what: What::Thing(number), places: thing.places.iter().map(place).collect() });
        }
        let blocks = blocks::divide(area, models, &is_single);
        let ground = fix_ground(area, &blocks)?;
        for (number, (block, ground)) in blocks.into_iter().zip(ground).enumerate() {
            let name = format!("{}_block_{number}", area.name);
            let places = vec![Place { turn: Mat3::IDENTITY, at: block.middle }];
            out.push(Piece { key: name.clone(), name, what: What::Block(block, ground), places });
        }
        Ok(joined_places(out))
    }).collect()
}

/// One piece for what an area lists more than once.
fn joined_places(pieces: Vec<Piece>) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::new();
    for piece in pieces {
        match out.iter_mut().find(|known| known.key == piece.key) {
            Some(known) => known.places.extend(piece.places),
            None => out.push(piece),
        }
    }
    out
}

/// One path for each different piece. The game must be able to tell their
/// meshes from all others.
fn paths(mut names: Names, mod_name: &str, pieces: &[Vec<Piece>]) -> Result<HashMap<String, String>> {
    let mesh = kinds::resource(kinds::MESH).flatten().ok_or_else(|| Error::new("meshes have no type"))?;
    let mut out: HashMap<String, String> = HashMap::new();
    for piece in pieces.iter().flatten() {
        if out.contains_key(&piece.key) {
            continue;
        }
        let sum = bytes::hex(&id_of(&piece.key)[..6]);
        let path = |number: usize| format!("mods/{mod_name}/{}_{sum}{}", piece.name, "x".repeat(number)).to_lowercase();
        let free = (0..NAME_TRIES).map(path).find(|path| names.is_free(&format!("{path}_mesh")));
        let free = free.ok_or_else(|| Error::new(format!("no name for {} is free", piece.name)))?;
        names.claim(mesh, &format!("{free}_mesh"))?;
        out.insert(piece.key.clone(), free);
    }
    Ok(out)
}

fn place(stand: &Stand) -> Place {
    let (turn, at) = blocks::place(stand);
    Place { turn, at }
}

/// The ground has no object of its own, and the game's collision belongs to
/// objects. So each piece is fixed to the nearest block. Returns the pieces of
/// each.
fn fix_ground(area: &Area, blocks: &[Block]) -> Result<Vec<Vec<usize>>> {
    let mut out = vec![Vec::new(); blocks.len()];
    for (number, ground) in area.ground.iter().enumerate() {
        let far = |block: &Block| block.middle.distance_squared(Vec3::from(ground.at));
        let nearest = (0..blocks.len()).min_by(|&a, &b| far(&blocks[a]).total_cmp(&far(&blocks[b])));
        out[nearest.ok_or_else(|| Error::new("no object can hold the ground"))?].push(number);
    }
    Ok(out)
}

/// The files of a world under its own name and with ids of its own.
fn world_files(level: &Level, path: &str) -> Result<([Vec<u8>; 3], Vec<u8>)> {
    let (files, physics) = level.files()?;
    let mut files = files.map(Draft::clone);
    let world = &mut files[0];
    // the game's world has more scenery in files of another map
    let objects = world.at(0)? + OBJECTS_AT;
    let is_own = |file: &Draft, row: usize| {
        let object = (0..file.len()).find(|&object| file.at(object).ok() == file.target(row));
        object.is_some_and(|object| file.kind(object).is_some_and(|kind| !kind.name.contains("Layer")))
    };
    world.keep_rows(objects, POINTER_SIZE, &is_own)?;
    let name = world.at(0)? + NAME_AT;
    world.put_row(name, &Row { data: vec![0; POINTER_SIZE], links: vec![(0, Link::Text(path.to_owned()))] })?;
    // what names the collision does so by its number
    let collision = &mut files[2];
    let number = collision.at(0)? + RESOURCE_AT;
    if !collision.resource_at(number) {
        return Err(Error::new("a world's collision is not named where it should be"));
    }
    collision.put(number, &resource_id(&format!("{path}{COLLISION}")).to_le_bytes())?;

    let old: Vec<Guid> = files.iter().flat_map(|file| [Some(file.guid()), file.object_guid(0)]).flatten().collect();
    let renamed = files.map(|file| {
        let mut data = file.to_bytes();
        for id in &old {
            bytes::replace(&mut data, id, &id_of(&format!("{path} {}", bytes::hex(id))));
        }
        data
    });
    Ok((renamed, physics))
}
