//! What a solid is made of, which decides how steps and hits sound and look.
//!
//! The game packs it into one number: flags, the surface's number in the
//! level's material grid, and a property such as how hard it is to destroy.
use crate::{Error, Result};

/// The game takes its default material where this flag is missing.
const IS_SET: u32 = 0x80;
const NUMBER_SHIFT: u32 = 8;

/// Nothing special, as on most parts of the game's own levels.
pub const PLAIN: u32 = IS_SET;

const fn made_of(number: u32) -> u32 {
    number << NUMBER_SHIFT | IS_SET
}

const METAL: u32 = made_of(2);
const CONCRETE: u32 = made_of(4);
const GLASS: u32 = made_of(5);
const WOOD: u32 = made_of(8);
const STONE: u32 = made_of(9);
const CLOTH: u32 = made_of(10);
const GRASS: u32 = made_of(11);
const ASPHALT: u32 = made_of(12);
const WATER: u32 = made_of(13);
const MUD: u32 = made_of(14);
const PAPER: u32 = made_of(37);
const DIRT: u32 = made_of(43);
const GRAVEL: u32 = made_of(68);
const BARK: u32 = made_of(75);
const RUBBER: u32 = made_of(131);
const LEAVES: u32 = made_of(142);
const TILES: u32 = made_of(156);
const PLASTIC: u32 = made_of(160);

/// Words in a surface's name and what they mean. The first one found counts,
/// so that `fibreglass` is not taken for glass. Exposure's grid has no sand
/// or brick: dirt and concrete are the nearest.
const WORDS: [(&str, u32); 63] = [
    ("puddle", WATER),
    ("water", WATER),
    ("grass", GRASS),
    ("gravel", GRAVEL),
    ("sand", DIRT),
    ("dirt", DIRT),
    ("mud", MUD),
    ("bark", BARK),
    ("trunk", BARK),
    ("bush", LEAVES),
    ("leaves", LEAVES),
    ("flower", LEAVES),
    ("twig", LEAVES),
    ("foliage", LEAVES),
    ("treadplate", METAL),
    ("wood", WOOD),
    ("sleeper", WOOD),
    ("laminate", WOOD),
    ("polished_court", WOOD),
    ("plastic", PLASTIC),
    ("fibreglass", PLASTIC),
    ("tarpaulin", PLASTIC),
    ("linoleum", PLASTIC),
    ("glass", GLASS),
    ("perspex", GLASS),
    ("skylight", GLASS),
    ("screen", GLASS),
    ("window", GLASS),
    ("metal", METAL),
    ("steel", METAL),
    ("iron", METAL),
    ("aircon", METAL),
    ("billboard", METAL),
    ("electricity", METAL),
    ("lead_roof", METAL),
    ("roller_door", METAL),
    ("rail_", METAL),
    ("cloth", CLOTH),
    ("carpet", CLOTH),
    ("rug", CLOTH),
    ("felt", CLOTH),
    ("mattress", CLOTH),
    ("pillow", CLOTH),
    ("rubber", RUBBER),
    ("paper", PAPER),
    ("cardboard", PAPER),
    ("tile", TILES),
    ("ceramic", TILES),
    ("rock", STONE),
    ("stone", STONE),
    ("marble", STONE),
    ("breeze_block", STONE),
    ("cobble", STONE),
    ("asphalt", ASPHALT),
    ("tarmac", ASPHALT),
    ("pothole", ASPHALT),
    ("road", ASPHALT),
    ("concrete", CONCRETE),
    ("brick", CONCRETE),
    ("plaster", CONCRETE),
    ("paving", CONCRETE),
    ("strip", CONCRETE),
    ("clay_court", CONCRETE),
];
/// Names that say nothing of what the surface is made of.
const UNSAID: [&str; 3] = ["default", "void", "nofriction"];

/// The game's number for a surface, from a name such as `METAL_GRILL`.
pub fn surface_kind(name: &str) -> Result<u32> {
    let name = name.to_lowercase();
    if let Some((_, kind)) = WORDS.iter().find(|(word, _)| name.contains(word)) {
        return Ok(*kind);
    }
    if UNSAID.iter().any(|word| name.contains(word)) {
        return Ok(PLAIN);
    }
    Err(Error::new(format!("no surface of the game is known for {name}")))
}

/// All surfaces that a name can stand for, by their numbers in the grid.
pub fn grid_numbers() -> impl Iterator<Item = u32> {
    WORDS.iter().map(|(_, kind)| kind >> NUMBER_SHIFT)
}
