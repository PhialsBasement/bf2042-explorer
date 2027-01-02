//! What a new map is to be, as its maker writes it down in JSON.
use std::path::Path;

use serde::Deserialize;

use super::teams::{faction_number, GAME_FACTIONS};
use crate::{Error, Result};

/// A map's name has this many letters, like the stock map its tables are from.
/// As many as the rules have places for.
const SECTORS_LIMIT: usize = 10;
const FLAGS_LIMIT: usize = 5;
/// The game counts vehicles for the sectors A to G.
const PUSH_LIMIT: usize = 7;
/// Of a flag, in metres.
const MIN_RADIUS: f32 = 5.0;
const MAX_RADIUS: f32 = 100.0;
const NAME_LENGTH: usize = 8;
const TEAMS: usize = 2;
/// The game's own bases have up to 40.
const PARKS_LIMIT: usize = 40;
/// One for each player of a side on a small map.
const VEHICLES_LIMIT: u32 = 32;
/// Levels of detail that the game has for a soldier.
const BODIES_LIMIT: usize = 5;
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
    /// Whether there is a terrain below everything. The game draws the outlines
    /// of sectors and bases with its heights. Nothing may be below 0 then.
    #[serde(default)]
    pub terrain: bool,
    /// Whether match scripts can run on it. It makes the map larger by all of
    /// Portal's engine.
    #[serde(default)]
    pub scripts: bool,
    /// What the menu shows of it. Without this it is what its stock map has.
    #[serde(default)]
    pub menu: Option<Menu>,
    /// A PNG of the whole world from above, north up, for the minimap and the
    /// large map.
    #[serde(default)]
    pub minimap: Option<String>,
    /// Who fights, in the order of the bases. Without this it
    /// is the US and RU.
    #[serde(default)]
    pub factions: Option<[Faction; TEAMS]>,
    /// One for each team.
    pub bases: Vec<Base>,
    /// A to J, in order. Their zones need a terrain.
    #[serde(default)]
    pub sectors: Vec<Sector>,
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
    /// The second faction attacks, as on the stock map. Sectors
    /// are fought for in order, and each has two bases of its
    /// own in the plan's list: the attackers', then the other.
    Breakthrough0,
}

impl Mode {
    pub fn is_breakthrough(self) -> bool {
        self == Mode::Breakthrough0
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Faction {
    /// In plain letters. The game's number for it is made from
    /// this, so it should not change later.
    pub id: String,
    /// What players see, such as `United States`.
    pub name: String,
    /// The same in a few letters, such as `US`.
    pub short: String,
    /// Its flag, a square SVG file beside the plan with plain
    /// colours.
    pub emblem: String,
    /// A JSON file beside the plan with what its bots and squads
    /// are called. Without this they have American names.
    #[serde(default)]
    pub names: Option<String>,
    /// What its commander says before the round, in up to four
    /// parts. Without this it says nothing then.
    #[serde(default)]
    pub briefing: Vec<Briefing>,
    /// What all its soldiers look like. Without this they are
    /// the game's specialists.
    #[serde(default)]
    pub soldier: Option<Soldier>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Briefing {
    /// A WAV file beside the plan, of 16 bits with one channel
    /// at 48 kHz.
    pub sound: String,
    /// Its subtitles.
    pub text: String,
}

/// Models are `.glb` files beside the plan, about 1.8 m tall.
/// Their bones have the names of the game's, such as `LeftArm`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Soldier {
    /// The whole soldier, one for each level of detail, with the
    /// finest first.
    pub bodies: Vec<String>,
    /// What players see of themselves.
    pub arms: String,
    /// The PNG picture that all of these are drawn with.
    pub picture: String,
    #[serde(default)]
    pub carries: Option<Carried>,
}

/// A thing that is fixed to one bone. Its model stands where it
/// is on the game's soldier at rest.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Carried {
    pub model: String,
    pub bone: String,
}

/// Pictures are PNG files beside the plan.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Menu {
    /// Where the map is, in words.
    pub place: String,
    /// The same on a small map of the world, 128 by 96.
    pub pin: String,
    /// For its tile, 312 by 144.
    pub small: String,
    /// For its page, 1920 by 768.
    pub large: String,
    /// While it loads, 3440 by 1360. The left is best dark, as there is text.
    pub loading: String,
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
    /// The corners of its zone on the map, as x and z.
    #[serde(default)]
    pub zone: Vec<[f32; 2]>,
    #[serde(default)]
    pub vehicles: Vehicles,
    #[serde(default)]
    pub limits: Limits,
}

