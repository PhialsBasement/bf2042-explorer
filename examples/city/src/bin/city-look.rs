//! Draws views of a converted folder, and checks it. Reads only what the folder holds, with another glTF reader than the one that wrote it.
//! usage: city-look OUT check                  says what is wrong with the folder
//!        city-look OUT rays                   compares the floor that is seen with the collision, every 2 m
//!        city-look OUT spots RADIUS X Z [X Z...]  the nearest flat place under the open sky to each, that can be walked to from the first
//!        city-look OUT view PNG X Y Z DIRECTION DOWN WIDE [LEVEL]    a view; degrees; DIRECTION 0 is north, 90 east
//!        city-look OUT map PNG                the whole city as a grey map, 4096 by 4096
//!        city-look OUT above PNG X Z METRES [solids]                 straight down on a square
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use glam::{Mat4, Quat, Vec2, Vec3, Vec4};
use rayon::prelude::*;
use serde_json::Value;

const WIDTH: usize = 1600;
const HEIGHT: usize = 900;
const WORLD_LIMIT: f32 = 2048.0;
/// The farthest that a point may be from its pivot along an axis, in metres.
const REACH: f32 = 64.0;
const MOST_OBJECTS: usize = 900;
const MOST_PLACES: usize = 1000;
const MOST_SOLID: u64 = 16 << 20;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

struct Part {
    at: Vec<Vec3>,
    uv: Vec<Vec2>,
    normal: Vec<Vec3>,
    indices: Vec<u32>,
    kind: String,
    colour: Option<String>,
    pictures: Vec<String>,
}

struct Model {
    levels: Vec<Vec<Part>>,
    reach: f32,
}

fn read(path: &Path) -> Result<Model> {
    let (document, buffers, _) = gltf_parts(path)?;
    let mut levels = Vec::new();
    let mut reach = 0.0f32;
    for (number, node) in document.nodes().enumerate() {
        let name = node.name().unwrap_or_default();
        if name != format!("lod{number}") && name != "solid" {
            return Err(format!("node {number} is called {name:?}").into());
        }
        let mesh = node.mesh().ok_or("a node without a mesh")?;
        let mut parts = Vec::new();
        for primitive in mesh.primitives() {
            let reader = primitive.reader(|_| Some(&buffers));
            let at: Vec<Vec3> = reader.read_positions().ok_or("no positions")?.map(Vec3::from).collect();
            let indices: Vec<u32> = reader.read_indices().ok_or("no indices")?.into_u32().collect();
            if indices.iter().any(|i| *i as usize >= at.len()) || at.iter().any(|p| !p.is_finite()) {
                return Err("a broken corner".into());
            }
            reach = at.iter().map(|p| p.abs().max_element()).fold(reach, f32::max);
            let material = primitive.material();
            let extras: Value = material.extras().as_ref().map(|raw| serde_json::from_str(raw.get())).transpose()?.unwrap_or_default();
            let text = |key: &str| extras[key].as_str().map(str::to_string);
            parts.push(Part {
                uv: reader.read_tex_coords(0).map(|uv| uv.into_f32().map(Vec2::from).collect()).unwrap_or_default(),
                normal: reader.read_normals().map(|n| n.map(Vec3::from).collect()).unwrap_or_default(),
                kind: text("kind").or(material.name().map(str::to_string)).unwrap_or_default(),
                colour: text("colour"),
                pictures: ["colour", "normal", "shine", "glow"].iter().filter_map(|key| text(key)).collect(),
                at,
                indices,
            });
        }
        levels.push(parts);
    }
    Ok(Model { levels, reach })
}

fn gltf_parts(path: &Path) -> Result<(gltf::Document, Vec<u8>, ())> {
    let data = std::fs::read(path)?;
    let file = gltf::Gltf::from_slice(&data)?;
    Ok((file.document, file.blob.ok_or("no data")?, ()))
}

struct Place {
    model: usize,
    at: Vec3,
    turn: Quat,
}

struct World {
    models: Vec<Model>,
    names: Vec<String>,
    places: Vec<Place>,
}

