//! What a new map is to be, as its maker writes it down in JSON.
use std::path::Path;

use serde::Deserialize;

use crate::{Error, Result};

/// A map's name has this many letters, like the stock map its tables are from.
const NAME_LENGTH: usize = 8;
const TEAMS: usize = 2;
/// The game keeps levels inside this, in metres from the middle.
const WORLD_LIMIT: f32 = 2048.0;
/// The game's own largest part of a map has 935 objects.
const AREA_LIMIT: usize = 1000;
/// Each part of a map with collision takes one of 40 places that the game has.
const AREAS_LIMIT: usize = 30;
const SPAWN_LIMIT: usize = 64;
/// How far a turn's length may be off 1, squared.
const TURN_SLACK: f32 = 0.01;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    /// The mod that the map is saved as.
    pub mod_name: String,
    /// What the map is called by the game, such as `MP_Empty`.
    pub name: String,
    /// What players see.
    pub title: String,
    #[serde(default)]
    pub mode: Mode,
    #[serde(default)]
    pub sun: Sun,
    /// A scan of a whole sky, a `.hdr` file beside the plan. The sun in it should
    /// be as high as the plan's.
    #[serde(default)]
    pub sky: Option<String>,
    /// None for a map without one.
    #[serde(default)]
    pub sea: Option<Sea>,
    /// One for each team.
    pub bases: Vec<Base>,
    #[serde(default)]
    pub objects: Vec<Object>,
    /// Parts of a large map, each of which the game loads by itself.
    #[serde(default)]
    pub areas: Vec<Area>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Area {
    pub name: String,
    pub objects: Vec<Thing>,
    /// What stops soldiers and bullets, and belongs to no one object.
    pub ground: Vec<Ground>,
}

/// A converted object, with its surfaces and collision in files of their own.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Thing {
    pub name: String,
    pub shape: Shape,
    /// None when nothing touches it.
    pub solid: Option<String>,
    pub places: Vec<Stand>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ground {
    pub solid: String,
    pub at: [f32; 3],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stand {
    pub at: [f32; 3],
    /// Its whole turn, as x, y, z and w.
    pub turn: [f32; 4],
}

#[derive(Deserialize, Clone, Copy, Default, PartialEq, Debug)]
pub enum Mode {
    #[default]
    ConquestSmall0,
    Conquest0,
}

/// Flat, and as wide as the world.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sea {
    /// How high it is, in metres.
    pub level: f32,
    /// Where there is none, for rooms below it: the lowest x and z, and the
    /// highest. Land has to be all around, as the water ends there.
    #[serde(default)]
    pub dry: Option<[f32; 4]>,
}

impl Sea {
    fn check(&self) -> Result<()> {
        if !self.level.is_finite() || self.level.abs() > WORLD_LIMIT {
            return Err(Error::new("the sea cannot be that high"));
        }
        let Some(dry) = self.dry else { return Ok(()) };
        let [west, south, east, north] = dry;
        let is_inside = dry.iter().all(|metres| metres.is_finite() && metres.abs() < WORLD_LIMIT);
        if !is_inside || west >= east || south >= north {
            return Err(Error::new(format!("{dry:?} is no place without sea")));
        }
        Ok(())
    }
}

/// Where the sun is, in degrees.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sun {
    pub direction: f32,
    pub height: f32,
}