/// How many vehicles the base's team can have at a time. Without
/// a number it is what the game gives its small maps.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct Limits {
    /// Cars, hovercraft and hoverbikes, all together.
    pub light: Option<u32>,
    /// Aircraft that carry a squad.
    pub air_transport: Option<u32>,
    /// The rest are for Breakthrough alone: armoured cars,
    pub light_armor: Option<u32>,
    /// tanks,
    pub heavy_armor: Option<u32>,
    /// the IFVs and others that carry a squad,
    pub heavy_transport: Option<u32>,
    /// attack helicopters, jets, and robots.
    pub air_combat: Option<u32>,
    pub jets: Option<u32>,
    pub utility: Option<u32>,
}

impl Limits {
    fn conquest(&self) -> [Option<u32>; 2] {
        [self.light, self.air_transport]
    }

    fn breakthrough(&self) -> [Option<u32>; 6] {
        [self.light_armor, self.heavy_armor, self.heavy_transport, self.air_combat, self.jets, self.utility]
    }
}

/// Where vehicles of each sort appear. Those without a place all
/// appear at the base itself.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct Vehicles {
    /// Aircraft appear in flight, so these are in the air.
    pub planes: Vec<Park>,
    pub helicopters: Vec<Park>,
    pub heavy: Vec<Park>,
    pub light: Vec<Park>,
    /// On the sea or on its shore.
    pub amphibious: Vec<Park>,
}

impl Vehicles {
    pub fn all(&self) -> impl Iterator<Item = &Park> {
        [&self.planes, &self.helicopters, &self.heavy, &self.light, &self.amphibious].into_iter().flatten()
    }
}

/// A place for one vehicle.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Park {
    pub at: [f32; 3],
    /// Where it looks, in degrees clockwise from the north. The
    /// north is where z gets smaller.
    pub facing: f32,
}

/// A part of the map that is held by who has its flags.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sector {
    /// The corners of its zone, as x and z.
    pub zone: Vec<[f32; 2]>,
    pub flags: Vec<Flag>,
    /// What players see it called. In Breakthrough alone.
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Flag {
    /// Where its pole stands, on the ground, in metres.
    pub at: [f32; 3],
    /// How near one has to be to take it, in metres.
    #[serde(default = "flag_radius")]
    pub radius: f32,
}