fn vector(value: &Value) -> Vec3 {
    Vec3::from_array(std::array::from_fn(|i| value[i].as_f64().unwrap_or(f64::NAN) as f32))
}

fn turn(value: &Value) -> Quat {
    Quat::from_array(std::array::from_fn(|i| value[i].as_f64().unwrap_or(f64::NAN) as f32))
}

/// All that is seen, or all that is solid.
fn open(out: &Path, solids: bool) -> Result<World> {
    let plan: Value = serde_json::from_slice(&std::fs::read(out.join("map.json"))?)?;
    let mut numbers: HashMap<String, usize> = HashMap::new();
    let mut places = Vec::new();
    let mut add = |file: &str, at: Vec3, turn: Quat| {
        let next = numbers.len();
        places.push(Place { model: *numbers.entry(file.to_string()).or_insert(next), at, turn });
    };
    for area in plan["areas"].as_array().ok_or("no areas")? {
        for object in area["objects"].as_array().into_iter().flatten() {
            let file = if solids { &object["solid"] } else { &object["shape"]["model"] };
            let Some(file) = file.as_str() else { continue };
            object["places"].as_array().into_iter().flatten().for_each(|place| add(file, vector(&place["at"]), turn(&place["turn"])));
        }
        for piece in area["ground"].as_array().into_iter().flatten().filter(|_| solids) {
            add(piece["solid"].as_str().ok_or("ground without a solid")?, vector(&piece["at"]), Quat::IDENTITY);
        }
    }
    let mut names = vec![String::new(); numbers.len()];
    numbers.into_iter().for_each(|(name, number)| names[number] = name);
    let models = names.par_iter().map(|name| read(&out.join(name)).map_err(|e| format!("{name}: {e}").into())).collect::<Result<_>>()?;
    Ok(World { models, names, places })
}

struct Picture {
    size: [usize; 2],
    pixels: Vec<u8>,
}

fn pictures(out: &Path, world: &World, level: usize, near: impl Fn(&Place) -> bool) -> HashMap<String, Picture> {
    let wanted = world.places.iter().filter(|p| near(p)).flat_map(|p| &world.models[p.model].levels[level.min(world.models[p.model].levels.len() - 1)]);
    let wanted: HashSet<&String> = wanted.filter_map(|part| part.colour.as_ref()).collect();
    let read = |name: &&String| {
        const SIDE: u32 = 256;
        let picture = image::open(out.join("pictures").join(name)).ok()?;
        let picture = picture.thumbnail(SIDE, SIDE).to_rgba8();
        Some((name.to_string(), Picture { size: [picture.width() as usize, picture.height() as usize], pixels: picture.into_raw() }))
    };
    wanted.into_par_iter().filter_map(|name| read(&name)).collect()
}

fn sample(picture: Option<&Picture>, uv: Vec2) -> [u8; 4] {
    // Bright pink: a surface without its picture has to be seen.
    let Some(picture) = picture else { return [255, 0, 255, 255] };
    let [width, height] = picture.size;
    let spot = |value: f32, size: usize| ((value - value.floor()) * size as f32) as usize % size;
    let at = 4 * (spot(uv.y, height) * width + spot(uv.x, width));
    picture.pixels[at..at + 4].try_into().expect("four bytes")
}

/// Draws with a depth for each point; several threads may draw at once.
struct Canvas {
    width: usize,
    height: usize,
    /// Depth in the upper half, colour in the lower: the smallest wins.
    points: Vec<AtomicU64>,
}

const FAR_AWAY: u64 = ((u32::MAX as u64) << 32) | 0xB0C8_E0;

impl Canvas {
    fn new(width: usize, height: usize) -> Canvas {
        Canvas { width, height, points: (0..width * height).map(|_| AtomicU64::new(FAR_AWAY)).collect() }
    }

