//! The whole conversion, part by part.
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use glam::{Quat, Vec3};
use rayon::prelude::*;
use serde_json::{json, Value};

use crate::archive::{files_below, Archives};
use crate::areas::{self, Item};
use crate::error::{fail, Error, Result};
use crate::grid::{self, Cell, REACH, WORLD_LIMIT};
use crate::look::{self, Look};
use crate::pictures::Pictures;
use crate::places::{hash, City, Kind, Place, Stand};
use crate::shape::Shape;
use crate::solid::{self, Faces, FACE_BYTES};
use crate::source::{read_model, read_solids, Model, Solid};
use crate::{data, glb};

/// The hour that the city is converted at, as a bit of a thing's hours.
const NOON: u32 = 1 << 12;
/// Birds that hang in the air without moving.
const STIFF_BIRDS: &str = "vc_pticy";
/// The building site and the factory after the story has ruined them; the whole ones stand in the same places.
const RUINED: [&str; 2] = ["buildingsite2_dam", "buildblown"];
/// Water of pools and fountains, its glints and its shadows, which nobody keeps running in a war.
const POOL_WATER: [&str; 8] = ["bassein_bliki_1", "bassein_bliki_2", "man_pool_water", "man_pool_shado1", "ml_water", "ml_water2", "cop_waterref", "spad_water"];
/// What the names of far models start with.
const FAR_PREFIX: &str = "lod_";
/// The floor of the sea, which mostly has no collision in the source.
const SEA_FLOOR: &str = "cdsea";
const SEA_FLOOR_KIND: &str = "SAND";
/// Things that show at night only are sheets of light on walls, but for those with only these pictures: letters and the tubes of signs.
const SIGN_PICTURES: [&str; 4] = ["neon", "neonwhite128", "neonhot", "fpbarnight"];
/// A model's collision has the model's name with one of these endings.
const SOLID_ENDINGS: [&str; 3] = ["", "col", "_col"];
/// Players that can spawn at a base at once.
const SPAWNS: usize = 16;
const PARTS: [&str; 5] = ["pictures", "models", "solids", "plan", "data"];

/// What is to be written.
pub struct Wanted {
    parts: HashSet<String>,
    like: Option<String>,
}

impl Wanted {
    pub fn read(arguments: &[String]) -> Option<Wanted> {
        let mut wanted = Wanted { parts: HashSet::new(), like: None };
        for argument in arguments {
            if let Some(text) = argument.strip_prefix("like=") {
                wanted.like = Some(text.to_lowercase());
                continue;
            }
            if !PARTS.contains(&argument.as_str()) {
                return None;
            }
            wanted.parts.insert(argument.clone());
        }
        if wanted.parts.is_empty() {
            let all: &[&str] = if wanted.like.is_some() { &["models", "solids"] } else { &PARTS };
            wanted.parts.extend(all.iter().map(|part| part.to_string()));
        }
        Some(wanted)
    }

    fn has(&self, part: &str) -> bool {
        self.parts.contains(part)
    }

    fn is_all(&self) -> bool {
        self.like.is_none() && self.parts.len() == PARTS.len()
    }

    fn is_named(&self, name: &str) -> bool {
        self.like.as_ref().is_none_or(|text| name.contains(text))
    }
}

/// A model of the new map, with everywhere it stands.
struct Object {
    name: String,
    solid: Option<String>,
    solid_faces: usize,
    places: Vec<(Vec3, Quat)>,
    /// Faces of each level.
    faces: Vec<usize>,
    pictures: HashSet<String>,
}

struct Ground {
    name: String,
    at: Vec3,
    faces: usize,
}

/// What was done, for `report.json`.
#[derive(Default)]
struct Report {
    counts: BTreeMap<&'static str, usize>,
    left_out: BTreeMap<&'static str, BTreeMap<String, usize>>,
    problems: Vec<String>,
}

