//! The map's own files: its three worlds, one inside the other, as the game's
//! maps have them. The level has the scenery and the sky, the gameplay picks
//! the mode, and the mode has the rules and the bases.
use std::collections::{BTreeMap, HashMap};

use glam::Vec3;

use super::plan::{Base, Plan};
use super::front::{self, Front, Outline};
use super::looks::Minimap;
use super::push::{self, Like, Push};
use super::teams::Teams;
use super::vehicles::Spot;
use super::{sea, terrain};
use super::{id_of, is_a, ordered_ids, Files, FOLDER, LIKE, POINTER_SIZE};
use crate::archive::Guid;
use crate::assemble::{list_at, Assembly, Pick};
use crate::ebx_new::{Class, Kind, Link, List, NewFile, Row};
use crate::ebx_write::Draft;
use crate::boxes::Bounds;
use crate::{Error, Result};

/// The name of the world that picks the mode.
pub const GAMEPLAY: &str = "gameplay";
const BASE: &str = "gmo_hq";
/// The files that the rules are made of, the rules first.
/// In Breakthrough each sector makes its own bases.
const CONQUEST_FILES: [&str; 3] = ["gm_conquest", "teams_team1vsteam2", BASE];
const BREAKTHROUGH_FILES: [&str; 2] = ["gm_breakthrough", "teams_team1vsteam2_mirrored"];
const RULES: [&str; 2] = [CONQUEST_FILES[0], BREAKTHROUGH_FILES[0]];
/// What a level has for all modes, in the same way.
const LEVEL_FILES: [&str; 2] = ["gmc_gamemode_listener", "micasetuplogic"];
/// What a level has of its own for bots and for light that is not baked.
const SYSTEMS: [&str; 2] = [PATHS, "DynamicEnlightenEntityData"];
const PATHS: &str = "PathfindingSystemEntityData";
/// Who it has meshes for, as numbers, and its asset.
const PATH_TYPES_AT: usize = 40;
const PATH_TYPE_SIZE: usize = 4;
const PATH_ASSET_AT: usize = 48;
/// The light that the sky and the ground give to what is in the shade. The game
/// only works it out for a level with a grid of places where it is known, and
/// without one no colour is seen there. This map has a grid without any places,
/// where all gets the light of the open sky.
const LIGHT_LIKE: &str = "mica/game/levels/mp/mp_rural/mp_rural";
const LIGHT_GRID: &str = "GiGridLevelEntityData";
const GRIDS_AT: usize = 40;
const GRID_SIZE: usize = 48;
const GRID_PLACES_AT: usize = 16;
const GRID_MORE_AT: usize = 48;
const GRID_NAMES_AT: usize = 24;
const GRID_NAMES_SIZE: usize = 40;
const SETTING: &str = "GetTweakableEntityData";
/// Beside the level's things, it has these for all of them.
const FOR_ALL: [&str; 3] = ["EffectSystemComponent", "PhysicsCategoryPresetData", "UnlockLevelData"];
const SCENERY: &str = "StaticModelGroupEntityData";
const SKY: &str = "VisualEnvironmentReferenceObjectData";
/// Of a map's main sky. What changes the view for a moment, such as smoke, has
/// a higher one.
const SKY_PRIORITY: i32 = 750;
const SPAWN: &str = "AlternateSpawnEntityData";
const INTERFACE: &str = "InterfaceDescriptorData";
const WORLD: &str = "SubWorldReferenceObjectData";
/// Where an object has its number, whose low 25 bits no other listed object of
/// its file may have.
const NUMBER_AT: usize = 24;
const AREA_NUMBERS: u32 = 0x0150_0000;
const FRONT_NUMBERS: u32 = 0x0160_0000;
/// The part of an object's number that says what sort it is.
const SORT: u32 = 0xfe00_0000;
/// Where a shape has its corners, and how tall it is.
const CORNERS_AT: usize = 32;
const TALL_AT: usize = 56;
/// The stock map's folder as its worlds are named. A new map's takes its place.
const WORLDS: &str = "Season01/Game/Levels/MP_Ridge";
/// Where a file lists its wires, and the size of one.
const WIRES_AT: usize = 40;
const WIRE_SIZE: usize = 32;
const WIRE_TO_AT: usize = 20;
const EVENTS_AT: usize = 64;
const WIRES: [(usize, usize); 3] = [(WIRES_AT, WIRE_SIZE), (LINKS_AT, LINK_SIZE), (EVENTS_AT, WIRE_SIZE)];
const NAME_AT: usize = 24;
const INTERFACE_AT: usize = 32;
const LINKS_AT: usize = 48;
const LINK_SIZE: usize = 24;
const LINK_KIND_AT: usize = 2 * POINTER_SIZE;
const OBJECTS_AT: usize = 72;
const FOR_ALL_AT: usize = 120;
/// From a base to each of its spawn points.
const HAS_SPAWN: [u8; 8] = [0, 0, 0, 0, 0x81, 0x36, 0xa8, 0x92];
const TRANSFORM_AT: usize = 32;
const ROW_SIZE: usize = 16;
const TRANSFORM_SIZE: usize = 4 * ROW_SIZE;
const SPAWN_NUMBER_AT: usize = 96;
/// Of free ones, the game takes one with the highest.
const SPAWN_PRIORITY_AT: usize = 104;
/// What the game's own spawn points have when they have no number.
const NO_NUMBER: f32 = -1.0;
/// From the rules to where the deploy screen is seen from.
const HAS_VIEW: [u8; 8] = [0, 0, 0, 0, 0x83, 0x8c, 0xc2, 0x69];
const VIEW: &str = "WorldLocatorEntityData";
/// The fields of a mode's interface that say where the cameras of the round's
/// scenes are, by their ids.
const SCENE_CAMERAS: [[u8; 4]; 4] = [[0xc6, 0xbd, 0xb9, 0xe9], [0xc7, 0xbd, 0xb9, 0xe9], [0xc8, 0xbd, 0xb9, 0xe9], [0xc9, 0xbd, 0xb9, 0xe9]];
const PUSH_CAMERAS: [[u8; 4]; 4] = [[0xd0, 0x43, 0x91, 0xf7], [0xd4, 0x43, 0x91, 0xf7], [0xd6, 0x43, 0x91, 0xf7], [0xd7, 0x43, 0x91, 0xf7]];
const FIELDS_AT: usize = 24;
const FIELD_SIZE: usize = 56;
const FIELD_VALUE_AT: usize = 24;
const FIELD_ID_AT: usize = 52;
const FIELD_TYPE_AT: usize = 8;
/// What the type of a whole number looks like there.
const WHOLE: [u8; 8] = [0xe7, 0x01, 0x00, 0x80, 0xff, 0xff, 0xff, 0xff];
/// The inputs of the rules for how many vehicles each team can
/// have, by their ids: `VehicleLimit_Team1_Light` and so on.
const LIGHT_LIMITS: [u32; 2] = [0xbe8b_e3ba, 0xe5c0_51f9];
const AIR_LIMITS: [u32; 2] = [0x5cc3_eb82, 0x3217_b6c1];
/// Settings that are plain numbers have ids from here on,
/// by their value. No map of the game's has any of these.
const NUMBERS: u32 = 0x5650_0000;
/// Where a text has the id of its words.
const WORDS_AT: usize = 48;
/// How far the deploy screen is seen from, for each metre to the map's corner.
/// The game's maps have about this too.
const VIEW_DISTANCE: f32 = 1.2;
/// In metres, for small maps.
const NEAREST_VIEW: f32 = 150.0;
/// In metres.
const BETWEEN_SPAWNS: f32 = 4.0;
/// So that nobody starts inside the ground.
const ABOVE: f32 = 0.2;