    fn triangle(&self, corners: [Vec4; 3], uv: [Vec2; 3], light: f32, picture: Option<&Picture>, is_flat: Option<[u8; 3]>) {
        const NEAR: f32 = 0.05;
        // Cut off what is behind the eye.
        let mut polygon: Vec<(Vec4, Vec2)> = Vec::with_capacity(4);
        for i in 0..3 {
            let (a, b) = ((corners[i], uv[i]), (corners[(i + 1) % 3], uv[(i + 1) % 3]));
            if a.0.w >= NEAR {
                polygon.push(a);
            }
            if (a.0.w - NEAR) * (b.0.w - NEAR) < 0.0 {
                let part = (NEAR - a.0.w) / (b.0.w - a.0.w);
                polygon.push((a.0.lerp(b.0, part), a.1.lerp(b.1, part)));
            }
        }
        for i in 2..polygon.len() {
            self.fill([polygon[0], polygon[i - 1], polygon[i]], light, picture, is_flat);
        }
    }

    fn fill(&self, corners: [(Vec4, Vec2); 3], light: f32, picture: Option<&Picture>, is_flat: Option<[u8; 3]>) {
        let size = Vec2::new(self.width as f32, self.height as f32);
        let screen = corners.map(|(p, _)| (Vec2::new(p.x, -p.y) / p.w * 0.5 + 0.5) * size);
        let whole = (screen[1] - screen[0]).perp_dot(screen[2] - screen[0]);
        if whole.abs() < 1e-6 || !whole.is_finite() {
            return;
        }
        let low = screen[0].min(screen[1]).min(screen[2]).max(Vec2::ZERO);
        let high = screen[0].max(screen[1]).max(screen[2]).min(size - 1.0);
        for y in low.y as usize..=high.y.max(0.0) as usize {
            for x in low.x as usize..=high.x.max(0.0) as usize {
                let point = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                let a = (screen[1] - point).perp_dot(screen[2] - point) / whole;
                let b = (screen[2] - point).perp_dot(screen[0] - point) / whole;
                let c = 1.0 - a - b;
                if a < 0.0 || b < 0.0 || c < 0.0 || x >= self.width || y >= self.height {
                    continue;
                }
                let over = [a / corners[0].0.w, b / corners[1].0.w, c / corners[2].0.w];
                let sum: f32 = over.iter().sum();
                let uv = (corners[0].1 * over[0] + corners[1].1 * over[1] + corners[2].1 * over[2]) / sum;
                let depth = corners[0].0.z * a / corners[0].0.w + corners[1].0.z * b / corners[1].0.w + corners[2].0.z * c / corners[2].0.w;
                if !(0.0..=1.0).contains(&depth) {
                    continue;
                }
                let colour = match is_flat {
                    Some([r, g, b]) => [r, g, b, 255],
                    None => sample(picture, uv),
                };
                if colour[3] < 110 {
                    continue;
                }
                let [r, g, b] = [0, 1, 2].map(|i| (colour[i] as f32 * light).min(255.0) as u64);
                let value = ((depth as f64 * u32::MAX as f64 * 0.999) as u64) << 32 | r << 16 | g << 8 | b;
                self.points[y * self.width + x].fetch_min(value, Ordering::Relaxed);
            }
        }
    }

    fn save(&self, path: &str) -> Result<()> {
        let pixels = self.points.iter().map(|p| p.load(Ordering::Relaxed)).flat_map(|v| [(v >> 16) as u8, (v >> 8) as u8, v as u8]);
        image::RgbImage::from_raw(self.width as u32, self.height as u32, pixels.collect()).ok_or("no picture")?.save(path)?;
        Ok(())
    }
}