impl Report {
    fn leave_out(&mut self, why: &'static str, what: &str) {
        *self.left_out.entry(why).or_default().entry(what.to_string()).or_default() += 1;
    }
}

struct Source {
    archives: Archives,
    city: City,
    /// Models by name, for those of the map and their forms for afar.
    models: HashMap<String, Model>,
    /// Collision by model, and that of the map itself in world coordinates.
    solids: HashMap<u32, Vec<Solid>>,
    map: Vec<Solid>,
}

fn model_file(archives: &Archives, name: &str) -> Result<Option<(Vec<u8>, bool)>> {
    if let Some(file) = archives.read(&format!("{name}.wdr"))? {
        return Ok(Some((file, false)));
    }
    Ok(archives.read(&format!("{name}.wft"))?.map(|file| (file, true)))
}

fn open(game: &Path, report: &mut Report) -> Result<Source> {
    let maps = game.join("pc/data/maps");
    let mut folders: Vec<_> = std::fs::read_dir(&maps).map_err(|e| Error(format!("{}: {e}", maps.display())))?.flatten().map(|e| e.path()).collect();
    folders.retain(|path| path.file_name().is_some_and(|name| name.to_string_lossy().starts_with("vc_")));
    folders.sort();
    let mut images = Vec::new();
    for folder in &folders {
        images.extend(files_below(folder, "img")?);
    }
    let archives = Archives::open(&game.join("GTAIV.exe"), &images)?;
    let city = City::read(&folders, &archives)?;
    report.problems.extend(city.problems.iter().cloned());

    let stands = city.places.iter().flat_map(|place| [Some(&place.stand), place.far.as_ref()]).flatten();
    let names: BTreeSet<&str> = stands.map(|stand| stand.model.as_str()).collect();
    let read = |name: &&str| -> Result<Option<(String, Model)>> {
        let Some((file, _)) = model_file(&archives, name)? else { return Ok(None) };
        let model = read_model(&file).map_err(|e| Error(format!("{name}: {e}")))?;
        Ok(Some((name.to_string(), model)))
    };
    let found: Vec<Result<Option<(String, Model)>>> = names.into_par_iter().map(|name| read(&name)).collect();
    let mut models = HashMap::new();
    for result in found {
        match result {
            Ok(model) => models.extend(model),
            Err(error) => report.problems.push(error.to_string()),
        }
    }
    let (solids, map) = read_collision(&archives, report)?;
    Ok(Source { archives, city, models, solids, map })
}

/// Collision by model, and the map's own.
type Collision = (HashMap<u32, Vec<Solid>>, Vec<Solid>);

fn read_collision(archives: &Archives, report: &mut Report) -> Result<Collision> {
    let (mut by_model, mut map) = (HashMap::new(), Vec::new());
    let files: Vec<&str> = [".wbn", ".wbd"].iter().flat_map(|ending| archives.names(ending)).collect();
    let read: Vec<(&str, Result<(Vec<Solid>, u32)>)> =
        files.into_par_iter().map(|name| (name, archives.read(name).and_then(|file| read_solids(&file.unwrap_or_default())))).collect();
    for (name, result) in read {
        let (solids, skipped) = match result {
            Ok(read) => read,
            Err(error) => {
                report.problems.push(format!("{name}: {error}"));
                continue;
            }
        };
        if skipped > 0 {
            report.problems.push(format!("{name}: {skipped} part of its collision is no mesh and is left out"));
        }
        let mut of_file: HashMap<u32, Vec<Solid>> = HashMap::new();
        for solid in solids {
            of_file.entry(solid.model).or_default().push(solid);
        }
        map.extend(of_file.remove(&0).into_iter().flatten());
        // A model that two files have keeps the first.
        for (model, solids) in of_file {
            by_model.entry(model).or_insert(solids);
        }
    }
    Ok((by_model, map))
}

fn is_sign(model: &Model) -> bool {
    model.used_shaders().all(|shader| SIGN_PICTURES.contains(&shader.colour.as_str()))
}