impl Default for Sun {
    fn default() -> Sun {
        Sun { direction: 40.0, height: 50.0 }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Base {
    /// The middle of its spawn points, on the ground, in metres.
    pub at: [f32; 3],
    #[serde(default = "spawns")]
    pub spawns: usize,
}

fn spawns() -> usize {
    16
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Object {
    pub name: String,
    pub shape: Shape,
    /// How tall a model is made, in metres. Without it, it is as in its file.
    #[serde(default)]
    pub height: Option<f32>,
    /// A picture for its surface; a plain grid when there is none.
    #[serde(default)]
    pub picture: Option<String>,
    pub places: Vec<PlaceAt>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
pub enum Shape {
    /// Its width, height and depth in metres. It stands on its place.
    Box([f32; 3]),
    /// A binary glTF file. It stands on its lowest point.
    Model(String),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaceAt {
    pub at: [f32; 3],
    /// Degrees around its upright axis.
    #[serde(default)]
    pub turn: f32,
}

impl Plan {
    pub fn open(path: &Path) -> Result<Plan> {
        let text = std::fs::read_to_string(path)?;
        let plan: Plan = serde_json::from_str(&text).map_err(|e| Error::new(format!("{}: {e}", path.display())))?;
        plan.check()?;
        Ok(plan)
    }

    /// Say what is wrong with a plan, before anything is made from it.
    pub fn check(&self) -> Result<()> {
        let is_plain = |text: &str| !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !is_plain(&self.name) || self.name.len() != NAME_LENGTH || !self.name.starts_with("MP_") {
            return Err(Error::new(format!("the name {:?} has to be MP_ and {} letters", self.name, NAME_LENGTH - 3)));
        }
        if !is_plain(&self.mod_name) || self.mod_name.starts_with('_') {
            return Err(Error::new(format!("{:?} is no name for a mod", self.mod_name)));
        }
        if self.title.trim().is_empty() || self.title.contains('\n') {
            return Err(Error::new("the title has to be one line"));
        }
        if self.bases.len() != TEAMS {
            return Err(Error::new(format!("a map needs {TEAMS} bases, and this has {}", self.bases.len())));
        }
        if self.bases.iter().any(|base| base.spawns == 0 || base.spawns > SPAWN_LIMIT) {
            return Err(Error::new(format!("a base has from 1 to {SPAWN_LIMIT} spawns")));
        }
        if let Some(sea) = &self.sea {
            sea.check()?;
        }
        if self.objects.is_empty() && self.areas.is_empty() {
            return Err(Error::new("a map needs an object to stand on"));
        }
        for object in &self.objects {
            if !is_plain(&object.name) || self.objects.iter().filter(|other| other.name.eq_ignore_ascii_case(&object.name)).count() > 1 {
                return Err(Error::new(format!("each object needs a plain name of its own, unlike {:?}", object.name)));
            }
            if object.places.is_empty() {
                return Err(Error::new(format!("{} stands nowhere", object.name)));
            }
            if object.height.is_some_and(|metres| !metres.is_finite() || metres <= 0.0 || metres > WORLD_LIMIT) {
                return Err(Error::new(format!("{} cannot be that tall", object.name)));
            }
            if let Shape::Box(size) = &object.shape {
                if size.iter().any(|metres| !metres.is_finite() || *metres <= 0.0 || *metres > 2.0 * WORLD_LIMIT) {
                    return Err(Error::new(format!("{} has no size that a box can have", object.name)));
                }
            }
        }
        let places = self.bases.iter().map(|base| base.at).chain(self.objects.iter().flat_map(|object| object.places.iter().map(|place| place.at)));
        for at in places {
            if at.iter().any(|metres| !metres.is_finite() || metres.abs() > WORLD_LIMIT) {
                return Err(Error::new(format!("{at:?} is outside of the world, which is {WORLD_LIMIT} m to each side")));
            }
        }
        let turns = self.objects.iter().flat_map(|object| object.places.iter().map(|place| place.turn));
        if !turns.chain([self.sun.direction, self.sun.height]).all(f32::is_finite) {
            return Err(Error::new("an angle is no number"));
        }
        self.check_areas(&is_plain)
    }

    fn check_areas(&self, is_plain: &dyn Fn(&str) -> bool) -> Result<()> {
        if self.areas.len() > AREAS_LIMIT {
            return Err(Error::new(format!("a map has at most {AREAS_LIMIT} areas, and this has {}", self.areas.len())));
        }
        for area in &self.areas {
            let is_double = self.areas.iter().filter(|other| other.name.eq_ignore_ascii_case(&area.name)).count() > 1;
            if !is_plain(&area.name) || is_double {
                return Err(Error::new(format!("each area needs a plain name of its own, unlike {:?}", area.name)));
            }
            area.check(is_plain).map_err(|e| Error::new(format!("{}: {e}", area.name)))?;
        }
        Ok(())
    }
}

impl Area {
    fn check(&self, is_plain: &dyn Fn(&str) -> bool) -> Result<()> {
        if self.objects.is_empty() || self.objects.len() > AREA_LIMIT {
            return Err(Error::new(format!("an area has 1 to {AREA_LIMIT} objects, and this has {}", self.objects.len())));
        }
        if let Some(thing) = self.objects.iter().find(|thing| !is_plain(&thing.name) || thing.places.is_empty()) {
            return Err(Error::new(format!("{:?} has no plain name, or stands nowhere", thing.name)));
        }
        let stands = self.objects.iter().flat_map(|thing| &thing.places);
        let places = stands.clone().map(|stand| stand.at).chain(self.ground.iter().map(|ground| ground.at));
        for at in places {
            if at.iter().any(|metres| !metres.is_finite() || metres.abs() > WORLD_LIMIT) {
                return Err(Error::new(format!("{at:?} is outside of the world, which is {WORLD_LIMIT} m to each side")));
            }
        }
        let is_turn = |turn: &[f32; 4]| (turn.iter().map(|part| part * part).sum::<f32>() - 1.0).abs() < TURN_SLACK;
        match stands.map(|stand| stand.turn).find(|turn| !is_turn(turn)) {
            Some(turn) => Err(Error::new(format!("{turn:?} is no turn"))),
            None => Ok(()),
        }
    }
}