fn draw(world: &World, canvas: &Canvas, view: Mat4, level: usize, pictures: &HashMap<String, Picture>, near: impl Fn(&Place) -> bool + Sync, is_solid: bool) {
    let sun = Vec3::new(0.45, 0.8, 0.35).normalize();
    world.places.par_iter().filter(|p| near(p)).for_each(|place| {
        let model = &world.models[place.model];
        let to_world = Mat4::from_rotation_translation(place.turn, place.at);
        let whole = view * to_world;
        for part in &model.levels[level.min(model.levels.len() - 1)] {
            let picture = part.colour.as_ref().and_then(|name| pictures.get(name));
            let shade = (part.kind.bytes().map(u32::from).sum::<u32>() * 97 % 120) as u8 + 100;
            let flat = is_solid.then_some([shade, 255 - shade / 2, 180]);
            for face in part.indices.chunks_exact(3) {
                let at = [0, 1, 2].map(|i| part.at[face[i] as usize]);
                let normal = place.turn * (at[1] - at[0]).cross(at[2] - at[0]).normalize_or_zero();
                // Faces that are seen from behind are dark, so that wrong sides show.
                let light = if part.kind == "glow" { 1.0 } else { 0.45 + 0.6 * normal.dot(sun).max(0.0) };
                let uv = [0, 1, 2].map(|i| part.uv.get(face[i] as usize).copied().unwrap_or_default());
                canvas.triangle(at.map(|p| whole * p.extend(1.0)), uv, light, picture, flat);
            }
        }
    });
}

fn number(arguments: &[String], index: usize) -> Result<f32> {
    Ok(arguments.get(index).ok_or("a number is missing")?.parse()?)
}

fn view(out: &Path, arguments: &[String]) -> Result<()> {
    let eye = Vec3::new(number(arguments, 1)?, number(arguments, 2)?, number(arguments, 3)?);
    let (direction, down, wide) = (number(arguments, 4)?.to_radians(), number(arguments, 5)?.to_radians(), number(arguments, 6)?);
    let level = number(arguments, 7).unwrap_or(0.0) as usize;
    const FARTHEST: f32 = 1500.0;
    let world = open(out, false)?;
    let near = |place: &Place| (place.at - eye).length() < FARTHEST;
    let pictures = pictures(out, &world, level, near);
    let forward = Vec3::new(direction.sin() * down.cos(), -down.sin(), -direction.cos() * down.cos());
    let canvas = Canvas::new(WIDTH, HEIGHT);
    let lens = Mat4::perspective_rh(wide.to_radians() * HEIGHT as f32 / WIDTH as f32, WIDTH as f32 / HEIGHT as f32, 0.1, FARTHEST + 200.0);
    draw(&world, &canvas, lens * Mat4::look_to_rh(eye, forward, Vec3::Y), level, &pictures, near, false);
    canvas.save(&arguments[0])
}

/// Higher than all that stands in the city, in metres.
const TOP: f32 = 1000.0;

fn above(out: &Path, arguments: &[String]) -> Result<()> {
    let (x, z, metres) = (number(arguments, 1)?, number(arguments, 2)?, number(arguments, 3)?);
    let solids = arguments.get(4).is_some_and(|word| word == "solids");
    let world = open(out, solids)?;
    let near = |place: &Place| (place.at.x - x).abs() < metres / 2.0 + REACH && (place.at.z - z).abs() < metres / 2.0 + REACH;
    let pictures = if solids { HashMap::new() } else { pictures(out, &world, 0, near) };
    const SIDE: usize = 1800;
    let canvas = Canvas::new(SIDE, SIDE);
    let half = metres / 2.0;
    let lens = Mat4::orthographic_rh(-half, half, -half, half, 0.0, 2.0 * TOP);
    draw(&world, &canvas, lens * Mat4::look_to_rh(Vec3::new(x, TOP, z), Vec3::NEG_Y, Vec3::NEG_Z), 0, &pictures, near, solids);
    canvas.save(&arguments[0])
}

