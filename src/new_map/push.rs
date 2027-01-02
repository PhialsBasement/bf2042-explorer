//! What Breakthrough has beside the sectors and flags: two
//! bases for each sector, and each side's vehicles in it.
use super::level::find;
use super::plan::{Limits, Plan};
use super::teams::copy_of;
use super::{id_of, is_a, Files, FOLDER, POINTER_SIZE};
use crate::archive::Guid;
use crate::ebx_write::Draft;
use crate::scenery::File;
use crate::{bytes, Error, Result};

type Id = [u8; POINTER_SIZE];

/// The stock map's layers with the bases of each side, the
/// attackers' first, and that with its texts and limits.
const SIDES: [&str; 2] = ["breakthrough0_team1", "breakthrough0_team2"];
const LOGIC: &str = "breakthrough0_schematic";
const BASE: &str = "gmo_hq";
const WIRES_AT: usize = 40;
const WIRE_SIZE: usize = 32;
const WIRE_TO_AT: usize = 20;
/// A switch that the stock map has on some bases alone.
const SPECIAL: u32 = 0xbddd_1aa7;
const STOCK_LIMITS: &str = "gmo_bt_vehiclelimit_ridge";
const TEXT: &str = "CheckedLocalizedStringEntityData";
/// Takes a number for each sector, and gives that of the
/// one that is fought for.
const LIMITS: &str = "gamemodes/shared/logic/gamemodecomponents/gmc_sectorvehiclekitlimitations";

/// Links to zones: a sector's to that of the next one, and
/// the rules' to the first and last base, and the whole.
pub const TO_NEXT_ZONE: Id = [0, 0, 0, 0, 0xe4, 0xc4, 0xa7, 0xea];
pub const RULES_TO_ZONES: [Id; 3] = [[0, 0, 0, 0, 0x58, 0xd0, 0x5a, 0x0f], [0, 0, 0, 0, 0x5b, 0xd0, 0x5a, 0x0f], [0, 0, 0, 0, 0x52, 0xcd, 0x77, 0x0a]];

/// The ends of wires. A sector tells the next one when it
/// is taken, and has a base of each side on until then.
pub const SECTOR_TAKEN: u32 = 0xa9a7_4d8d;
pub const BEFORE: u32 = 0xfbc5_087d;
pub const TURNS_ON: [u32; 2] = [0xe5d5_e566, 0x7f4f_e425];
pub const IS_ON: u32 = 0x0028_a000;
pub const TICKETS: u32 = 0x41ee_38f2;
pub const TEXT_OUT: u32 = 0xd7d6_ce6f;
pub const SECTOR_NAME: u32 = 0xea0a_0bdf;
/// The event of the rules that the next sector is on, and
/// where the limits hear it.
pub const NEXT_SECTOR: [u32; 2] = [0xf3a0_f4ed, 0xb1e6_39c8];
/// What attackers get for a sector, as on the stock map.
pub const TICKETS_GAINED: u32 = 100;

/// On both sides, and on the server alone.
pub const WIRE: u32 = 0x13;
pub const SERVER_WIRE: u32 = 0x12;
pub const EVENT: u32 = 3;

/// A class of vehicles: the input for sector A, the output,
/// where the rules take it for each team, and how many each
/// has when the plan does not say.
pub struct Class {
    first: u32,
    pub out: u32,
    pub rules: [u32; 2],
    usual: [u32; 2],
    own: fn(&Limits) -> Option<u32>,
}

pub const CLASSES: [Class; 8] = [
    Class { first: 0x1610_e1f7, out: 0x6f36_5189, rules: [0x4e74_035a, 0x996f_b079], usual: [3, 1], own: |limits| limits.light },
    Class { first: 0x6081_9221, out: 0x6c39_7a5f, rules: [0x32bf_e493, 0xd6b2_4210], usual: [0, 1], own: |limits| limits.light_armor },
    Class { first: 0x52da_852a, out: 0x6f80_c9d4, rules: [0x4ebe_6e07, 0x99ba_2ba4], usual: [1, 1], own: |limits| limits.heavy_armor },
    Class { first: 0xa0fe_9429, out: 0xc706_1c57, rules: [0x31bf_e23b, 0x9210_6958], usual: [1, 0], own: |limits| limits.heavy_transport },
    Class { first: 0x5db4_a650, out: 0xb772_69ee, rules: [0x0206_a5dd, 0xa832_cbde], usual: [1, 0], own: |limits| limits.air_transport },
    Class { first: 0xadc4_3065, out: 0x8137_a89b, rules: [0x4497_fa48, 0xda36_6eab], usual: [0, 0], own: |limits| limits.air_combat },
    Class { first: 0x7f0d_87db, out: 0x5bcc_0f65, rules: [0x3e43_b329, 0x7902_6d0f], usual: [0, 0], own: |limits| limits.jets },
    Class { first: 0x268a_85c9, out: 0x7865_35f7, rules: [0x28ba_35e4, 0x58f7_56c7], usual: [2, 2], own: |limits| limits.utility },
];
/// The limits' number for each sector ends with its letter,
/// which is the last thing mixed into an input's id.
pub const SECTORS: usize = 7;
const SECTOR_LETTERS: [u8; SECTORS] = *b"ABCDEFG";