/// One of the map's own files.
pub struct World {
    /// The last part of its path, in small letters, as the stock map has it.
    pub name: String,
    pub file: Vec<u8>,
}

#[derive(Default)]
pub struct Worlds {
    pub all: Vec<World>,
    /// What became of the objects that were taken over: the file and id that
    /// each had, and has now.
    pub moved: HashMap<(Guid, Guid), (Guid, Guid)>,
    /// The ids of the objects in the level that place its areas,
    /// and of its soldiers.
    pub areas: Vec<(Guid, Guid)>,
    /// The same of the sectors and flags in the world of the
    /// rules.
    pub front: Vec<(Guid, Guid)>,
    /// What the soldiers unlock.
    pub unlocks: Vec<(Guid, Guid)>,
}

impl Worlds {
    /// Put the plan's areas in the level, as it has the gameplay's world.
    fn place_areas(&mut self, plan: &Plan) -> Result<()> {
        let level = &mut self.all[0];
        let mut file = Draft::parse(&level.file)?;
        for (number, area) in plan.areas.iter().enumerate() {
            let id = id_of(&format!("{}/place {}", plan.name, area.name));
            let new = file.copy(world(&file, GAMEPLAY)?, id)?;
            let path = Row { data: vec![0; POINTER_SIZE], links: vec![(0, Link::Text(format!("{WORLDS}/{}", area.name)))] };
            file.put_row(file.field(new, "BundleName")?, &path)?;
            // each object that a world lists has a number of its own
            file.put(file.at(new)? + NUMBER_AT, &(AREA_NUMBERS + number as u32).to_le_bytes())?;
            let row = file.grow(file.at(0)? + OBJECTS_AT, 1, POINTER_SIZE)?;
            file.point(row, file.at(new)?)?;
            self.areas.push((file.guid(), id));
        }
        level.file = file.to_bytes();
        Ok(())
    }

    /// Name the navmeshes of the level, and who they are for.
    /// The game loads all of them with the level.
    pub fn set_paths(&mut self, (asset, object): (Guid, Guid), layers: &[u32]) -> Result<()> {
        let level = &mut self.all[0];
        let mut file = Draft::parse(&level.file)?;
        let system = file.at(find(&file, PATHS)?)?;
        file.keep_rows(system + PATH_TYPES_AT, PATH_TYPE_SIZE, &|file, row| {
            file.read(row, PATH_TYPE_SIZE).is_ok_and(|kind| layers.iter().any(|layer| kind == layer.to_le_bytes()))
        })?;
        file.import(system + PATH_ASSET_AT, asset, object)?;
        level.file = file.to_bytes();
        Ok(())
    }

    pub fn files(&self) -> impl Iterator<Item = &[u8]> {
        self.all.iter().map(|world| world.file.as_slice())
    }
}

/// A link between two objects, by their numbers in a list.
pub(super) struct Linked {
    pub from: usize,
    pub to: usize,
    pub kind: [u8; POINTER_SIZE],
}

/// The objects of `others` that a world of the stock map links one to, each
/// with the kind of its link. Many objects do nothing without theirs.
pub(super) fn linked_to(files: &Files, world: &str, (file, object): (&Draft, usize), others: &Draft) -> Result<Vec<(usize, [u8; POINTER_SIZE])>> {
    let world = files.open(&format!("{FOLDER}/{world}"))?;
    let id = file.object_guid(object).ok_or_else(|| Error::new("an object of the stock map has no id"))?;
    let (start, count) = world.list(world.at(0)? + LINKS_AT)?;
    let mut out = Vec::new();
    for at in (0..count).map(|row| start + LINK_SIZE * row) {
        if world.imported(at) != Some((file.guid(), id)) {
            continue;
        }
        let Some((_, to)) = world.imported(at + POINTER_SIZE).filter(|(to, _)| *to == others.guid()) else { continue };
        let object = (0..others.len()).find(|&object| others.object_guid(object) == Some(to)).ok_or_else(|| Error::new("the stock map links to nothing"))?;
        out.push((object, crate::bytes::array(world.read(at + LINK_KIND_AT, POINTER_SIZE)?, 0)?));
    }
    Ok(out)
}