/// The whole city as the game shows its maps: grey, a metre for each point, with the sea, shadows and dark edges.
fn map(out: &Path, arguments: &[String]) -> Result<()> {
    /// Points are drawn finer and then mixed, as pictures flicker otherwise.
    const FINER: usize = 2;
    const SIDE: usize = 2 * WORLD_LIMIT as usize;
    /// How far a shadow reaches, in metres, and how steep the sun is: metres down for each metre along.
    const SHADOW: usize = 90;
    const STEEP: f32 = 1.3;
    /// How wide the dark edge is, in metres.
    const EDGE: f32 = 130.0;
    let water: Value = serde_json::from_slice(&std::fs::read(out.join("water.json"))?)?;
    let sea = water["sea_level"].as_f64().ok_or("no sea level")? as f32;
    let world = open(out, false)?;
    let pictures = pictures(out, &world, 0, |_| true);
    let canvas = Canvas::new(FINER * SIDE, FINER * SIDE);
    let lens = Mat4::orthographic_rh(-WORLD_LIMIT, WORLD_LIMIT, -WORLD_LIMIT, WORLD_LIMIT, 0.0, 2.0 * TOP);
    draw(&world, &canvas, lens * Mat4::look_to_rh(Vec3::Y * TOP, Vec3::NEG_Y, Vec3::NEG_Z), 0, &pictures, |_| true, false);

    let parts = |x: usize, y: usize| (0..FINER * FINER).map(move |i| (FINER * y + i / FINER) * FINER * SIDE + FINER * x + i % FINER);
    let seen = |x: usize, y: usize| {
        let (mut height, mut grey) = (0.0, 0.0);
        for value in parts(x, y).map(|i| canvas.points[i].load(Ordering::Relaxed)) {
            let depth = (value >> 32) as f32 / u32::MAX as f32;
            height += if depth >= 1.0 { 0.0 } else { TOP - depth * 2.0 * TOP };
            grey += 0.3 * ((value >> 16) & 255) as f32 + 0.59 * ((value >> 8) & 255) as f32 + 0.11 * (value & 255) as f32;
        }
        [height, grey].map(|sum| sum / (FINER * FINER) as f32)
    };
    let land: Vec<[f32; 2]> = (0..SIDE * SIDE).into_par_iter().map(|i| seen(i % SIDE, i / SIDE)).collect();
    let pixels: Vec<u8> = (0..SIDE * SIDE).into_par_iter().map(|i| {
        let (x, y) = (i % SIDE, i / SIDE);
        let [height, grey] = land[i];
        let floor = height.max(sea);
        // the sun is in the north west, as on paper maps
        let is_dark = (1..=SHADOW.min(x).min(y)).any(|step| land[i - step * (SIDE + 1)][0] > floor + 1.0 + STEEP * step as f32);
        let ground = if height < sea { 30.0 + 34.0 * ((height - sea) / 9.0).exp() } else { 22.0 + 0.82 * grey };
        let from_edge = [x, y, SIDE - 1 - x, SIDE - 1 - y].map(|metres| (1.0 - metres as f32 / EDGE).max(0.0));
        let corner = Vec2::new(from_edge[0].max(from_edge[2]), from_edge[1].max(from_edge[3])).length();
        let fade = 1.0 - corner.min(1.0) * corner.min(1.0) * (3.0 - 2.0 * corner.min(1.0));
        (ground * if is_dark { 0.5 } else { 1.0 } * fade).clamp(0.0, 255.0) as u8
    }).collect();
    image::GrayImage::from_raw(SIDE as u32, SIDE as u32, pixels).ok_or("no picture")?.save(&arguments[0])?;
    Ok(())
}

