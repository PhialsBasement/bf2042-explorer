//! The sectors of a map with their flags, and the zones of its bases.
use std::f32::consts::TAU;

use glam::{Vec2, Vec3};

use super::level::find;
use super::plan::{Base, Plan};
use super::{id_of, Files, FOLDER, POINTER_SIZE};
use crate::archive::Guid;
use crate::ebx_write::Draft;
use crate::{Error, Result};

const FLAG: &str = "gmo_conquest_objective_capture";
const SECTOR: &str = "gmo_conquest_sector";
const SHAPE: &str = "VolumeVectorShapeData";
/// Of a flag's place: how far below and above its pole it reaches, in metres.
const BELOW: f32 = 15.0;
const TALL: f32 = 65.0;
const CORNERS: usize = 16;
/// Zones are higher than all flags, in metres, as those of the game.
const ABOVE: f32 = 130.0;

type Id = [u8; POINTER_SIZE];
/// The kinds of links: from a flag to its place and to each team's spawn points,
/// and from a sector and a base to their zones.
pub const TO_PLACE: Id = [0, 0, 0, 0, 0xf6, 0xeb, 0xa9, 0x3c];
pub const TO_SPAWNS: [Id; 2] = [[0, 0, 0, 0, 0x31, 0xf8, 0x42, 0xf3], [0, 0, 0, 0, 0x72, 0x61, 0x0f, 0xf7]];
pub const SECTOR_TO_ZONE: Id = [0, 0, 0, 0, 0xfa, 0x87, 0x9e, 0xa0];
pub const BASE_TO_ZONE: Id = [0, 0, 0, 0, 0x6b, 0xc6, 0x45, 0xb5];

/// The ends of wires: the rules know a sector by one of ten, and a sector its
/// flag by one of five.
const SECTOR_PLACES: [[u8; 4]; 10] = [
    [0x8c, 0xe2, 0xb0, 0xb0], [0x8f, 0xe2, 0xb0, 0xb0], [0x8e, 0xe2, 0xb0, 0xb0], [0x89, 0xe2, 0xb0, 0xb0], [0x88, 0xe2, 0xb0, 0xb0],
    [0x8b, 0xe2, 0xb0, 0xb0], [0x8a, 0xe2, 0xb0, 0xb0], [0x85, 0xe2, 0xb0, 0xb0], [0x84, 0xe2, 0xb0, 0xb0], [0xac, 0xe2, 0xb0, 0xb0],
];
const FLAG_PLACES: [[u8; 4]; 5] = [[0x33, 0x4e, 0xa0, 0x6f], [0x30, 0x4e, 0xa0, 0x6f], [0x31, 0x4e, 0xa0, 0x6f], [0x36, 0x4e, 0xa0, 0x6f], [0x37, 0x4e, 0xa0, 0x6f]];
const FROM_SECTOR: [u8; 4] = [0x8d, 0x4d, 0xa7, 0xa9];
const FROM_FLAG: [u8; 4] = [0x4a, 0xcc, 0x2d, 0xbf];
const WIRE_FLAGS: [u8; 4] = [0x13, 0, 0, 0];

/// What a wire says behind its two ends.
pub fn sector_wire(sector: usize) -> Vec<u8> {
    [[0; 2 * POINTER_SIZE].as_slice(), &WIRE_FLAGS, &SECTOR_PLACES[sector], &FROM_SECTOR, &[0; 4]].concat()
}

pub fn flag_wire(flag: usize) -> Vec<u8> {
    [[0; 2 * POINTER_SIZE].as_slice(), &WIRE_FLAGS, &FLAG_PLACES[flag], &FROM_FLAG, &[0; 4]].concat()
}

/// The corners of a shape, and how tall it is. 0 is as tall as the world.
pub struct Outline {
    pub corners: Vec<Vec3>,
    pub tall: f32,
}

pub struct PlacedFlag {
    pub at: Vec3,
    pub place: Outline,
    pub spawns: Vec<Vec3>,
}