/// A world that is being made, like `main` of the stock map.
struct Draw<'a> {
    name: String,
    main: &'a Draft,
    placed: Vec<(&'a Draft, usize)>,
    /// Between objects that are placed.
    links: Vec<Linked>,
    for_all: Vec<(&'a Draft, usize)>,
    /// The sectors and flags, in the world of the rules.
    front: Option<&'a Front>,
    /// A spawn point to make new ones like.
    spawn: Option<(&'a Draft, usize)>,
    bases: &'a [Base],
    /// Where the vehicles of each base appear.
    spots: &'a [Vec<Spot>],
    /// What the map's things take up.
    reach: Bounds,
}

/// `scenery` is a level file that has only the scenery of the new one, and
/// `reach` is what the map's things take up.
pub fn write(files: &Files, plan: &Plan, reach: Bounds, scenery: &Draft, sky: (Guid, Guid), terrain: Option<&Draft>, minimap: Option<&Minimap>, front: Option<&Front>, spots: &[Vec<Spot>], teams: Option<&Teams>) -> Result<Worlds> {
    let mode = plan.mode.file();
    let mut out = Worlds::default();

    let for_levels = files.open(&format!("{FOLDER}/default_schematic"))?;
    let environment = find(scenery, SKY)?;
    let old_sky = scenery.imported(scenery.field(environment, "Blueprint")?).ok_or_else(|| Error::new("the sky has no file"))?;
    let mut placed = vec![(scenery, environment), (scenery, world(scenery, GAMEPLAY)?)];
    if !plan.objects.is_empty() {
        placed.insert(0, (scenery, find(scenery, SCENERY)?));
    }
    placed.extend(placing(files, &for_levels, &LEVEL_FILES));
    for system in SYSTEMS {
        placed.push((scenery, find(scenery, system)?));
    }
    let sea = plan.sea.as_ref().map_or(Ok(sea::Sea::default()), |sea| sea::make(files, sea))?;
    let first = placed.len();
    let mut links: Vec<Linked> = sea.links.iter().map(|link| Linked { from: first + link.from, to: first + link.to, kind: link.kind }).collect();
    placed.extend(sea.objects.iter().map(|(file, object)| (file, *object)));
    placed.extend(terrain.map(|file| (file, 0)));
    if let Some(minimap) = minimap {
        let from = placed.len();
        placed.push((&minimap.object.0, minimap.object.1));
        for &(object, kind) in &minimap.boxes.1 {
            links.push(Linked { from, to: placed.len(), kind });
            placed.push((&minimap.boxes.0, object));
        }
    }
    let mut replaced = vec![(old_sky, Some(sky))];
    replaced.extend(minimap.map(|minimap| (minimap.replaced.0, Some(minimap.replaced.1))));
    replaced.extend(teams.map(|teams| (teams.setup.0, Some(teams.setup.1))));
    let light = light_grid(files)?;
    placed.push((&light, find(&light, LIGHT_GRID)?));
    let for_all = (0..scenery.len()).filter(|&object| FOR_ALL.iter().any(|kind| is_a(scenery, object, kind))).map(|object| (scenery, object)).collect();
    let level = Draw { name: LIKE.to_owned(), main: scenery, placed, links, for_all, front: None, spawn: None, bases: &[], spots: &[], reach };
    level.write(files, plan, &replaced, &mut out)?;
    out.place_areas(plan)?;

    let gameplay = files.open(&format!("{FOLDER}/{GAMEPLAY}"))?;
    let logic = files.open(&format!("{FOLDER}/gameplay_global_schematic"))?;
    let mut placed = vec![(&gameplay, world(&gameplay, mode)?)];
    placed.extend((1..logic.len()).map(|object| (&logic, object)));
    Draw { name: GAMEPLAY.to_owned(), main: &gameplay, placed, links: Vec::new(), for_all: Vec::new(), front: None, spawn: None, bases: &[], spots: &[], reach }.write(files, plan, &[], &mut out)?;

    let rules = files.open(&format!("{FOLDER}/{mode}"))?;
    let layers = layers(files, &rules)?;
    let mut placed = Vec::new();
    for layer in &layers {
        let is_base = |object: &usize| files.placed(layer, *object) == Some(BASE);
        // some modes give a team several bases in its layer
        let first_base = (1..layer.len()).find(is_base);
        let names: &[&str] = if plan.mode.is_breakthrough() { &BREAKTHROUGH_FILES } else { &CONQUEST_FILES };
        let own = placing(files, layer, names).into_iter().filter(|(_, object)| !is_base(object) || Some(*object) == first_base);
        placed.extend(own.chain((1..layer.len()).filter(|&object| is_a(layer, object, SETTING)).map(|object| (layer, object))));
    }
    placed.push(linked(&rules, &layers, HAS_VIEW, VIEW)?);
    let spawn = layers.iter().find_map(|layer| Some((layer, find(layer, SPAWN).ok()?)));
    if spawn.is_none() {
        return Err(Error::new("the rules have no spawn points"));
    }
    let limits = front.and_then(|front| front.push.as_ref()).map(|push| push.replaced);
    let replaced: Vec<_> = teams.iter().map(|teams| teams.teams).chain(limits).map(|(old, new)| (old, Some(new))).collect();
    Draw { name: mode.to_owned(), main: &rules, placed, links: Vec::new(), for_all: Vec::new(), front, spawn, bases: &plan.bases, spots, reach }.write(files, plan, &replaced, &mut out)?;
    if let Some(teams) = teams {
        out.moved.extend(teams.moved.iter().copied());
        out.areas.extend(&teams.in_level);
        out.unlocks.extend(&teams.unlocks);
    }
    Ok(out)
}

/// A level of the game's whose only grid of light is its empty one.
fn light_grid(files: &Files) -> Result<Draft> {
    let mut level = files.open(LIGHT_LIKE)?;
    let grid = level.at(find(&level, LIGHT_GRID)?)?;
    let (start, count) = level.list(grid + GRIDS_AT)?;
    let empty = (0..count).find(|row| level.list(start + GRID_SIZE * row + GRID_PLACES_AT).map_or(0, |(_, places)| places) == 0).ok_or_else(|| Error::new("the game's level has no empty grid of light"))?;
    // another object has more about each grid, in the same order
    let more = level.target(grid + GRID_MORE_AT).ok_or_else(|| Error::new("the grid of light lacks its other half"))? + GRID_NAMES_AT;
    for (list, size) in [(grid + GRIDS_AT, GRID_SIZE), (more, GRID_NAMES_SIZE)] {
        let (start, rows) = level.list(list)?;
        if rows != count {
            return Err(Error::new("the two halves of the grids of light do not match"));
        }
        level.keep_rows(list, size, &|_, row| row == start + size * empty)?;
    }
    Ok(level)
}

impl Draw<'_> {
    fn push(&self) -> Option<&Push> {
        self.front.and_then(|front| front.push.as_ref())
    }

    fn write(self, files: &Files, plan: &Plan, replaced: &[((Guid, Guid), Option<(Guid, Guid)>)], out: &mut Worlds) -> Result<()> {
        let main = self.main;
        let mut bases: Vec<usize> = (0..self.placed.len()).filter(|&i| files.placed(self.placed[i].0, self.placed[i].1) == Some(BASE)).map(|i| i + 1).collect();
        if self.push().is_none() && bases.len() != self.bases.len() {
            return Err(Error::new(format!("{} has {} bases, and the plan {}", self.name, bases.len(), self.bases.len())));
        }
        let interface = find(main, INTERFACE)?;
        let all = with_parts(self.placed.iter().chain(&self.for_all).copied().chain([(main, interface)]).collect())?;
        let taken = all.len();
        let first_spawn = 1 + taken;
        let spawns = self.bases.iter().map(|base| base.spawns).sum::<usize>() + self.spots.iter().map(Vec::len).sum::<usize>();
        let front = self.front.zip(self.spawn).map_or(Vec::new(), |(front, spawn)| front.sources(spawn));
        let first_front = first_spawn + spawns;
        if self.push().is_some() {
            bases = (first_front..first_front + self.bases.len()).collect();
        }
        let count = taken + spawns + front.len();
        let sources = all.into_iter().chain(self.spawn.into_iter().cycle().take(spawns)).chain(front);
        let ids = ordered_ids((0..count).map(|i| format!("{}/{}/object {i}", plan.name, self.name)));
        let picks: Vec<Pick> = sources.zip(ids).map(|((from, object), id)| Pick { from, object, guid: Some(id) }).collect();

        let mut file = NewFile::new(main.guid());
        let kind = main.kind(0).ok_or_else(|| Error::new("a world has no type"))?;
        let size = main.size(0)?;
        let class = Class { kind: Kind { name: &kind.name, signature: main.signature(0)? }, size, alignment: kind.alignment };
        file.add(class, main.object_guid(0));
        let mut assembly = Assembly::default();
        assembly.replaced.extend(replaced.iter().copied());
        assembly.add_all(&mut file, 1, &picks)?;
        for pick in &picks[..taken] {
            if let (Some(old), Some(new)) = (pick.from.object_guid(pick.object), pick.guid) {
                out.moved.insert((pick.from.guid(), old), (main.guid(), new));
            }
        }

        let mut links = self.spawn_points(&mut file, &bases, first_spawn);
        let mut wires = Vec::new();
        let (mut events, mut listed) = (Vec::new(), Vec::new());
        // the mode's own settings, by their ids
        let mut numbers: BTreeMap<u32, u32> = BTreeMap::new();
        let rules = || {
            let rules = self.placed.iter().position(|(file, object)| files.placed(file, *object).is_some_and(|name| RULES.contains(&name)));
            Ok::<_, Error>(rules.ok_or_else(|| Error::new("the mode has no rules"))? + 1)
        };
        let settings_at = self.placed.len() + self.for_all.len() + 1;
        if let Some(front) = self.front {
            let rules = rules()?;
            let mut line = Line { front, file: &mut file, next: first_front, links: &mut links, wires: &mut wires, listed: &mut listed };
            let mut said = Vec::new();
            let settings = if let Some(push) = &front.push {
                let of = |stock: &(Guid, Guid)| all_settings_of(main, &assembly, stock);
                let of_bases = [of(&push.bases[0].stock)?, of(&push.bases[1].stock)?];
                let made = line.start_push(push, self.bases, rules, settings_at, &of_bases, &mut numbers)?;
                events.push(made.event[0].clone());
                events.push(made.event[1].clone());
                said = made.texts;
                of(&front.stock_flag)?
            } else {
                settings_of(main, interface, &front.stock_flag)?.into_iter().map(|wire| (settings_at, wire)).collect()
            };
            let sectors = line.place(&bases, rules, &settings)?;
            if front.push.is_some() {
                line.join(&sectors, &bases, settings_at, &said);
                numbers.insert(NUMBERS + push::TICKETS_GAINED, push::TICKETS_GAINED);
            }
            let id = |number: &usize| picks[number - 1].guid.map(|id| (main.guid(), id));
            let is_networked = |number: &&usize| !said.iter().any(|(text, _)| text == *number) && !is_limits(files, picks[**number - 1].from, picks[**number - 1].object);
            out.front.extend(listed.iter().filter(is_networked).filter_map(id));
        }
        if self.push().is_none() {
            for (input, limit) in vehicle_limits(self.bases) {
                numbers.insert(input, limit);
                wires.push(wire_row(settings_at, rules()?, wire(push::WIRE, input, input)));
            }
        }
        if !numbers.is_empty() {
            let fields = main.at(interface)? + FIELDS_AT;
            let Some(Link::Rows(list, mut rows)) = assembly.link_at(main, fields)? else { return Err(Error::new("the mode has no settings")) };
            let like = constant(main, fields, &rows)?;
            rows.extend(numbers.iter().map(|(id, value)| constant_row(&like, *id, *value)));
            file.link(settings_at, FIELDS_AT, Link::Rows(list, rows));
        }
        // the world itself is the first object of its file
        links.extend(self.links.iter().map(|link| linked_row(link.from + 1, link.to + 1, &link.kind)));
        let at = main.at(0)?;
        let reference = |number: usize| Row { data: vec![0; POINTER_SIZE], links: vec![(0, Link::Object(number))] };
        let mut written = vec![INTERFACE_AT, OBJECTS_AT];
        file.link(0, INTERFACE_AT, Link::Object(self.placed.len() + self.for_all.len() + 1));
        for (field, wire_size) in WIRES {
            let mut rows = assembly.wires(main, at + field, wire_size)?;
            if field == LINKS_AT {
                rows.extend(links.iter().cloned());
            }
            if field == WIRES_AT {
                rows.append(&mut wires);
            }
            if field == EVENTS_AT {
                rows.append(&mut events);
            }
            file.link(0, field, Link::Rows(described(main, at + field)?, rows));
            written.push(field);
        }
        // the game makes an entity of each listed object, and crashes on spawn
        // points, which are only linked
        let mut objects = Vec::new();
        for (i, &(from, object)) in self.placed.iter().enumerate() {
            if is_listed(from, object)? || is_a(from, object, terrain::ENTITY) {
                objects.push(reference(i + 1));
            }
        }
        objects.extend(listed.iter().map(|&number| reference(number)));
        file.link(0, OBJECTS_AT, Link::Rows(described(main, at + OBJECTS_AT)?, objects));
        if !self.for_all.is_empty() {
            let for_all = (1..=self.for_all.len()).map(|i| reference(self.placed.len() + i)).collect();
            file.link(0, FOR_ALL_AT, Link::Rows(described(main, at + FOR_ALL_AT)?, for_all));
            written.push(FOR_ALL_AT);
        }
        // the rest is the same for all maps, such as how large the world is
        for field in (NAME_AT..size).step_by(POINTER_SIZE).filter(|field| !written.contains(field)) {
            match assembly.link_at(main, at + field)? {
                Some(link) => file.link(0, field, link),
                None => file.put(0, field, main.read(at + field, POINTER_SIZE)?),
            }
        }
        let mut file = Draft::parse(&file.to_bytes()?)?;
        self.look_down(&mut file)?;
        if let Ok(sky) = find(&file, SKY) {
            let priority = file.field(sky, "Priority")?;
            file.put(priority, &SKY_PRIORITY.to_le_bytes())?;
        }
        out.all.push(World { name: self.name, file: file.to_bytes() });
        Ok(())
    }

    /// Put the deploy screen's view, and the cameras of the round's scenes, above
    /// the map. They look the way the deploy view does on the stock map.
    fn look_down(&self, file: &mut Draft) -> Result<()> {
        let Some(view) = (0..file.len()).find(|&object| is_a(file, object, VIEW)) else { return Ok(()) };
        let view = file.at(view)? + TRANSFORM_AT;
        let middle = (self.reach.low + self.reach.high) / 2.0;
        let reach = ((self.reach.high - self.reach.low) / 2.0).with_y(0.0).length();
        let back: [f32; 4] = bytemuck::pod_read_unaligned(file.read(view + 2 * ROW_SIZE, ROW_SIZE)?);
        let at = middle + Vec3::from_slice(&back) * (VIEW_DISTANCE * reach).max(NEAREST_VIEW);
        file.put(view + 3 * ROW_SIZE, bytemuck::bytes_of(&at.to_array()))?;

        let camera = file.read(view, TRANSFORM_SIZE)?.to_vec();
        let interface = find(file, INTERFACE)?;
        let (start, count) = file.list(file.at(interface)? + FIELDS_AT)?;
        for id in if self.push().is_some() { PUSH_CAMERAS } else { SCENE_CAMERAS } {
            let row = (0..count).map(|row| start + FIELD_SIZE * row).find(|row| file.read(row + FIELD_ID_AT, id.len()).is_ok_and(|known| known == id));
            let value = row.and_then(|row| file.target(row + FIELD_VALUE_AT)).ok_or_else(|| Error::new("the mode has no such camera"))?;
            file.put(value, &camera)?;
        }
        Ok(())
    }

    /// Put the bases and their spawn points in place, and link them.
    fn spawn_points(&self, file: &mut NewFile, bases: &[usize], first: usize) -> Vec<Row> {
        let mut links = Vec::new();
        for ((&number, base), spots) in bases.iter().zip(self.bases).zip(self.spots) {
            file.put(number, TRANSFORM_AT, bytemuck::bytes_of(&transform(Vec3::from(base.at))));
            for at in spawn_places(base) {
                let spawn = first + links.len();
                put_spawn(file, spawn, at);
                links.push(linked_row(number, spawn, &HAS_SPAWN));
            }
            for spot in spots {
                let spawn = first + links.len();
                put_spawn(file, spawn, spot.at);
                let turned = [Vec3::Y.cross(spot.ahead), Vec3::Y, spot.ahead, spot.at].map(|row| row.extend(0.0).to_array());
                file.put(spawn, TRANSFORM_AT, bytemuck::bytes_of(&turned));
                file.put(spawn, SPAWN_PRIORITY_AT, &spot.priority.to_le_bytes());
                links.push(linked_row(number, spawn, &spot.link));
            }
        }
        links
    }
}

/// What the rules take as vehicle limits, for each team.
fn vehicle_limits(bases: &[Base]) -> Vec<(u32, u32)> {
    let teams = bases.iter().zip(LIGHT_LIMITS.into_iter().zip(AIR_LIMITS));
    let all = teams.flat_map(|(base, (light, air))| [(light, base.limits.light), (air, base.limits.air_transport)]);
    all.filter_map(|(input, limit)| Some((input, limit?))).collect()
}

/// A setting of the mode's that is a whole number.
fn constant(main: &Draft, fields: usize, rows: &[Row]) -> Result<Row> {
    let (start, _) = main.list(fields)?;
    let is_whole = |row: &usize| main.read(start + FIELD_SIZE * row + FIELD_TYPE_AT, WHOLE.len()).is_ok_and(|kind| kind == WHOLE);
    (0..rows.len()).find(is_whole).map(|row| rows[row].clone()).ok_or_else(|| Error::new("the mode has no setting that is a number"))
}

fn constant_row(like: &Row, id: u32, value: u32) -> Row {
    let mut row = like.clone();
    row.data[FIELD_ID_AT..][..4].copy_from_slice(&id.to_le_bytes());
    for (at, link) in &mut row.links {
        if let (&mut FIELD_VALUE_AT, Link::Boxed(boxed)) = (at, link) {
            boxed.value = Row { data: value.to_le_bytes().to_vec(), links: Vec::new() };
        }
    }
    row
}

/// What a wire or an event says behind its two ends.
fn wire(flags: u32, to: u32, from: u32) -> Vec<u8> {
    [[0; 2 * POINTER_SIZE].as_slice(), &flags.to_le_bytes(), &to.to_le_bytes(), &from.to_le_bytes(), &[0; 4]].concat()
}

/// All that the stock map's settings say to an object: what
/// they come from in the new file, and the wire's end. What
/// turns it on is left out.
fn all_settings_of(main: &Draft, assembly: &Assembly, object: &(Guid, Guid)) -> Result<Vec<(usize, Vec<u8>)>> {
    let (start, count) = main.list(main.at(0)? + WIRES_AT)?;
    let to_it = (0..count).map(|row| start + WIRE_SIZE * row).filter(|&at| main.imported(at + POINTER_SIZE) == Some(*object));
    let mut out = Vec::new();
    for at in to_it {
        let Some(from) = assembly.end(main, at) else { continue };
        let mut wire = main.read(at, WIRE_SIZE)?.to_vec();
        if wire[WIRE_TO_AT..][..4] == push::IS_ON.to_le_bytes() {
            continue;
        }
        wire[..2 * POINTER_SIZE].fill(0);
        out.push((from, wire));
    }
    Ok(out)
}

/// Whether an object places the game's vehicle limits. They
/// are not networked.
fn is_limits(files: &Files, file: &Draft, object: usize) -> bool {
    files.placed(file, object).is_some_and(|name| name.contains("vehiclelimit"))
}

/// The objects of a layer that place one of these files.
fn placing<'a>(files: &Files, layer: &'a Draft, names: &[&str]) -> Vec<(&'a Draft, usize)> {
    (1..layer.len()).filter(|&object| files.placed(layer, object).is_some_and(|name| names.contains(&name))).map(|object| (layer, object)).collect()
}