/// Names and numbers of what is wrong.
fn check(out: &Path) -> Result<()> {
    let plan: Value = serde_json::from_slice(&std::fs::read(out.join("map.json"))?)?;
    let mut wrong: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    let mut says = |what: &'static str, who: String| wrong.entry(what).or_default().push(who);
    for area in plan["areas"].as_array().ok_or("no areas")? {
        let name = area["name"].as_str().unwrap_or_default();
        let list = |key: &str| area[key].as_array().cloned().unwrap_or_default();
        let (objects, ground) = (list("objects"), list("ground"));
        let solids: HashSet<&str> = objects.iter().chain(&ground).filter_map(|o| o["solid"].as_str()).collect();
        let bytes: u64 = solids.iter().filter_map(|file| std::fs::metadata(out.join(file)).ok()).map(|m| m.len()).sum();
        let names: HashSet<&str> = objects.iter().filter_map(|o| o["name"].as_str()).collect();
        let most = objects.iter().map(|o| o["places"].as_array().map_or(0, Vec::len)).max().unwrap_or(0);
        println!("{name}: {} objects, {} pieces of ground, at most {most} places, {:.1} MB of collision", objects.len(), ground.len(), bytes as f64 / (1 << 20) as f64);
        if objects.len() + ground.len() > MOST_OBJECTS || most > MOST_PLACES || bytes > MOST_SOLID {
            says("area over its limits", name.into());
        }
        if names.len() != objects.len() {
            says("area with two objects of one name", name.into());
        }
    }
    let mut used = HashSet::new();
    for solids in [false, true] {
        let world = open(out, solids)?;
        let turned = |place: &Place| (place.turn.length() - 1.0).abs() > 1e-4 || !place.at.is_finite();
        world.places.iter().filter(|p| turned(p)).for_each(|p| says("broken place", world.names[p.model].clone()));
        for (model, name) in world.models.iter().zip(&world.names) {
            used.insert(name.clone());
            if model.reach > REACH {
                says("out of reach of its pivot", format!("{name} {}", model.reach));
            }
            for part in model.levels.iter().flatten() {
                part.pictures.iter().filter(|p| !out.join("pictures").join(p).is_file()).for_each(|p| says("missing picture", p.clone()));
                used.extend(part.pictures.iter().map(|p| format!("pictures/{p}")));
                if !solids && part.colour.is_none() {
                    says("no colour picture", name.clone());
                }
                let collapsed = part.indices.chunks_exact(3).filter(|f| {
                    let at = [0, 1, 2].map(|i| part.at[f[i] as usize]);
                    (at[1] - at[0]).cross(at[2] - at[0]).length() == 0.0
                });
                if collapsed.count() > 0 {
                    says("collapsed face", name.clone());
                }
                if part.uv.iter().any(|uv| uv.abs().max_element() > 1024.0) {
                    says("texture coordinates over 1024", name.clone());
                }
                if !solids && part.normal.iter().any(|n| (n.length() - 1.0).abs() > 0.01) {
                    says("normal that is not 1 long", name.clone());
                }
            }
        }
        let over = world.places.par_iter().filter(|place| {
            let parts = world.models[place.model].levels[0].iter().flat_map(|part| &part.at);
            parts.map(|p| place.turn * *p + place.at).any(|p| p.x.abs().max(p.z.abs()) > WORLD_LIMIT + 1e-3)
        });
        let over: Vec<&Place> = over.collect();
        over.iter().for_each(|p| says("past the edge of the world", world.names[p.model].clone()));
        cracks(&world, solids);
    }
    for folder in ["models", "solids", "pictures"] {
        for entry in std::fs::read_dir(out.join(folder))?.flatten() {
            let name = format!("{folder}/{}", entry.file_name().to_string_lossy());
            if !used.contains(&name) {
                says("file that nothing uses", name);
            }
        }
    }
    for (what, who) in &wrong {
        println!("{:>6}  {what}: {}", who.len(), who.iter().take(12).cloned().collect::<Vec<_>>().join(", "));
    }
    Ok(())
}

/// Counts points on the walls between squares that the other side lacks. Only points of cut edges count: a model may simply end at a wall.
fn cracks(world: &World, solids: bool) {
    let mut sides: HashMap<(String, [i32; 3]), HashSet<usize>> = HashMap::new();
    for (number, place) in world.places.iter().enumerate() {
        let name = &world.names[place.model];
        let pivot = place.at;
        let is_square = place.turn == Quat::IDENTITY && (pivot.x.abs() % 64.0) == 32.0 && (pivot.z.abs() % 64.0) == 32.0;
        if !is_square {
            continue;
        }
        let whole = if solids { "ground".to_string() } else { name.rsplitn(if name.contains("_up") || name.contains("_down") { 4 } else { 3 }, '_').last().unwrap_or(name).to_string() };
        for point in world.models[place.model].levels[0].iter().flat_map(|part| &part.at) {
            if point.x.abs() == 32.0 || point.z.abs() == 32.0 {
                let key = ((*point + pivot) * 32.0).round().as_ivec3().to_array();
                sides.entry((whole.clone(), key)).or_default().insert(number);
            }
        }
    }
    let both = sides.values().filter(|s| s.len() > 1).count();
    println!("{}: {} points on walls between squares, {both} of them on both sides", if solids { "collision" } else { "models" }, sides.len());
}