/// Why a thing is not in the new map.
fn reason_to_leave_out(place: &Place, source: &Source) -> Option<&'static str> {
    let name = place.stand.model.as_str();
    let Some(model) = source.models.get(name) else { return Some("has no model that can be read") };
    if name == STIFF_BIRDS {
        return Some("stiff bird");
    }
    if POOL_WATER.contains(&name.trim_start_matches(FAR_PREFIX)) {
        return Some("water of a pool");
    }
    if RUINED.contains(&name) {
        return Some("ruined state");
    }
    if place.kind == Kind::Door {
        return Some("swinging door");
    }
    if place.hours & NOON == 0 && !is_sign(model) {
        return Some("light that shows at night only");
    }
    None
}

fn plain(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }).collect()
}

/// A thing's model as it is seen in the new map, before it is placed.
struct Seen {
    near: Shape,
    far: Option<Shape>,
    solid: Faces,
}

struct Maker<'a> {
    source: &'a Source,
    pictures: &'a Pictures,
    kinds: &'a [String],
    out: &'a Path,
    wanted: &'a Wanted,
    /// Faces of far forms in squares where nothing near stands.
    lonely_far: AtomicUsize,
}

/// What a model becomes: objects, and the collision of large ones, which goes with the map's.
type Made = (Vec<Object>, Vec<Faces>);

impl Maker<'_> {
    fn shape(&self, stand: &Stand) -> Option<Shape> {
        let model = self.source.models.get(&stand.model)?;
        let looks: Vec<Look> = model.shaders.iter().map(|shader| Look::of(&stand.textures, shader, self.pictures)).collect();
        Some(Shape::of(model, &looks))
    }

    fn solid(&self, name: &str) -> Result<Faces> {
        let mut faces = Faces::default();
        let solids = SOLID_ENDINGS.iter().find_map(|ending| self.source.solids.get(&hash(&format!("{name}{ending}"))));
        solids.into_iter().flatten().for_each(|solid| faces.add_solid(solid));
        if !faces.0.is_empty() {
            return Ok(faces);
        }
        match model_file(&self.source.archives, name)? {
            Some((file, true)) => solid::read_jointed(&file).map_err(|e| Error(format!("{name}: {e}"))),
            _ => Ok(faces),
        }
    }

    fn see(&self, place: &Place) -> Result<Seen> {
        let near = self.shape(&place.stand).unwrap_or_default();
        // The far form stands by itself in the source; here it is measured from the thing.
        let far = place.far.as_ref().and_then(|far| {
            let back = place.stand.turn.conjugate();
            let (turn, by) = ((back * far.turn).normalize(), back * (far.at - place.stand.at));
            Some(self.shape(far)?.moved(grid::turn(turn), grid::axes(by)))
        });
        let mut solid = self.solid(&place.stand.model)?;
        if solid.0.is_empty() && place.stand.model.starts_with(SEA_FLOOR) {
            let kind = self.kinds.iter().position(|name| name == SEA_FLOOR_KIND).ok_or_else(|| Error("the source has no sand".into()))?;
            near.all_faces().for_each(|face| solid.add(face, kind as u8));
        }
        Ok(Seen { near, far, solid })
    }

    fn make(&self, name: &str, places: &[&Place]) -> Result<Made> {
        let seen = self.see(places[0])?;
        let stands: Vec<(Vec3, Quat)> = places.iter().map(|place| (grid::place(place.stand.at), grid::turn(place.stand.turn))).collect();
        if !is_large(&seen, &stands) {
            let solid = seen.solid;
            let levels = seen.near.levels(seen.far, false);
            self.write(name, &levels)?;
            let solid_name = (!solid.0.is_empty()).then(|| name.to_string());
            self.write_solid(name, &solid)?;
            return Ok((vec![Object { name: name.into(), solid: solid_name, solid_faces: solid.0.len(), places: stands, faces: count(&levels), pictures: pictures(&levels) }], Vec::new()));
        }
        let (mut objects, mut ground) = (Vec::new(), Vec::new());
        for (number, (at, turn)) in stands.into_iter().enumerate() {
            let name = if number == 0 { name.to_string() } else { format!("{name}_copy{number}") };
            objects.extend(self.make_squares(&name, &seen, at, turn)?);
            ground.push(seen.solid.moved(turn, at));
        }
        Ok((objects, ground))
    }

    fn make_squares(&self, name: &str, seen: &Seen, at: Vec3, turn: Quat) -> Result<Vec<Object>> {
        let mut far = seen.far.as_ref().map(|far| far.moved(turn, at).split()).unwrap_or_default();
        let mut objects = Vec::new();
        for (cell, near) in seen.near.moved(turn, at).split() {
            let far = far.remove(&cell);
            if !cell.is_in_world() {
                continue;
            }
            let name = format!("{name}{}", cell.name());
            let levels = near.levels(far, true);
            self.write(&name, &levels)?;
            let places = vec![(cell.pivot(), Quat::IDENTITY)];
            objects.push(Object { name, solid: None, solid_faces: 0, places, faces: count(&levels), pictures: pictures(&levels) });
        }
        self.lonely_far.fetch_add(far.values().map(Shape::faces).sum(), Ordering::Relaxed);
        Ok(objects)
    }

    /// Writes a model's levels when they are wanted.
    fn write(&self, name: &str, levels: &[Shape]) -> Result<()> {
        if levels[0].faces() == 0 || !self.wanted.has("models") || !self.wanted.is_named(name) {
            return Ok(());
        }
        glb::write_model(&self.out.join(format!("models/{name}.glb")), levels)
    }

    fn write_solid(&self, name: &str, faces: &Faces) -> Result<()> {
        if faces.0.is_empty() || !self.wanted.has("solids") || !self.wanted.is_named(name) {
            return Ok(());
        }
        glb::write_solid(&self.out.join(format!("solids/{name}.glb")), faces, self.kinds)
    }
}