/// The object that puts another world inside of this one.
fn world(file: &Draft, name: &str) -> Result<usize> {
    let is_it = |&object: &usize| {
        let path = file.field(object, "BundleName").ok().and_then(|at| file.text(file.target(at)?).ok());
        is_a(file, object, WORLD) && path.is_some_and(|path| path.rsplit('/').next().is_some_and(|last| last.eq_ignore_ascii_case(name)))
    };
    (0..file.len()).find(is_it).ok_or_else(|| Error::new(format!("there is no world {name}")))
}

/// All layers with things for the rules, those of the first team first.
fn layers(files: &Files, rules: &Draft) -> Result<Vec<Draft>> {
    let mut paths: Vec<&str> = rules.needs().filter_map(|(file, _)| files.path(file)).filter(|path| path.starts_with(FOLDER)).collect();
    paths.sort();
    paths.dedup();
    let layers = paths.into_iter().map(|path| files.open(path)).collect::<Result<Vec<_>>>()?;
    Ok(layers.into_iter().filter(|layer| is_a(layer, 0, "LayerData")).collect())
}

/// Whether a file has an object in its list of those that become entities.
fn is_listed(file: &Draft, object: usize) -> Result<bool> {
    let list = file.at(0)? + OBJECTS_AT;
    if file.target(list).is_none() {
        return Ok(false);
    }
    let (start, count) = file.list(list)?;
    let place = file.at(object)?;
    Ok((0..count).any(|row| file.target(start + POINTER_SIZE * row) == Some(place)))
}