/// Every height at which a column meets a face.
struct Columns {
    side: usize,
    heights: Vec<std::sync::Mutex<Vec<(f32, u32)>>>,
}

const SPACING: f32 = 2.0;

fn columns(world: &World, is_floor: impl Fn(&Part) -> bool + Sync, only_up: bool) -> Columns {
    let side = (2.0 * WORLD_LIMIT / SPACING) as usize;
    let columns = Columns { side, heights: (0..side * side).map(|_| Default::default()).collect() };
    world.places.par_iter().for_each(|place| {
        for part in world.models[place.model].levels[0].iter().filter(|part| is_floor(part)) {
            for face in part.indices.chunks_exact(3) {
                let at = [0, 1, 2].map(|i| place.turn * part.at[face[i] as usize] + place.at);
                columns.add(at, place.model as u32, only_up);
            }
        }
    });
    columns
}

impl Columns {
    fn add(&self, at: [Vec3; 3], who: u32, only_up: bool) {
        let flat = at.map(|p| (Vec2::new(p.x, p.z) + WORLD_LIMIT) / SPACING);
        let whole = (flat[1] - flat[0]).perp_dot(flat[2] - flat[0]);
        // Up is where the corners go around against the clock as seen from above, which has z to the south.
        if whole.abs() < 1e-9 || (only_up && whole > 0.0) {
            return;
        }
        let (low, high) = (flat[0].min(flat[1]).min(flat[2]), flat[0].max(flat[1]).max(flat[2]));
        for z in low.y.ceil().max(0.0) as usize..=(high.y.max(0.0) as usize).min(self.side - 1) {
            for x in low.x.ceil().max(0.0) as usize..=(high.x.max(0.0) as usize).min(self.side - 1) {
                let point = Vec2::new(x as f32, z as f32);
                let a = (flat[1] - point).perp_dot(flat[2] - point) / whole;
                let b = (flat[2] - point).perp_dot(flat[0] - point) / whole;
                let c = 1.0 - a - b;
                if a.min(b).min(c) < -1e-5 {
                    continue;
                }
                self.heights[z * self.side + x].lock().expect("no thread panics").push((at[0].y * a + at[1].y * b + at[2].y * c, who));
            }
        }
    }
}

/// As audit F did it: of the points whose topmost seen floor is over the sea, how many have collision there.
fn rays(out: &Path) -> Result<()> {
    const SEA: f32 = 1.0;
    const CLOSE: f32 = 0.5;
    let seen_world = open(out, false)?;
    let seen = columns(&seen_world, |part| part.kind == "solid", true);
    let solid_world = open(out, true)?;
    let solid = columns(&solid_world, |_| true, false);
    let (mut land, mut good, mut none) = (0, 0, 0);
    let mut lacking: HashMap<u32, usize> = HashMap::new();
    for (seen, solid) in seen.heights.iter().zip(&solid.heights) {
        let (seen, solid) = (seen.lock().expect("done"), solid.lock().expect("done"));
        let Some(top) = seen.iter().copied().max_by(|a, b| a.0.total_cmp(&b.0)).filter(|top| top.0 >= SEA) else { continue };
        land += 1;
        none += usize::from(solid.is_empty());
        if solid.iter().any(|(height, _)| (height - top.0).abs() < CLOSE) {
            good += 1;
        } else {
            *lacking.entry(top.1).or_default() += 1;
        }
    }
    println!("{land} points with a seen floor above the sea; {good} ({:.1}%) have collision within {CLOSE} m; {none} have none at all", 100.0 * good as f64 / land as f64);
    let mut lacking: Vec<(usize, &str)> = lacking.iter().map(|(who, count)| (*count, seen_world.names[*who as usize].as_str())).collect();
    lacking.sort_unstable_by(|a, b| b.cmp(a));
    lacking.iter().take(30).for_each(|(count, name)| println!("{count:>7}  {name}"));
    Ok(())
}