impl Class {
    pub fn input(&self, sector: usize) -> u32 {
        self.first ^ u32::from(b'A') ^ u32::from(SECTOR_LETTERS[sector.min(SECTOR_LETTERS.len() - 1)])
    }

    /// `side` is 0 for the attackers.
    pub fn many(&self, side: usize, limits: &Limits) -> u32 {
        (self.own)(limits).unwrap_or(self.usual[side])
    }
}

/// An object of the stock map to make new ones like, and
/// its ids there.
pub struct Like {
    pub file: Draft,
    pub object: usize,
    pub stock: (Guid, Guid),
}

impl Like {
    fn new(mut file: Draft, object: usize, name: &str) -> Result<Like> {
        let id = file.object_guid(object).ok_or_else(|| Error::new(format!("the stock map's {name} has no id")))?;
        let stock = (file.guid(), id);
        // so that no wire takes a copy for the stock map's own
        file.set_guid(id_of(name));
        Ok(Like { file, object, stock })
    }
}

pub struct Push {
    /// The attackers', then the defenders'.
    pub bases: [Like; 2],
    pub limits: Like,
    pub text: Like,
    /// The stock map's file of limits, and ours for it.
    pub replaced: ((Guid, Guid), (Guid, Guid)),
    /// For the mode's bundle.
    pub files: Vec<File>,
    /// The ids of what the sectors are called.
    pub names: Vec<Option<String>>,
}

/// The id of a sector's name. The backend sends players the
/// words for it.
pub fn name_id(map: &str, sector: usize) -> String {
    format!("ID_SECTOR_{}_{}", map.to_ascii_uppercase(), sector + 1)
}

/// `path` is where the map has its own files.
pub fn make(files: &Files, plan: &Plan, path: &str) -> Result<Push> {
    let open = |layer: &str| files.open(&format!("{FOLDER}/{layer}"));
    let placed = |file: &Draft, name: &str| (0..file.len()).find(|&object| files.placed(file, object) == Some(name)).ok_or_else(|| Error::new(format!("the stock map has no {name}")));
    let world = open(plan.mode.file())?;
    let (wires, count) = world.list(world.at(0)? + WIRES_AT)?;
    let base = |side: usize| -> Result<Like> {
        let file = open(SIDES[side])?;
        // what the stock map's settings say to it
        let told = |object: usize| -> Vec<u32> {
            let id = file.object_guid(object).map(|id| (file.guid(), id));
            let to_it = (0..count).map(|row| wires + WIRE_SIZE * row).filter(|&at| world.imported(at + POINTER_SIZE) == id);
            let said = to_it.filter_map(|at| world.read(at, WIRE_SIZE).ok()).filter_map(|wire| Some([bytes::u32_le(wire, WIRE_TO_AT).ok()?, bytes::u32_le(wire, WIRE_TO_AT + 4).ok()?]));
            said.filter(|[_, from]| !TURNS_ON.contains(from)).map(|[to, _]| to).collect()
        };
        // a plain one: some are on from the start, or are special
        let bases = (0..file.len()).filter(|&object| files.placed(&file, object) == Some(BASE)).map(|object| (object, told(object)));
        let plain = bases.filter(|(_, told)| !told.iter().any(|to| [IS_ON, SPECIAL].contains(to)));
        let (object, _) = plain.min_by_key(|(_, told)| told.len()).ok_or_else(|| Error::new("the stock map has no plain base"))?;
        Like::new(file, object, &format!("base of side {side}"))
    };
    let logic = open(LOGIC)?;
    let (limits, text) = (placed(&logic, STOCK_LIMITS)?, find(&logic, TEXT)?);
    let old = logic.imported(logic.field(limits, "Blueprint")?).ok_or_else(|| Error::new("the vehicle limits have no file"))?;
    let (own, moved) = copy_of(files, LIMITS, path)?;
    let new = super::teams::main_of(&moved)?.1;
    if !is_a(&own, 0, "LogicPrefabBlueprint") {
        return Err(Error::new("the game's vehicle limits are not as expected"));
    }
    Ok(Push {
        bases: [base(0)?, base(1)?],
        limits: Like::new(logic.clone(), limits, "vehicle limits")?,
        text: Like::new(logic, text, "sector names")?,
        replaced: (old, new),
        files: vec![File::Ebx(path.to_owned(), own.to_bytes())],
        names: plan.sectors.iter().enumerate().map(|(number, sector)| sector.name.as_ref().map(|_| name_id(&plan.name, number))).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ids that the game's own maps have on their wires.
    #[test]
    fn a_class_has_the_inputs_that_the_game_knows() {
        let known: [(usize, [u32; 7]); 2] = [
            (0, [0x1610_e1f7, 0x1610_e1f4, 0x1610_e1f5, 0x1610_e1f2, 0x1610_e1f3, 0x1610_e1f0, 0x1610_e1f1]),
            (3, [0xa0fe_9429, 0xa0fe_942a, 0xa0fe_942b, 0xa0fe_942c, 0xa0fe_942d, 0xa0fe_942e, 0xa0fe_942f]),
        ];
        for (class, inputs) in known {
            assert_eq!(std::array::from_fn::<_, 7, _>(|sector| CLASSES[class].input(sector)), inputs);
        }
    }
}