fn count(levels: &[Shape]) -> Vec<usize> {
    levels.iter().map(Shape::faces).collect()
}

fn pictures(levels: &[Shape]) -> HashSet<String> {
    let looks = levels.iter().flat_map(|level| &level.sections).map(|section| &section.look);
    looks.flat_map(|look| [&look.colour, &look.normal, &look.shine, &look.glow]).flatten().cloned().collect()
}

/// Takes away what an earlier run wrote and this one does not use.
fn clean(out: &Path, objects: &[Object], ground: &[Ground]) -> Result<()> {
    let mut used: HashSet<String> = HashSet::new();
    for object in objects {
        used.insert(format!("models/{}.glb", object.name));
        used.extend(object.solid.iter().map(|name| format!("solids/{name}.glb")));
        used.extend(object.pictures.iter().map(|file| format!("pictures/{file}")));
    }
    used.extend(ground.iter().map(|piece| format!("solids/{}.glb", piece.name)));
    for folder in ["pictures", "models", "solids"] {
        for entry in std::fs::read_dir(out.join(folder))? {
            let entry = entry?;
            if !used.contains(&format!("{folder}/{}", entry.file_name().to_string_lossy())) {
                std::fs::remove_file(entry.path())?;
            }
        }
    }
    Ok(())
}

/// Whether a thing reaches too far from its place, or over the edge of the world, and has to be cut into squares.
fn is_large(seen: &Seen, stands: &[(Vec3, Quat)]) -> bool {
    let shapes = || std::iter::once(&seen.near).chain(&seen.far);
    let corners = || shapes().flat_map(Shape::corners).map(|c| Vec3::from(c.at)).chain(seen.solid.0.iter().flat_map(|(face, _)| *face));
    if corners().any(|at| at.abs().max_element() > REACH) {
        return true;
    }
    let radius = corners().map(Vec3::length).fold(0.0, f32::max);
    let is_near_edge = |at: &Vec3| at.x.abs().max(at.z.abs()) + radius > WORLD_LIMIT;
    stands.iter().filter(|(at, _)| is_near_edge(at)).any(|(at, turn)| corners().any(|corner| {
        let corner = *turn * corner + *at;
        corner.x.abs().max(corner.z.abs()) > WORLD_LIMIT
    }))
}

