//! What stands where: the definitions of models (`.ide`) and the placements (`.wpl`), tied to each other.
use std::collections::HashMap;
use std::path::PathBuf;

use glam::{Quat, Vec3};

use crate::archive::{files_below, Archives};
use crate::error::Result;

const WPL_VERSION: u32 = 3;
const WPL_HEADER: usize = 0x44;
const PLACEMENT: usize = 0x30;
const PARKED_CAR: usize = 56;
/// A definition's use, in the field after its flags; 5 is a garage door, which stays shut.
const SWINGING_DOOR: u32 = 6;
const LADDER: u32 = 14;
const ALL_HOURS: u32 = 0xFF_FFFF;

/// Sections of an `.ide` whose lines each define a model.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Plain,
    Timed,
    Animated,
    TimedAnimated,
    Interior,
    Door,
}

#[derive(Clone, Debug)]
pub struct Definition {
    pub model: String,
    /// Name of its texture file.
    pub textures: String,
    pub kind: Kind,
    /// A bit for each hour that it shows in.
    pub hours: u32,
}

/// A thing of an interior, in the interior's own axes.
struct Part {
    interior: u32,
    model: String,
    at: Vec3,
    turn: Quat,
}

/// A ladder of a model: its ends, and the way from the wall to who climbs it. In the model's axes.
#[derive(Clone, Copy)]
pub struct Ladder {
    pub bottom: Vec3,
    pub top: Vec3,
    pub facing: Vec3,
}

#[derive(Default)]
pub struct Definitions {
    by_hash: HashMap<u32, Definition>,
    parts: Vec<Part>,
    pub ladders: HashMap<String, Vec<Ladder>>,
}

/// A model where it stands, in the source's axes.
#[derive(Clone, Debug)]
pub struct Stand {
    pub model: String,
    pub textures: String,
    pub at: Vec3,
    pub turn: Quat,
}

#[derive(Clone, Debug)]
pub struct Place {
    pub stand: Stand,
    pub kind: Kind,
    pub hours: u32,
    /// What the game shows instead of it from afar.
    pub far: Option<Stand>,
    /// The name of the interior it is in.
    pub interior: Option<String>,
}

pub struct ParkedCar {
    pub at: Vec3,
    /// The way it faces.
    pub facing: [f32; 2],
    pub model: u32,
}

#[derive(Default)]
pub struct City {
    pub places: Vec<Place>,
    pub cars: Vec<ParkedCar>,
    /// Interiors themselves: their model name carries their walls' collision.
    pub interiors: Vec<Stand>,
    pub definitions: Definitions,
    pub problems: Vec<String>,
}

/// The game's hash of a name.
pub fn hash(name: &str) -> u32 {
    let mut hash = 0u32;
    for byte in name.bytes() {
        hash = hash.wrapping_add(byte.to_ascii_lowercase() as u32);
        hash = hash.wrapping_add(hash << 10);
        hash ^= hash >> 6;
    }
    hash = hash.wrapping_add(hash << 3);
    hash ^= hash >> 11;
    hash.wrapping_add(hash << 15)
}

fn number(field: Option<&&str>) -> f32 {
    field.and_then(|text| text.parse().ok()).unwrap_or(0.0)
}

fn vector(fields: &[&str], first: usize) -> Vec3 {
    Vec3::from_array(std::array::from_fn(|axis| number(fields.get(first + axis))))
}

fn quaternion(fields: &[&str], first: usize) -> Quat {
    let values: [f32; 4] = std::array::from_fn(|axis| number(fields.get(first + axis)));
    whole_turn(values)
}

/// A turn of length 1; none for a broken one.
fn whole_turn(values: [f32; 4]) -> Quat {
    let turn = Quat::from_array(values);
    if turn.is_finite() && turn.length_squared() > f32::EPSILON {
        turn.normalize()
    } else {
        Quat::IDENTITY
    }
}