/// The squares that can be walked to from one, over the tops of the collision.
fn walkable(tops: &[f32], side: usize, from: usize) -> Vec<bool> {
    /// Metres up or down over one spacing: a kerb or a slope, no wall.
    const STEP: f32 = 0.8;
    let mut reached = vec![false; tops.len()];
    let mut next = vec![from];
    reached[from] = true;
    while let Some(here) = next.pop() {
        for there in [here.wrapping_sub(1), here + 1, here.wrapping_sub(side), here + side] {
            if there < tops.len() && !reached[there] && (tops[there] - tops[here]).abs() <= STEP {
                reached[there] = true;
                next.push(there);
            }
        }
    }
    reached
}

fn spots(out: &Path, arguments: &[String]) -> Result<()> {
    const FARTHEST: i32 = 60;
    const DRY: f32 = 2.0;
    /// Metres between the lowest and the highest ground of a place, and that anything may stand over it.
    const FLAT: f32 = 0.6;
    let radius = number(arguments, 0)? / SPACING;
    let highest = |columns: &Columns| -> Vec<f32> {
        columns.heights.iter().map(|c| c.lock().expect("done").iter().map(|h| h.0).fold(f32::MIN, f32::max)).collect()
    };
    let solid = columns(&open(out, true)?, |_| true, false);
    let (side, tops) = (solid.side, highest(&solid));
    let seen = highest(&columns(&open(out, false)?, |_| true, false));
    let round = radius.ceil() as i32;
    let area = (-round..=round).flat_map(|z| (-round..=round).map(move |x| (x, z))).filter(|(x, z)| ((x * x + z * z) as f32) <= radius * radius);
    let area: Vec<(i32, i32)> = area.collect();
    let index = |x: i32, z: i32| (z as usize) * side + x as usize;
    let mut reached: Option<Vec<bool>> = None;
    for pair in arguments[1..].chunks_exact(2) {
        let [x, z] = [0, 1].map(|i| pair[i].parse::<f32>().map(|v| ((v + WORLD_LIMIT) / SPACING).round() as i32));
        let (x, z) = (x?, z?);
        let mut tries: Vec<(i32, i32)> = (-FARTHEST..=FARTHEST).flat_map(|b| (-FARTHEST..=FARTHEST).map(move |a| (a, b))).collect();
        tries.sort_by_key(|(a, b)| a * a + b * b);
        let is_good = |(a, b): &&(i32, i32)| {
            let middle = tops[index(x + a, z + b)];
            let is_flat = |(c, d): &(i32, i32)| {
                let at = index(x + a + c, z + b + d);
                (tops[at] - middle).abs() <= FLAT / 2.0 && seen[at] <= middle + FLAT
            };
            middle > DRY && reached.as_ref().is_none_or(|r| r[index(x + a, z + b)]) && area.iter().all(is_flat)
        };
        let Some((a, b)) = tries.iter().find(is_good).copied() else {
            println!("nothing near {} {}", pair[0], pair[1]);
            continue;
        };
        let at = index(x + a, z + b);
        println!("{} {} -> [{}, {:.2}, {}]", pair[0], pair[1], (x + a) as f32 * SPACING - WORLD_LIMIT, tops[at], (z + b) as f32 * SPACING - WORLD_LIMIT);
        reached.get_or_insert_with(|| walkable(&tops, side, at));
    }
    Ok(())
}

fn main() -> Result<()> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [out, what, rest @ ..] = arguments.as_slice() else { return Err("see the top of this file for how to use it".into()) };
    let out = Path::new(out);
    match what.as_str() {
        "check" => check(out),
        "rays" => rays(out),
        "spots" if rest.len() > 2 => spots(out, rest),
        "view" if rest.len() > 6 => view(out, rest),
        "above" if rest.len() > 3 => above(out, rest),
        "map" if rest.len() == 1 => map(out, rest),
        _ => Err("see the top of this file for how to use it".into()),
    }
}
