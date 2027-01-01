//! What the next step needs besides the plan: water, lights, ladders, parked cars and the names of places.
use std::collections::HashMap;
use std::path::Path;

use glam::{Quat, Vec3};
use serde_json::{json, Value};

use crate::archive::Archives;
use crate::error::{fail, Error, Result};
use crate::grid;
use crate::places::{hash, City, Place};
use crate::source::Resource;

/// The height of the source's sea, in metres; its other water is pools and lakes.
const SEA: f32 = 1.0;
/// Street lamps are jointed models, whose lights are in no file: the older converter's list of them.
const LAMPS: &str = include_str!("lamps.tsv");

#[derive(Clone)]
struct Light {
    is_spot: bool,
    at: Vec3,
    direction: Vec3,
    colour: [u8; 3],
    strength: f32,
    reach: f32,
    /// Degrees from the middle of a spot, where it starts to fade and where it ends.
    cone: [f32; 2],
}

fn metres(at: Vec3) -> Value {
    json!(at.to_array().map(|v| (v as f64 * 1000.0).round() / 1000.0))
}

fn part(value: f32) -> Value {
    json!((value as f64 * 1e5).round() / 1e5)
}

/// Outlines go around: the source lists the corners of a strip.
pub fn water(text: &str) -> Value {
    const CORNER_FIELDS: usize = 7;
    let (mut sea, mut pools) = (Vec::new(), Vec::new());
    for line in text.lines() {
        let values: Vec<f32> = line.split_whitespace().filter_map(|v| v.parse().ok()).collect();
        if values.len() < 4 * CORNER_FIELDS {
            continue;
        }
        let mut outline: Vec<Vec3> = Vec::new();
        for corner in [0, 1, 3, 2].map(|c| &values[c * CORNER_FIELDS..]) {
            let at = grid::place(Vec3::new(corner[0], corner[1], corner[2]));
            if !outline.contains(&at) {
                outline.push(at);
            }
        }
        let points: Vec<Value> = outline.iter().map(|at| json!([at.x, at.z])).collect();
        if values[2] == SEA {
            sea.push(json!(points));
        } else {
            pools.push(json!({ "height": values[2] + grid::RAISE, "outline": points }));
        }
    }
    json!({ "sea_level": SEA + grid::RAISE, "sea": sea, "pools": pools })
}

fn lights_of(file: &[u8]) -> Vec<Light> {
    const LIST: usize = 0x80;
    const COUNT: usize = 0x84;
    const LIGHT: usize = 0x6C;
    const MOST: usize = 256;
    let Ok(resource) = Resource::open(file) else { return Vec::new() };
    let Some(root) = resource.root(COUNT + 2) else { return Vec::new() };
    let count = u16::from_le_bytes([root[COUNT], root[COUNT + 1]]) as usize;
    let pointer = u32::from_le_bytes(root[LIST..LIST + 4].try_into().expect("four bytes"));
    let Some(list) = (count <= MOST).then(|| resource.at(pointer, count * LIGHT)).flatten() else { return Vec::new() };
    list.chunks_exact(LIGHT).filter_map(read_light).collect()
}

fn read_light(light: &[u8]) -> Option<Light> {
    const POINT: u8 = 1;
    const SPOT: u8 = 2;
    let float = |at: usize| f32::from_le_bytes(light[at..at + 4].try_into().expect("four bytes"));
    let vector = |at: usize| Vec3::new(float(at), float(at + 4), float(at + 8));
    let (kind, strength, reach) = (light[0x5B], float(0x38), float(0x3C));
    let (at, direction) = (vector(0x04), vector(0x10));
    let is_good = at.is_finite() && direction.is_finite() && strength.is_finite() && reach.is_finite();
    if !is_good || strength <= 0.0 || reach <= 0.0 || (kind != POINT && kind != SPOT) {
        return None;
    }
    Some(Light { is_spot: kind == SPOT, at, direction, colour: [light[0x28], light[0x29], light[0x2A]], strength, reach, cone: [float(0x44), float(0x48)] })
}

/// Model, kind (1 point, 2 spot), place, direction, colour, strength, reach, cone.
fn lamps() -> HashMap<&'static str, Vec<Light>> {
    let mut lamps: HashMap<&str, Vec<Light>> = HashMap::new();
    for line in LAMPS.lines() {
        let Some((model, rest)) = line.split_once('\t') else { continue };
        let v: Vec<f32> = rest.split('\t').filter_map(|v| v.parse().ok()).collect();
        let light = Light {
            is_spot: v[0] == 2.0,
            at: Vec3::new(v[1], v[2], v[3]),
            direction: Vec3::new(v[4], v[5], v[6]),
            colour: [v[7] as u8, v[8] as u8, v[9] as u8],
            strength: v[10],
            reach: v[11],
            cone: [v[12], v[13]],
        };
        lamps.entry(model).or_default().push(light);
    }
    lamps
}