pub struct PlacedSector {
    pub at: Vec3,
    pub zone: Outline,
    pub flags: Vec<PlacedFlag>,
}

/// All that the plan says, and the stock map's objects to make them like.
pub struct Front {
    pub sectors: Vec<PlacedSector>,
    /// One for each base that has any.
    pub base_zones: Vec<Option<Outline>>,
    pub file: Draft,
    /// What the stock map calls its flag, as its rules wire some settings to it.
    pub stock_flag: (Guid, Guid),
    pub flag: usize,
    pub sector: usize,
    pub shape: usize,
}

fn zone(corners: &[[f32; 2]], height: f32) -> Outline {
    Outline { corners: corners.iter().map(|[x, z]| Vec3::new(*x, height, *z)).collect(), tall: 0.0 }
}

fn circle(middle: Vec3, radius: f32) -> Outline {
    let corner = |number: usize| {
        let side = Vec2::from_angle(TAU * number as f32 / CORNERS as f32) * radius;
        middle + Vec3::new(side.x, -BELOW, side.y)
    };
    Outline { corners: (0..CORNERS).map(corner).collect(), tall: TALL }
}

impl Front {
    /// What each new object is made like, in the order that `Draw` gives them
    /// their places.
    pub fn sources<'a>(&'a self, spawn: (&'a Draft, usize)) -> Vec<(&'a Draft, usize)> {
        let mut out = Vec::new();
        for sector in &self.sectors {
            out.extend([(&self.file, self.sector), (&self.file, self.shape)]);
            for flag in &sector.flags {
                out.extend([(&self.file, self.flag), (&self.file, self.shape)]);
                out.extend(std::iter::repeat_n(spawn, flag.spawns.len()));
            }
        }
        out.extend(self.base_zones.iter().flatten().map(|_| (&self.file, self.shape)));
        out
    }
}

/// `spawns` finds where soldiers can appear around a flag.
pub fn make(files: &Files, plan: &Plan, spawns: &dyn Fn(Vec3) -> Vec<Vec3>) -> Result<Front> {
    let flags = plan.sectors.iter().flat_map(|sector| &sector.flags);
    let height = flags.map(|flag| flag.at[1]).chain(plan.bases.iter().map(|base| base.at[1])).fold(f32::MIN, f32::max) + ABOVE;
    let mut sectors = Vec::new();
    for (number, sector) in plan.sectors.iter().enumerate() {
        let mut flags = Vec::new();
        for flag in &sector.flags {
            let at = Vec3::from(flag.at);
            let spawns = spawns(at);
            if spawns.is_empty() {
                let letter = char::from(b'A' + number as u8);
                return Err(Error::new(format!("nobody can stand around flag {letter}{} at {at}", flags.len() + 1)));
            }
            flags.push(PlacedFlag { at, place: circle(at, flag.radius), spawns });
        }
        let middle = flags.iter().map(|flag| flag.at).sum::<Vec3>() / flags.len() as f32;
        sectors.push(PlacedSector { at: middle, zone: zone(&sector.zone, height), flags });
    }
    let mut file = files.open(&format!("{FOLDER}/conquestsmall0_global"))?;
    let placing = |name: &str| (0..file.len()).find(|&object| files.placed(&file, object) == Some(name)).ok_or_else(|| Error::new(format!("the stock map has no {name}")));
    let (flag, sector, shape) = (placing(FLAG)?, placing(SECTOR)?, find(&file, SHAPE)?);
    let stock_flag = (file.guid(), file.object_guid(flag).ok_or_else(|| Error::new("the stock flag has no id"))?);
    // so that no wire of the stock map takes a copy for its own object
    file.set_guid(id_of("sectors and flags"));
    let of_base = |base: &Base| (!base.zone.is_empty()).then(|| zone(&base.zone, height));
    Ok(Front { sectors, base_zones: plan.bases.iter().map(of_base).collect(), stock_flag, flag, sector, shape, file })
}