/// The map's own collision, that of large things and the walls of interiors, by squares.
fn make_ground(maker: &Maker, large: Vec<Faces>) -> Result<Vec<Ground>> {
    let mut whole = large;
    let to_world = |solid: &Solid| {
        let mut faces = Faces::default();
        faces.add_solid(solid);
        faces.moved(Quat::IDENTITY, grid::place(Vec3::ZERO))
    };
    whole.extend(maker.source.map.iter().map(to_world));
    for interior in &maker.source.city.interiors {
        whole.push(maker.solid(&interior.model)?.moved(grid::turn(interior.turn), grid::place(interior.at)));
    }
    let mut cells: BTreeMap<Cell, Faces> = BTreeMap::new();
    whole.iter().for_each(|faces| faces.split_into(&mut cells));
    cells.retain(|cell, faces| cell.is_in_world() && !faces.0.is_empty());
    let made: Vec<Result<Ground>> = cells
        .into_par_iter()
        .map(|(cell, faces)| {
            let name = format!("ground{}", cell.name());
            maker.write_solid(&name, &faces)?;
            Ok(Ground { name, at: cell.pivot(), faces: faces.0.len() })
        })
        .collect();
    made.into_iter().collect()
}

fn write_json(path: &Path, value: &Value) -> Result<()> {
    std::fs::write(path, serde_json::to_string(value).map_err(|e| Error(e.to_string()))?)?;
    Ok(())
}

fn rounded<const N: usize>(values: [f32; N], parts: f64) -> Vec<f64> {
    values.iter().map(|v| (*v as f64 * parts).round() / parts).collect()
}

fn plan(objects: &[Object], ground: &[Ground]) -> Value {
    let mut items = Vec::new();
    for (number, object) in objects.iter().enumerate() {
        items.extend(object.places.iter().map(|(at, _)| Item { object: number, at: *at, solid: object.solid_faces * FACE_BYTES }));
    }
    items.extend(ground.iter().enumerate().map(|(i, piece)| Item { object: objects.len() + i, at: piece.at, solid: piece.faces * FACE_BYTES }));
    // Which copy an item is follows from its place.
    let turns: HashMap<(usize, [u32; 3]), Vec<Quat>> = objects.iter().enumerate().fold(HashMap::new(), |mut turns, (number, object)| {
        for (at, turn) in &object.places {
            turns.entry((number, at.to_array().map(f32::to_bits))).or_insert_with(Vec::new).push(*turn);
        }
        turns
    });
    let mut left = turns;
    let areas = areas::split(items).into_iter().enumerate().map(|(number, items)| {
        let mut places: BTreeMap<usize, Vec<Value>> = BTreeMap::new();
        let mut pieces = Vec::new();
        for item in &items {
            if item.object >= objects.len() {
                let piece = &ground[item.object - objects.len()];
                pieces.push(json!({ "solid": format!("solids/{}.glb", piece.name), "at": piece.at.to_array() }));
                continue;
            }
            let turn = left.get_mut(&(item.object, item.at.to_array().map(f32::to_bits))).and_then(Vec::pop).unwrap_or_default();
            places.entry(item.object).or_default().push(json!({ "at": rounded(item.at.to_array(), 1e4), "turn": rounded(turn.to_array(), 1e7) }));
        }
        let rows: Vec<Value> = places
            .into_iter()
            .map(|(number, places)| {
                let object = &objects[number];
                let solid = object.solid.as_ref().map(|name| format!("solids/{name}.glb"));
                json!({ "name": object.name, "shape": { "model": format!("models/{}.glb", object.name) }, "solid": solid, "places": places })
            })
            .collect();
        json!({ "name": format!("city_{:02}", number + 1), "objects": rows, "ground": pieces })
    });
    let areas: Vec<Value> = areas.collect();
    let mut plan: Value = serde_json::from_str(include_str!("plan.json")).expect("plan.json is part of this program");
    let spots: Value = serde_json::from_str(include_str!("spots.json")).expect("spots.json is part of this program");
    let bases = spots["bases"].as_array().into_iter().flatten().map(|base| json!({ "at": base["at"], "spawns": SPAWNS, "zone": base["zone"], "vehicles": base["vehicles"], "limits": base["limits"] }));
    plan["bases"] = bases.collect();
    let sectors = spots["sectors"].as_array().into_iter().flatten().map(|sector| json!({ "zone": sector["zone"], "flags": sector["flags"] }));
    plan["sectors"] = sectors.collect();
    plan["areas"] = json!(areas);
    plan
}