impl Definitions {
    pub fn read(&mut self, text: &str) {
        let mut section = String::new();
        // The interior whose lines these are, and whether they are its rooms, which are not needed.
        let mut interior: Option<(u32, bool)> = None;
        for line in text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#')) {
            let word = line.to_lowercase();
            if word == "end" {
                section.clear();
                interior = None;
                continue;
            }
            if word == "mloend" {
                interior = None;
                continue;
            }
            if word.starts_with("mloroom") || word.starts_with("mloportal") {
                interior = interior.map(|(hash, _)| (hash, true));
                continue;
            }
            if !line.contains(',') {
                section = word;
                continue;
            }
            let fields: Vec<&str> = line.split(',').map(str::trim).collect();
            match (section.as_str(), interior) {
                ("2dfx", _) => self.add_ladder(&fields),
                ("mlo", Some((_, true))) => {}
                ("mlo", Some((hash, false))) => self.add_part(hash, &fields),
                _ => interior = self.add(&section, &fields).map(|hash| (hash, false)),
            }
        }
    }

    /// Gives the hash of an interior that starts here. The first definition of a name counts.
    fn add(&mut self, section: &str, fields: &[&str]) -> Option<u32> {
        let kind = match section {
            "objs" => Kind::Plain,
            "tobj" => Kind::Timed,
            "anim" => Kind::Animated,
            "tanm" => Kind::TimedAnimated,
            "mlo" => Kind::Interior,
            _ => return None,
        };
        let model = fields[0].to_lowercase();
        let hash = hash(&model);
        if kind == Kind::Interior {
            self.by_hash.entry(hash).or_insert(Definition { model, textures: String::new(), kind, hours: ALL_HOURS });
            return Some(hash);
        }
        if fields.len() < 6 {
            return None;
        }
        let is_timed = matches!(kind, Kind::Timed | Kind::TimedAnimated);
        let last = fields.iter().rev().find(|field| !field.is_empty());
        let hours = if is_timed { number(last) as u32 & ALL_HOURS } else { ALL_HOURS };
        let is_door = kind == Kind::Plain && number(fields.get(4)) as u32 == SWINGING_DOOR;
        let kind = if is_door { Kind::Door } else { kind };
        self.by_hash.entry(hash).or_insert(Definition { model, textures: fields[1].to_lowercase(), kind, hours });
        None
    }

    /// Model, place, turn, whether it only stands in for the interior while that is not loaded.
    fn add_part(&mut self, interior: u32, fields: &[&str]) {
        const STANDS_IN: usize = 8;
        if fields.len() <= STANDS_IN || number(fields.get(STANDS_IN)) != 0.0 {
            return;
        }
        self.parts.push(Part { interior, model: fields[0].to_lowercase(), at: vector(fields, 1), turn: quaternion(fields, 4) });
    }

    /// Model, offset, kind of effect, turn, then a ladder's lower and upper end and its facing.
    fn add_ladder(&mut self, fields: &[&str]) {
        const LADDER_FIELDS: usize = 18;
        if fields.len() < LADDER_FIELDS || number(fields.get(4)) as u32 != LADDER {
            return;
        }
        let ladder = Ladder { bottom: vector(fields, 9), top: vector(fields, 12), facing: vector(fields, 15) };
        self.ladders.entry(fields[0].to_lowercase()).or_default().push(ladder);
    }

    pub fn find(&self, hash: u32) -> Option<&Definition> {
        self.by_hash.get(&hash)
    }
}

struct Row {
    at: Vec3,
    turn: Quat,
    model: u32,
    far: i32,
}

struct File {
    name: String,
    rows: Vec<Row>,
    cars: Vec<ParkedCar>,
}

fn read_file(name: String, data: &[u8]) -> Option<File> {
    let word = |at: usize| data.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().expect("four bytes")));
    let float = |at: usize| word(at).map(f32::from_bits).filter(|v| v.is_finite());
    let (count, car_count) = (word(4)? as usize, word(16)? as usize);
    let cars_start = WPL_HEADER.checked_add(count.checked_mul(PLACEMENT)?)?;
    if word(0)? != WPL_VERSION || cars_start.checked_add(car_count.checked_mul(PARKED_CAR)?)? > data.len() {
        return None;
    }
    let mut file = File { name, rows: Vec::with_capacity(count), cars: Vec::with_capacity(car_count) };
    for start in (0..count).map(|i| WPL_HEADER + i * PLACEMENT) {
        let values: Vec<f32> = (0..7).map(|i| float(start + 4 * i)).collect::<Option<_>>()?;
        // A placement's turn is stored the other way round.
        let turn = whole_turn([values[3], values[4], values[5], values[6]]).conjugate();
        file.rows.push(Row { at: Vec3::new(values[0], values[1], values[2]), turn, model: word(start + 0x1C)?, far: word(start + 0x24)? as i32 });
    }
    for start in (0..car_count).map(|i| cars_start + i * PARKED_CAR) {
        let at = Vec3::new(float(start)?, float(start + 4)?, float(start + 8)?);
        file.cars.push(ParkedCar { at, facing: [float(start + 12)?, float(start + 16)?], model: word(start + 24)? });
    }
    Some(file)
}

/// The far forms of `vc_x_stream0.wpl` are in `vc_x.wpl`.
fn main_file(files: &[File], name: &str) -> Option<usize> {
    let area = name.split("_stream").next().unwrap_or(name).trim_end_matches(".wpl");
    files.iter().position(|file| file.name.strip_suffix(".wpl") == Some(area))
}