/// `places` are those that stand in the converted city.
pub fn lights(places: &[&Place], archives: &Archives) -> Result<Value> {
    let mut by_model: HashMap<&str, Vec<Light>> = lamps();
    let mut out = Vec::new();
    for place in places {
        let stand = &place.stand;
        if !by_model.contains_key(stand.model.as_str()) {
            let file = archives.read(&format!("{}.wdr", stand.model))?;
            by_model.insert(&stand.model, file.map_or(Vec::new(), |file| lights_of(&file)));
        }
        for light in &by_model[stand.model.as_str()] {
            let mut row = json!({
                "model": stand.model,
                "kind": if light.is_spot { "spot" } else { "point" },
                "at": metres(grid::place(stand.at + stand.turn * light.at)),
                "colour": light.colour,
                "reach": part(light.reach),
                "strength": part(light.strength),
                "is_inside": place.interior.is_some(),
            });
            if light.is_spot {
                row["direction"] = json!(grid::axes(stand.turn * light.direction).normalize_or(Vec3::NEG_Y).to_array().map(part));
                row["cone"] = json!(light.cone.map(part));
            }
            out.push(row);
        }
    }
    Ok(json!(out))
}

/// Ladders with the way from the wall to who climbs them.
pub fn ladders(places: &[&Place], city: &City) -> Value {
    let mut out = Vec::new();
    for place in places {
        let stand = &place.stand;
        for ladder in city.definitions.ladders.get(&stand.model).into_iter().flatten() {
            let [a, b] = [ladder.bottom, ladder.top].map(|end| grid::place(stand.at + stand.turn * end));
            let (bottom, top) = if a.y < b.y { (a, b) } else { (b, a) };
            let facing = grid::axes(stand.turn * ladder.facing).normalize_or_zero();
            out.push(json!({ "bottom": metres(bottom), "top": metres(top), "facing": facing.to_array().map(part) }));
        }
    }
    json!(out)
}

/// Parked cars. `vehicles` is the source's `vehicles.ide`.
pub fn cars(city: &City, vehicles: &str) -> Value {
    /// Metres from the ground to a car's place in the source.
    const OVER_GROUND: f32 = 0.63;
    let mut known: HashMap<u32, (String, String)> = HashMap::new();
    for line in vehicles.lines().filter(|line| !line.starts_with('#')) {
        let fields: Vec<&str> = line.split(',').map(str::trim).collect();
        if fields.len() > 3 {
            known.insert(hash(fields[0]), (fields[0].to_lowercase(), fields[2].to_lowercase()));
        }
    }
    let rows = city.cars.iter().map(|car| {
        let (model, class) = known.get(&car.model).cloned().unwrap_or_else(|| (format!("{:08x}", car.model), "unknown".into()));
        // The source's cars look along y, which is -z here: a turn about the upright axis from there.
        let angle = (-car.facing[0]).atan2(car.facing[1]);
        let turn = Quat::from_rotation_y(angle);
        let ground = if class == "boat" { 0.0 } else { OVER_GROUND };
        json!({ "at": metres(grid::place(car.at) - Vec3::Y * ground), "turn": turn.to_array().map(part), "model": model, "kind": class })
    });
    json!(rows.collect::<Vec<_>>())
}

/// The texts of the main table of a `.gxt`, by the hash of their ids.
fn texts(data: &[u8]) -> Result<HashMap<u32, String>> {
    let word = |at: usize| data.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().expect("four bytes")) as usize);
    let find = || {
        let keys = word(20).filter(|_| data.get(12..16) == Some(b"MAIN"))?;
        let key_bytes = word(keys + 4).filter(|_| data.get(keys..keys + 4) == Some(b"TKEY"))?;
        let list = keys + 8;
        let text_start = list + key_bytes + 8;
        let mut texts = HashMap::new();
        for at in (list..list + key_bytes).step_by(8) {
            let start = text_start + word(at)?;
            let letters = data.get(start..)?.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).take_while(|l| *l != 0);
            texts.insert(word(at + 4)? as u32, String::from_utf16_lossy(&letters.collect::<Vec<_>>()));
        }
        Some(texts)
    };
    find().map_or_else(|| fail("the texts cannot be read"), Ok)
}

pub fn zones(list: &str, text_file: &Path) -> Result<Value> {
    let texts = texts(&std::fs::read(text_file)?).map_err(|e| Error(format!("{}: {e}", text_file.display())))?;
    let mut rows = Vec::new();
    for line in list.lines() {
        let fields: Vec<&str> = line.split(',').map(str::trim).collect();
        let numbers: Vec<f32> = fields.iter().skip(2).take(6).filter_map(|v| v.parse().ok()).collect();
        if fields.len() < 10 || numbers.len() < 6 {
            continue;
        }
        let (a, b) = (grid::place(Vec3::from_slice(&numbers)), grid::place(Vec3::from_slice(&numbers[3..])));
        let label = fields[9];
        let name = texts.get(&hash(label)).cloned().unwrap_or_else(|| label.to_string());
        rows.push(json!({ "name": name, "label": label, "low": metres(a.min(b)), "high": metres(a.max(b)) }));
    }
    Ok(json!(rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pool_has_its_height_and_an_outline_that_goes_around() {
        let corner = |x: i32, y: i32| format!("{x}.0 {y}.0 7.5 0 0 1 1");
        let line = [corner(0, 0), corner(10, 0), corner(0, 4), corner(10, 4)].join("   ") + "   5 1.0";
        let found = water(&line);
        assert_eq!(found["pools"][0]["height"], 7.5 + grid::RAISE);
        // 110 m north becomes 110 m to the south of the map's middle, which is along z.
        assert_eq!(found["pools"][0]["outline"], json!([[0.0, 110.0], [10.0, 110.0], [10.0, 106.0], [0.0, 106.0]]));
    }
}