fn flag_radius() -> f32 {
    30.0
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
        let rounds = if self.mode.is_breakthrough() { self.sectors.len().max(1) } else { 1 };
        if self.bases.len() != TEAMS * rounds {
            return Err(Error::new(format!("this map needs {} bases, and has {}", TEAMS * rounds, self.bases.len())));
        }
        self.check_push()?;
        if self.bases.iter().any(|base| base.spawns == 0 || base.spawns > SPAWN_LIMIT) {
            return Err(Error::new(format!("a base has from 1 to {SPAWN_LIMIT} spawns")));
        }
        for base in &self.bases {
            let parks: Vec<&Park> = base.vehicles.all().collect();
            let is_wrong = |park: &&&Park| !park.facing.is_finite() || park.at.iter().any(|metres| !metres.is_finite() || metres.abs() > WORLD_LIMIT);
            if let Some(park) = parks.iter().find(is_wrong) {
                return Err(Error::new(format!("no vehicle can be at {:?}", park.at)));
            }
            if let Some(limit) = base.limits.conquest().into_iter().chain(base.limits.breakthrough()).flatten().find(|limit| *limit > VEHICLES_LIMIT) {
                return Err(Error::new(format!("a team has at most {VEHICLES_LIMIT} vehicles of a class, and this has {limit}")));
            }
            if parks.len() > PARKS_LIMIT {
                return Err(Error::new(format!("a base has at most {PARKS_LIMIT} places for vehicles, and this has {}", parks.len())));
            }
        }
        if self.menu.as_ref().is_some_and(|menu| menu.place.trim().is_empty() || menu.place.contains('\n')) {
            return Err(Error::new("the place has to be one line"));
        }
        if let Some([one, other]) = &self.factions {
            for faction in [one, other] {
                if !is_plain(&faction.id) {
                    return Err(Error::new(format!("{:?} is no id for a faction", faction.id)));
                }
                if [&faction.name, &faction.short].iter().any(|text| text.trim().is_empty() || text.contains('\n')) {
                    return Err(Error::new(format!("{} needs a name and a short one, each of one line", faction.id)));
                }
                if faction.soldier.as_ref().is_some_and(|soldier| soldier.bodies.is_empty() || soldier.bodies.len() > BODIES_LIMIT) {
                    return Err(Error::new(format!("the soldier of {} needs 1 to {BODIES_LIMIT} bodies", faction.id)));
                }
                if GAME_FACTIONS.contains(&faction_number(&faction.id)) {
                    return Err(Error::new(format!("{} is a faction of the game", faction.id)));
                }
            }
            if faction_number(&one.id) == faction_number(&other.id) {
                return Err(Error::new("the two factions need ids of their own"));
            }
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
        self.check_sectors()?;
        let turns = self.objects.iter().flat_map(|object| object.places.iter().map(|place| place.turn));
        if !turns.chain([self.sun.direction, self.sun.height]).all(f32::is_finite) {
            return Err(Error::new("an angle is no number"));
        }
        self.check_areas(&is_plain)
    }

    /// What only one of the modes can have.
    fn check_push(&self) -> Result<()> {
        if !self.mode.is_breakthrough() {
            if self.bases.iter().any(|base| base.limits.breakthrough().iter().any(Option::is_some)) {
                return Err(Error::new("only Breakthrough has limits for these vehicles"));
            }
            return match self.sectors.iter().find_map(|sector| sector.name.as_ref()) {
                Some(name) => Err(Error::new(format!("only sectors of Breakthrough have names, such as {name:?}"))),
                None => Ok(()),
            };
        }
        if self.sectors.is_empty() || self.sectors.len() > PUSH_LIMIT {
            return Err(Error::new(format!("Breakthrough has 1 to {PUSH_LIMIT} sectors, and this has {}", self.sectors.len())));
        }
        if self.factions.is_none() {
            return Err(Error::new("Breakthrough needs factions of its own"));
        }
        let last = self.bases.len() - 1;
        if self.bases.iter().enumerate().any(|(number, base)| base.zone.is_empty() == [0, last].contains(&number)) {
            return Err(Error::new("in Breakthrough the first and the last base have a zone, and no other"));
        }
        if self.sectors.iter().filter_map(|sector| sector.name.as_ref()).any(|name| name.trim().is_empty() || name.contains('\n')) {
            return Err(Error::new("a sector's name has to be one line"));
        }
        Ok(())
    }

    fn check_sectors(&self) -> Result<()> {
        if self.sectors.len() > SECTORS_LIMIT {
            return Err(Error::new(format!("a map has at most {SECTORS_LIMIT} sectors, and this has {}", self.sectors.len())));
        }
        let zones = self.sectors.iter().map(|sector| &sector.zone).chain(self.bases.iter().map(|base| &base.zone).filter(|zone| !zone.is_empty()));
        for zone in zones {
            if zone.len() < 3 || zone.iter().flatten().any(|metres| !metres.is_finite() || metres.abs() > WORLD_LIMIT) {
                return Err(Error::new(format!("{zone:?} is no zone")));
            }
            if !self.terrain {
                return Err(Error::new("zones need a terrain, as the game crashes without one"));
            }
        }
        for sector in &self.sectors {
            if sector.flags.is_empty() || sector.flags.len() > FLAGS_LIMIT {
                return Err(Error::new(format!("a sector has 1 to {FLAGS_LIMIT} flags, and this has {}", sector.flags.len())));
            }
            if let Some(flag) = sector.flags.iter().find(|flag| !(MIN_RADIUS..=MAX_RADIUS).contains(&flag.radius) || flag.at.iter().any(|metres| !metres.is_finite() || metres.abs() > WORLD_LIMIT)) {
                return Err(Error::new(format!("a flag cannot be at {:?} with a radius of {} m", flag.at, flag.radius)));
            }
        }
        Ok(())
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