fn files_of(folders: &[PathBuf], ending: &str) -> Result<Vec<PathBuf>> {
    let found: Vec<Vec<PathBuf>> = folders.iter().map(|folder| files_below(folder, ending)).collect::<Result<_>>()?;
    Ok(found.concat())
}

impl City {
    pub fn read(folders: &[PathBuf], archives: &Archives) -> Result<City> {
        let mut city = City::default();
        for path in files_of(folders, "ide")? {
            city.definitions.read(&String::from_utf8_lossy(&std::fs::read(path)?));
        }
        let mut files = Vec::new();
        for path in files_of(folders, "wpl")? {
            let name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
            files.extend(read_file(name, &std::fs::read(path)?));
        }
        for name in archives.names(".wpl") {
            let data = archives.read(name)?.unwrap_or_default();
            files.extend(read_file(name.to_string(), &data));
        }
        city.tie(&files);
        city.cars = files.into_iter().flat_map(|file| file.cars).collect();
        Ok(city)
    }

    fn tie(&mut self, files: &[File]) {
        let homes: Vec<Option<usize>> = files.iter().map(|file| main_file(files, &file.name)).collect();
        let far_of = |file: usize, row: &Row| Some((homes[file]?, usize::try_from(row.far).ok()?));
        let stand_ins: std::collections::HashSet<(usize, usize)> =
            files.iter().enumerate().flat_map(|(f, file)| file.rows.iter().filter_map(move |row| Some((f, row)))).filter_map(|(f, row)| far_of(f, row)).collect();
        for (f, file) in files.iter().enumerate() {
            for (r, row) in file.rows.iter().enumerate() {
                if stand_ins.contains(&(f, r)) {
                    continue;
                }
                let far = far_of(f, row).and_then(|(home, index)| self.stand(files[home].rows.get(index)?));
                self.add(row, far, &file.name);
            }
        }
    }

    fn stand(&self, row: &Row) -> Option<Stand> {
        let definition = self.definitions.find(row.model)?;
        Some(Stand { model: definition.model.clone(), textures: definition.textures.clone(), at: row.at, turn: row.turn })
    }

    fn add(&mut self, row: &Row, far: Option<Stand>, file: &str) {
        let Some(definition) = self.definitions.find(row.model).cloned() else {
            self.problems.push(format!("no definition of {:08x} in {file}", row.model));
            return;
        };
        let stand = Stand { model: definition.model, textures: definition.textures, at: row.at, turn: row.turn };
        if definition.kind == Kind::Interior {
            self.add_interior(row.model, &stand);
            self.interiors.push(stand);
            return;
        }
        self.places.push(Place { stand, kind: definition.kind, hours: definition.hours, far, interior: None });
    }

    fn add_interior(&mut self, interior: u32, home: &Stand) {
        for part in self.definitions.parts.iter().filter(|part| part.interior == interior) {
            let Some(definition) = self.definitions.find(hash(&part.model)) else {
                self.problems.push(format!("no definition of {} in {}", part.model, home.model));
                continue;
            };
            let stand = Stand {
                model: definition.model.clone(),
                textures: definition.textures.clone(),
                at: home.at + home.turn * part.at,
                turn: (home.turn * part.turn).normalize(),
            };
            self.places.push(Place { stand, kind: definition.kind, hours: definition.hours, far: None, interior: Some(home.model.clone()) });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_door_that_swings_is_told_from_one_that_does_not() {
        let mut definitions = Definitions::default();
        definitions.read("objs\nfront_door, doors, 80, 0, 6, 0,0,0\ngarage, doors, 80, 0, 5, 0,0,0\nend\n");
        let kind = |name: &str| definitions.find(hash(name)).map(|d| d.kind);
        assert_eq!(kind("front_door"), Some(Kind::Door));
        assert_eq!(kind("garage"), Some(Kind::Plain));
    }

    #[test]
    fn a_thing_in_an_interior_turns_with_it() {
        let quarter = std::f32::consts::FRAC_1_SQRT_2;
        let mut city = City::default();
        city.definitions.read(&format!("objs\nlamp, lamps, 80, 0, 0, 0\nend\nmlo\nroom, 0, 1\nlamp, 1, 0, 0, 0, 0, {quarter}, {quarter}, 0, 0\nmloend\nend\n"));
        let quarter_left = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        city.add(&Row { at: Vec3::new(10.0, 0.0, 0.0), turn: quarter_left, model: hash("room"), far: -1 }, None, "test.wpl");
        let lamp = &city.places[0].stand;
        assert!(lamp.at.abs_diff_eq(Vec3::new(10.0, 1.0, 0.0), 1e-5), "one metre along x has become one along y: {}", lamp.at);
        assert!((lamp.turn * Vec3::X).abs_diff_eq(-Vec3::X, 1e-5), "two quarter turns are a half");
    }
}