/// The same city for Breakthrough, as a map has one mode.
fn breakthrough(mut plan: Value) -> Value {
    let own: Value = serde_json::from_str(include_str!("push.json")).expect("push.json is part of this program");
    for part in ["bases", "sectors"] {
        plan[part] = own[part].clone();
    }
    plan["mod_name"] = json!("vicebt");
    plan["name"] = json!("MP_Vicbt");
    plan["mode"] = json!("Breakthrough0");
    // the game has room for three parts here, so two are one
    if let Some(parts) = plan["factions"][0]["briefing"].as_array_mut().filter(|parts| parts.len() == 4) {
        let words = [&parts[2], &parts[3]].map(|part| part["text"].as_str().unwrap_or_default()).join(" ");
        parts.truncate(2);
        parts.push(json!({ "sound": "factions/voices/quandalia_34.wav", "text": words }));
    }
    plan
}

/// The flags, soldiers and voices of the factions. They are
/// beside this program's source.
fn copy_factions(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_factions(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn write_data(game: &Path, out: &Path, source: &Source, kept: &[&Place]) -> Result<()> {
    let text = |path: &str| std::fs::read(game.join(path)).map(|data| String::from_utf8_lossy(&data).into_owned()).map_err(|e| Error(format!("{path}: {e}")));
    std::fs::write(out.join("spots.json"), include_str!("spots.json"))?;
    write_json(&out.join("water.json"), &data::water(&text("common/data/water.dat")?))?;
    write_json(&out.join("lights.json"), &data::lights(kept, &source.archives)?)?;
    write_json(&out.join("ladders.json"), &data::ladders(kept, &source.city))?;
    write_json(&out.join("cars.json"), &data::cars(&source.city, &text("common/data/vehicles.ide")?))?;
    write_json(&out.join("zones.json"), &data::zones(&text("common/data/info.zon")?, &game.join("common/text/american.gxt"))?)
}

pub fn run(game: &Path, out: &Path, wanted: &Wanted) -> Result<()> {
    let started = std::time::Instant::now();
    let say = |what: &str| println!("{:5.1} s  {what}", started.elapsed().as_secs_f32());
    for folder in ["pictures", "models", "solids"] {
        std::fs::create_dir_all(out.join(folder))?;
    }
    let mut report = Report::default();
    let source = open(game, &mut report)?;
    say(&format!("{} things, {} models read", source.city.places.len(), source.models.len()));
    let mut kept: Vec<&Place> = Vec::new();
    for place in &source.city.places {
        match reason_to_leave_out(place, &source) {
            Some(why) => report.leave_out(why, &place.stand.model),
            None => kept.push(place),
        }
    }
    if kept.is_empty() {
        return fail("nothing of the city can be read");
    }
    if wanted.has("data") {
        write_data(game, out, &source, &kept)?;
    }

    let stands = kept.iter().flat_map(|place| [Some(&place.stand), place.far.as_ref()]).flatten();
    let asks = stands.filter_map(|stand| Some((stand, source.models.get(&stand.model)?)));
    let asked: HashSet<_> = asks.flat_map(|(stand, model)| model.used_shaders().flat_map(|shader| look::asks(&stand.textures, shader))).collect();
    let folder = out.join("pictures");
    let files: Vec<String> = kept.iter().map(|place| format!("{}.wdr", place.stand.model)).collect::<BTreeSet<_>>().into_iter().collect();
    let pictures = Pictures::read(&source.archives, &files, &asked, wanted.has("pictures").then_some(folder.as_path()))?;
    say(&format!("{} pictures", pictures.files().len()));

    let materials = std::fs::read(game.join("common/data/materials/materials.dat"))?;
    let kinds = solid::kinds(&String::from_utf8_lossy(&materials));
    let mut by_model: BTreeMap<&str, Vec<&Place>> = BTreeMap::new();
    kept.iter().for_each(|place| by_model.entry(&place.stand.model).or_default().push(place));
    let names: BTreeSet<String> = by_model.keys().map(|name| plain(name)).collect();
    if names.len() != by_model.len() {
        return fail("two models have the same plain name");
    }
    let maker = Maker { source: &source, pictures: &pictures, kinds: &kinds, out, wanted, lonely_far: AtomicUsize::new(0) };
    let made: Vec<Result<Made>> = by_model.par_iter().map(|(name, places)| maker.make(&plain(name), places)).collect();
    let (mut objects, mut large) = (Vec::new(), Vec::new());
    for result in made {
        let (more, solids) = result?;
        objects.extend(more);
        large.extend(solids);
    }
    objects.retain(|object| object.faces.first().is_some_and(|faces| *faces > 0));
    say(&format!("{} models made", objects.len()));
    let ground = make_ground(&maker, large)?;
    say(&format!("{} pieces of ground", ground.len()));
    if wanted.is_all() {
        clean(out, &objects, &ground)?;
    }
    if wanted.has("plan") {
        let plan = plan(&objects, &ground);
        write_json(&out.join("map.json"), &plan)?;
        write_json(&out.join("breakthrough.json"), &breakthrough(plan))?;
        copy_factions(&Path::new(env!("CARGO_MANIFEST_DIR")).join("factions"), &out.join("factions"))?;
    }

    let placed = |level: fn(&Object) -> usize| objects.iter().map(|o| level(o) * o.places.len()).sum();
    report.counts = BTreeMap::from([
        ("things_in_source", source.city.places.len()),
        ("things_kept", kept.len()),
        ("source_models_kept", by_model.len()),
        ("source_models_cut", by_model.len() - objects.iter().filter(|o| names.contains(&o.name)).count()),
        ("objects", objects.len()),
        ("places", objects.iter().map(|o| o.places.len()).sum()),
        ("near_faces", objects.iter().map(|o| o.faces[0]).sum()),
        ("near_faces_placed", placed(|o| o.faces[0])),
        ("farthest_faces_placed", placed(|o| *o.faces.last().unwrap_or(&0))),
        ("levels", objects.iter().map(|o| o.faces.len()).sum()),
        ("far_faces_without_near", maker.lonely_far.load(Ordering::Relaxed)),
        ("ground_pieces", ground.len()),
        ("ground_faces", ground.iter().map(|g| g.faces).sum()),
        ("object_solids", objects.iter().filter(|o| o.solid.is_some()).count()),
        ("object_solid_faces", objects.iter().map(|o| o.solid_faces).sum()),
        ("object_solid_faces_placed", placed(|o| o.solid_faces)),
        ("pictures", pictures.files().len()),
    ]);
    report.problems.extend(pictures.unread.iter().cloned());
    write_json(&out.join("report.json"), &json!({ "counts": report.counts, "left_out": report.left_out, "missing_pictures": pictures.missing, "problems": report.problems }))?;
    for (what, count) in &report.counts {
        println!("{count:>10}  {what}");
    }
    say("done");
    Ok(())
}