/// What the rules are linked to in this way.
fn linked<'a>(rules: &Draft, layers: &'a [Draft], link: [u8; 8], kind: &str) -> Result<(&'a Draft, usize)> {
    let (start, count) = rules.list(rules.at(0)? + LINKS_AT)?;
    for at in (0..count).map(|row| start + LINK_SIZE * row) {
        if rules.read(at + 2 * POINTER_SIZE, link.len())? != link {
            continue;
        }
        let Some((file, id)) = rules.imported(at + POINTER_SIZE) else { continue };
        let Some(layer) = layers.iter().find(|layer| layer.guid() == file) else { continue };
        if let Some(object) = (1..layer.len()).find(|&object| layer.object_guid(object) == Some(id) && is_a(layer, object, kind)) {
            return Ok((layer, object));
        }
    }
    Err(Error::new(format!("the rules have no {kind}")))
}

pub(super) fn find(file: &Draft, kind: &str) -> Result<usize> {
    (0..file.len()).find(|&object| is_a(file, object, kind)).ok_or_else(|| Error::new(format!("there is no {kind}")))
}

/// These objects, then all that they are made of, each once.
fn with_parts(objects: Vec<(&Draft, usize)>) -> Result<Vec<(&Draft, usize)>> {
    let mut out = objects.clone();
    for (file, object) in objects {
        for part in Assembly::parts(file, object)? {
            if !out.iter().any(|known| std::ptr::eq(known.0, file) && known.1 == part) {
                out.push((file, part));
            }
        }
    }
    Ok(out)
}

/// What the rules of a world say to one of its objects, as the ends of wires from
/// the interface.
fn settings_of(main: &Draft, interface: usize, object: &(Guid, Guid)) -> Result<Vec<Vec<u8>>> {
    let from = main.at(interface)?;
    let (start, count) = main.list(main.at(0)? + WIRES_AT)?;
    let wires = (0..count).map(|row| start + WIRE_SIZE * row);
    wires.filter(|&at| main.target(at) == Some(from) && main.imported(at + POINTER_SIZE) == Some(*object)).map(|at| {
        let mut wire = main.read(at, WIRE_SIZE)?.to_vec();
        wire[..2 * POINTER_SIZE].fill(0);
        Ok(wire)
    }).collect()
}

/// Puts sectors and flags in a world. Numbers are those of its objects.
struct Line<'a> {
    front: &'a Front,
    file: &'a mut NewFile,
    next: usize,
    links: &'a mut Vec<Row>,
    wires: &'a mut Vec<Row>,
    /// Those that become entities.
    listed: &'a mut Vec<usize>,
}

/// What the start of a push has made, for later.
struct Started {
    event: [Row; 2],
    /// Each text's number, and that of its sector.
    texts: Vec<(usize, usize)>,
}

impl Line<'_> {
    /// An object at a place that is set elsewhere, or nowhere.
    fn plain(&mut self, like: &Like) -> Result<usize> {
        let number = self.take();
        let sort = crate::bytes::u32_le(like.file.read(like.file.at(like.object)? + NUMBER_AT, 4)?, 0)? & SORT;
        self.file.put(number, NUMBER_AT, &(sort | (FRONT_NUMBERS + self.listed.len() as u32)).to_le_bytes());
        self.listed.push(number);
        Ok(number)
    }

    /// The bases, vehicle limits and names of a push, which are
    /// the first in `Front::sources`.
    fn start_push(&mut self, push: &Push, bases: &[Base], rules: usize, settings_at: usize, of_bases: &[Vec<(usize, Vec<u8>)>; 2], numbers: &mut BTreeMap<u32, u32>) -> Result<Started> {
        for number in 0..bases.len() {
            let side = number % 2;
            let base = self.plain(&push.bases[side])?;
            self.wires.extend(of_bases[side].iter().map(|(from, wire)| wire_row(*from, base, wire.clone())));
        }
        let mut event = Vec::new();
        for side in 0..2 {
            let limits = self.plain(&push.limits)?;
            for class in &push::CLASSES {
                for sector in 0..push::SECTORS {
                    // none is fought for behind the last one
                    let many = bases.get(2 * sector + side).map_or(0, |base| class.many(side, &base.limits));
                    numbers.insert(NUMBERS + many, many);
                    self.wires.push(wire_row(settings_at, limits, wire(push::WIRE, class.input(sector), NUMBERS + many)));
                }
                self.wires.push(wire_row(limits, rules, wire(push::WIRE, class.rules[side], class.out)));
            }
            let [from, to] = push::NEXT_SECTOR;
            event.push(wire_row(rules, limits, wire(push::EVENT, to, from)));
        }
        let mut texts = Vec::new();
        for (sector, name) in push.names.iter().enumerate() {
            let Some(name) = name else { continue };
            let text = self.plain(&push.text)?;
            self.file.link(text, WORDS_AT, Link::Text(name.clone()));
            texts.push((text, sector));
        }
        let event = <[Row; 2]>::try_from(event).map_err(|_| Error::new("a push has two sides"))?;
        Ok(Started { event, texts })
    }

    /// Have the sectors of a push follow each other. `sectors`
    /// is each one's number, and that of its zone.
    fn join(&mut self, sectors: &[(usize, usize)], bases: &[usize], settings_at: usize, texts: &[(usize, usize)]) {
        for (pair, (sector, _)) in bases.chunks(2).zip(sectors) {
            for (base, on) in pair.iter().zip(push::TURNS_ON) {
                self.wires.push(wire_row(*sector, *base, wire(push::WIRE, push::IS_ON, on)));
            }
            self.wires.push(wire_row(settings_at, *sector, wire(push::SERVER_WIRE, push::TICKETS, NUMBERS + push::TICKETS_GAINED)));
        }
        for (one, next) in sectors.iter().zip(sectors.iter().skip(1)) {
            self.wires.push(wire_row(one.0, next.0, wire(push::WIRE, push::BEFORE, push::SECTOR_TAKEN)));
            self.links.push(linked_row(one.0, next.1, &push::TO_NEXT_ZONE));
        }
        for (text, sector) in texts {
            self.wires.push(wire_row(*text, sectors[*sector].0, wire(push::SERVER_WIRE, push::SECTOR_NAME, push::TEXT_OUT)));
        }
    }

    /// The rest, in the order of `Front::sources`. Returns the
    /// number of each sector and its zone. `settings` is what
    /// flags are told, and by which object.
    fn place(&mut self, bases: &[usize], rules: usize, settings: &[(usize, Vec<u8>)]) -> Result<Vec<(usize, usize)>> {
        let front = self.front;
        let mut out = Vec::new();
        for (place, sector) in front.sectors.iter().enumerate() {
            let number = self.object(front.sector, sector.at)?;
            let zone = self.shape(&sector.zone)?;
            out.push((number, zone));
            self.links.push(linked_row(number, zone, &front::SECTOR_TO_ZONE));
            self.wires.push(wire_row(number, rules, front::sector_wire(place)));
            for (place, flag) in sector.flags.iter().enumerate() {
                let pole = self.object(front.flag, flag.at)?;
                let area = self.shape(&flag.place)?;
                self.links.push(linked_row(pole, area, &front::TO_PLACE));
                self.wires.push(wire_row(pole, number, front::flag_wire(place)));
                self.wires.extend(settings.iter().map(|(from, setting)| wire_row(*from, pole, setting.clone())));
                for at in &flag.spawns {
                    let spawn = self.take();
                    put_spawn(self.file, spawn, *at + Vec3::Y * ABOVE);
                    self.links.extend(front::TO_SPAWNS.iter().map(|kind| linked_row(pole, spawn, kind)));
                }
            }
        }
        let to_rules = push::RULES_TO_ZONES.map(|kind| (rules, kind));
        let to_bases: Vec<_> = bases.iter().map(|&base| (base, front::BASE_TO_ZONE)).collect();
        let owners = if front.push.is_some() { &to_rules[..] } else { &to_bases };
        for ((owner, kind), zone) in owners.iter().zip(&front.base_zones) {
            let Some(zone) = zone else { continue };
            let zone = self.shape(zone)?;
            self.links.push(linked_row(*owner, zone, kind));
        }
        Ok(out)
    }

    fn take(&mut self) -> usize {
        self.next += 1;
        self.next - 1
    }

    fn object(&mut self, like: usize, at: Vec3) -> Result<usize> {
        let number = self.take();
        let sort = crate::bytes::u32_le(self.front.file.read(self.front.file.at(like)? + NUMBER_AT, 4)?, 0)? & SORT;
        self.file.put(number, NUMBER_AT, &(sort | (FRONT_NUMBERS + self.listed.len() as u32)).to_le_bytes());
        self.file.put(number, TRANSFORM_AT, bytemuck::bytes_of(&transform(at)));
        self.listed.push(number);
        Ok(number)
    }

    fn shape(&mut self, outline: &Outline) -> Result<usize> {
        let number = self.take();
        let like = self.front.file.at(self.front.shape)?;
        let corner = |at: &Vec3| Row { data: bytemuck::bytes_of(&at.extend(0.0).to_array()).to_vec(), links: Vec::new() };
        let rows = outline.corners.iter().map(corner).collect();
        self.file.link(number, CORNERS_AT, Link::Rows(described(&self.front.file, like + CORNERS_AT)?, rows));
        self.file.put(number, TALL_AT, &outline.tall.to_le_bytes());
        Ok(number)
    }
}

fn wire_row(from: usize, to: usize, data: Vec<u8>) -> Row {
    Row { data, links: vec![(0, Link::Object(from)), (POINTER_SIZE, Link::Object(to))] }
}

fn put_spawn(file: &mut NewFile, spawn: usize, at: Vec3) {
    file.put(spawn, TRANSFORM_AT, bytemuck::bytes_of(&transform(at)));
    file.put(spawn, SPAWN_NUMBER_AT, &NO_NUMBER.to_le_bytes());
}

/// The row of a world that links two of its objects.
fn linked_row(from: usize, to: usize, kind: &[u8; POINTER_SIZE]) -> Row {
    Row { data: [[0; LINK_KIND_AT].as_slice(), kind].concat(), links: vec![(0, Link::Object(from)), (POINTER_SIZE, Link::Object(to))] }
}

fn described(file: &Draft, field: usize) -> Result<List> {
    let (list, _) = list_at(file, file.list(field)?.0)?.ok_or_else(|| Error::new("a world's list is empty"))?;
    Ok(list)
}

fn transform(at: Vec3) -> [[f32; 4]; 4] {
    [Vec3::X, Vec3::Y, Vec3::Z, at].map(|row| row.extend(0.0).to_array())
}

/// Rows of spawn points around the middle of a base.
fn spawn_places(base: &Base) -> Vec<Vec3> {
    let across = (base.spawns as f32).sqrt().ceil() as usize;
    let deep = base.spawns.div_ceil(across);
    let step = |i: usize, count: usize| (i as f32 - (count - 1) as f32 / 2.0) * BETWEEN_SPAWNS;
    (0..base.spawns).map(|i| Vec3::from(base.at) + Vec3::new(step(i % across, across), ABOVE, step(i / across, deep))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spawn_points_are_apart_and_around_the_middle_of_their_base() {
        let middle = Vec3::new(10.0, 50.0, -20.0);
        for spawns in [1, 5, 16] {
            let places = spawn_places(&Base { at: middle.to_array(), spawns, zone: Vec::new(), vehicles: Default::default(), limits: Default::default() });
            assert_eq!(places.len(), spawns);
            for (i, a) in places.iter().enumerate() {
                assert!(places[i + 1..].iter().all(|b| a.distance(*b) >= BETWEEN_SPAWNS), "{spawns} spawns");
                assert!(a.distance(middle) < BETWEEN_SPAWNS * spawns as f32, "{spawns} spawns");
            }
        }
    }
}
