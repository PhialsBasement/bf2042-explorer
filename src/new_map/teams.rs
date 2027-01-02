//! Two factions of the map's own, in place of the US and RU.
//!
//! The teams of a mode are placed by a small file of the game,
//! which names one file for each team. The map gets copies of
//! these, so the game's own factions stay as they are.
use std::collections::HashSet;
use std::path::Path;

use super::plan::{Faction, Plan};
use super::briefing::{self, Spoken};
use super::names;
use super::soldiers::{self, Soldier};
use super::{id_of, inside, is_a, Files, POINTER_SIZE};
use crate::archive::Guid;
use crate::bundle_list::Resource;
use crate::ebx_new::{Link, List, Row};
use crate::ebx_write::Draft;
use crate::menu::text_hash;
use crate::scenery::{resource_id, File};
use crate::{bytes, emblem, Error, Result};

/// In the second the other side is team 1, and attacks.
const TEAMS: [&str; 2] = ["game/teams/teams_team1vsteam2", "game/teams/teams_team1vsteam2_mirrored"];
const TEAM: [&str; 2] = ["game/teams/bfteamdata_team1", "game/teams/bfteamdata_team2"];
/// Tells the match whether it is one of 2042 or of Portal,
/// by whether both teams are the US and RU.
const SETUP: &str = "gamemodes/shared/logic/micasetuplogic";
const EMBLEM: &str = "common/ui/assets/images/misc/flags_us";
const EMBLEM_KIND: u32 = 0x8998_3f10;
const GUID_SIZE: usize = 16;
const NAME_AT: usize = 24;

/// Where a placed team has all files it may have, and its own.
const CHOICES_AT: usize = 56;
const CHOICE_AT: usize = 64;
const PLACED_TEAM: &str = "BFTeamEntityData";

/// Where a team's file has its parts.
const FACTION_AT: usize = 64;
const LONG_NAME_AT: usize = 88;
const SHORT_NAME_AT: usize = 96;
const EMBLEM_AT: usize = 176;
const PLAYER_KITS_AT: usize = 56;
const BOT_KITS_AT: usize = 184;
/// Where a text has the hash of its id.
const HASH_AT: usize = 24;
const RESOURCE_AT: usize = 32;

/// The menu's list of factions, and where a row has its parts.
pub(crate) const MENU_LIST: &str = "/uifactiondescriptionmetadata";
const MENU_ROW: &str = "UIFactionDescription";
const MENU_ROWS_AT: usize = 40;
const MENU_NUMBER_AT: usize = 24;
const MENU_NAME_AT: usize = 32;
const MENU_LONG_AT: usize = 40;
const MENU_EMBLEM_AT: usize = 48;
const MENU_SHORT_AT: usize = 56;
const MENU_FACTION_AT: usize = 64;
/// Mixed into the numbers of all rows.
const MENU_MARK: u32 = 0x4fa9_8db0;
pub(super) const US: u32 = 0x2cee_ce9c;
pub(super) const RU: u32 = 0xafd2_90c7;

const CALL_INS: &str = "common/gameplay/callin/configs/";
const CALL_IN_ROWS_AT: usize = 40;
/// What goes by faction too, and where it has its rows.
const VEHICLE_LISTS: [(&str, usize); 2] = [("KitLimitationGroup", 48), ("VeniceVehicleCustomizationCollectionAsset", 40)];
const SIDE_ROW_SIZE: usize = 16;

const WIRES_AT: usize = 40;
const WIRE_SIZE: usize = 32;
/// The wire that says "not the US and RU, so Portal".
const PORTAL_WIRE: [&str; 2] = ["NotOperationEntityData", "OrOperationEntityData"];

/// All factions that the game's program names, its engine's
/// five at the end.
pub const GAME_FACTIONS: [u32; 26] = [
    0xafd2_f6af, 0xafd2_f267, 0x98b8_cead, 0xafd2_ef43, 0x2cee_ce9c, 0x7c2c_aa93, 0xafd2_e126, 0xafd2_90c7,
    0xbe51_3c0b, 0xbe51_3232, 0xdf9f_5b16, 0x93f3_f100, 0x93f3_fdd3, 0xa453_b3e4, 0xa453_af37, 0xc893_8440,
    0xdb04_394e, 0xdb04_0f19, 0xc3d7_12aa, 0xc3d7_12a9, 0xdefd_e5a8,
    0, 0xfc23_7b5b, 0x8092_f2a9, 0x8093_06b6, 0x920e_a44c,
];

/// A file of the game's, and the map's own in its place.
pub type Replaced = ((Guid, Guid), (Guid, Guid));

pub struct Teams {
    /// For the world with the rules.
    pub teams: Replaced,
    /// For the level.
    pub setup: Replaced,
    /// What the lists of networked objects know.
    pub moved: Vec<Replaced>,
    /// For the mode's bundle. What they need is in it, and is
    /// not loaded yet when the level is.
    pub files: Vec<File>,
    /// For the mode's bundle too, and for the menu's, as the
    /// loading screen shows them before there is a map.
    pub emblems: Vec<File>,
    /// For the level's.
    pub level_files: Vec<File>,
    pub soldiers: Vec<Soldier>,
    /// Files of the game's that are other ones in this map, by
    /// their paths: the specialists, who can wear our soldiers,
    /// and the lists of vehicles.
    pub changed: Vec<(String, Vec<u8>)>,
    /// What is new in the level's lists of networked objects, and
    /// of unlocks.
    pub in_level: Vec<(Guid, Guid)>,
    pub unlocks: Vec<(Guid, Guid)>,
    /// What the commanders say.
    pub spoken: Spoken,
    /// What bots and squads are called, by the faction.
    pub names: names::All,
    /// Ids and words, which the backend sends to players.
    pub texts: Vec<(String, String)>,
}

/// The game's number for a faction, made from its name.
pub fn faction_number(name: &str) -> u32 {
    let start: u32 = 5381;
    let text = format!("BFFactionId_{name}");
    text.bytes().fold(start, |hash, byte| hash.wrapping_mul(33) ^ u32::from(byte))
}

fn long_id(faction: &str) -> String {
    format!("ID_LOBBY_{}_ARMY", faction.to_ascii_uppercase())
}

fn short_id(faction: &str) -> String {
    format!("ID_GAMEMODE_TEAM_{}", faction.to_ascii_uppercase())
}

/// Where a faction has its emblem, in the folder of its teams.
fn emblem_path(folder: &str, faction: &str) -> String {
    format!("{folder}/{}_emblem", faction.to_lowercase())
}

fn object_id(path: &str, object: usize) -> Guid {
    id_of(&format!("{path}/object {object}"))
}

/// Add a row for a faction to the menu's list, which has only
/// the US and RU. It is found by the faction's number.
/// `folder` is that of the map's teams.
pub fn add_to_menu(file: &mut Draft, folder: &str, faction: &str) -> Result<bool> {
    let path = emblem_path(folder, faction);
    let id = |part: &str| id_of(&format!("{path}/menu {part}"));
    // another map may have brought it already
    let number = faction_number(faction).to_le_bytes();
    if (0..file.len()).any(|object| is_a(file, object, MENU_ROW) && file.at(object).and_then(|at| file.read(at + MENU_FACTION_AT, 4)).is_ok_and(|known| known == number)) {
        return Ok(false);
    }
    let lost = || Error::new("the menu's list of factions is not as expected");
    let find_row = |file: &Draft| {
        let us = US.to_le_bytes();
        let is_us = |&object: &usize| is_a(file, object, MENU_ROW) && file.at(object).and_then(|at| file.read(at + MENU_FACTION_AT, 4)).is_ok_and(|number| number == us);
        (0..file.len()).find(is_us)
    };
    for (at, text) in [(MENU_LONG_AT, long_id(faction)), (MENU_SHORT_AT, short_id(faction))] {
        // each copy may move the stock row
        let stock = file.target(file.at(find_row(file).ok_or_else(lost)?)? + at).ok_or_else(lost)?;
        let stock = (0..file.len()).find(|&object| file.at(object).ok() == Some(stock)).ok_or_else(lost)?;
        let new = file.copy(stock, id(&text))?;
        file.put(file.at(new)? + HASH_AT, &text_hash(&text).to_le_bytes())?;
    }
    let row = file.copy(find_row(file).ok_or_else(lost)?, id("row"))?;
    for (at, text) in [(MENU_LONG_AT, long_id(faction)), (MENU_SHORT_AT, short_id(faction))] {
        let text = file.number_of(&id(&text)).ok_or_else(lost)?;
        file.point(file.at(row)? + at, file.at(text)?)?;
    }
    file.import(file.at(row)? + MENU_EMBLEM_AT, id_of(&path), object_id(&path, 0))?;
    file.put(file.at(row)? + MENU_FACTION_AT, &faction_number(faction).to_le_bytes())?;
    file.put_row(file.at(row)? + MENU_NAME_AT, &text_row(faction))?;
    let listed = file.grow(file.at(0)? + MENU_ROWS_AT, 1, POINTER_SIZE)?;
    file.point(listed, file.at(row)?)?;
    // last, as the new list goes behind all the others
    let field = file.at(row)? + MENU_NUMBER_AT;
    let (numbers, _) = file.list(field)?;
    let (_, about) = file.list_description(numbers).ok_or_else(lost)?;
    let list = List { hash: bytes::u32_le(&about, 0)?, flags: u16::from_le_bytes([about[4], about[5]]), kind: None, inside: None, alignment: size_of::<u32>() };
    file.new_list(field, &list, &[Row { data: (faction_number(faction) ^ MENU_MARK).to_le_bytes().to_vec(), links: Vec::new() }])?;
    Ok(true)
}

pub(super) fn text_row(text: &str) -> Row {
    Row { data: vec![0; POINTER_SIZE], links: vec![(0, Link::Text(text.to_owned()))] }
}

/// A file of the game's as one of our own, with new ids for
/// all in it that others can see. They stay in order.
pub(super) fn copy_of(files: &Files, stock: &str, path: &str) -> Result<(Draft, Vec<Replaced>)> {
    let mut file = files.open(stock)?;
    let old: Vec<Guid> = (0..file.len()).map_while(|object| file.object_guid(object)).collect();
    let mut new: Vec<Guid> = (0..old.len()).map(|object| object_id(path, object)).collect();
    if let Some((_, others)) = new.split_first_mut() {
        others.sort();
    }
    let (from, to) = (file.guid(), id_of(path));
    for (object, id) in new.iter().enumerate() {
        file.put(file.at(object)? - GUID_SIZE, id)?;
    }
    file.set_guid(to);
    file.put_row(file.at(0)? + NAME_AT, &text_row(path))?;
    Ok((file, old.into_iter().zip(new).map(|(old, new)| ((from, old), (to, new))).collect()))
}

pub(super) fn main_of(moved: &[Replaced]) -> Result<Replaced> {
    moved.first().copied().ok_or_else(|| Error::new("a file has no main object"))
}

fn emblem(files: &Files, drawing: &[u8], path: &str, out: &mut Vec<File>) -> Result<(Guid, Guid)> {
    let (mut picture, moved) = copy_of(files, EMBLEM, path)?;
    let id = resource_id(path);
    picture.put(picture.at(0)? + RESOURCE_AT, &id.to_le_bytes())?;
    out.push(File::Ebx(path.to_owned(), picture.to_bytes()));
    out.push(File::Resource(path.to_owned(), Resource { kind: EMBLEM_KIND, id, meta: [0; 16] }, emblem::from_svg(drawing)?));
    Ok(main_of(&moved)?.1)
}

/// The file of a team, with its faction, names and emblem.
fn team(files: &Files, stock: &str, faction: &Faction, picture: (Guid, Guid), path: &str) -> Result<(Draft, (Guid, Guid))> {
    let (mut file, moved) = copy_of(files, stock, path)?;
    for (at, id) in [(LONG_NAME_AT, long_id(&faction.id)), (SHORT_NAME_AT, short_id(&faction.id))] {
        let old = file.target(file.at(0)? + at).ok_or_else(|| Error::new("a team has no name"))?;
        let old = text_hash(&file.text(old)?).to_le_bytes();
        file.put_row(file.at(0)? + at, &text_row(&id))?;
        // the same id is there as a number too
        let (start, size) = (file.at(0)?, file.size(0)?);
        let hashed = (start..start + size).step_by(POINTER_SIZE).filter_map(|at| file.target(at));
        let hashed: Vec<usize> = hashed.map(|text| text + HASH_AT).filter(|&at| file.read(at, old.len()).is_ok_and(|hash| hash == old)).collect();
        let [at] = hashed[..] else {
            return Err(Error::new(format!("{stock} has its name {} times, not once", hashed.len())));
        };
        file.put(at, &text_hash(&id).to_le_bytes())?;
    }
    let start = file.at(0)?;
    file.put(start + FACTION_AT, &faction_number(&faction.id).to_le_bytes())?;
    file.import(start + EMBLEM_AT, picture.0, picture.1)?;
    Ok((file, main_of(&moved)?.1))
}

/// New kits, with the ids that lists of networked objects need.
#[derive(Default)]
struct Kits {
    files: Vec<File>,
    ids: Vec<(Guid, Guid)>,
}

/// Give the bots of a team the soldier of its own.
fn dress(files: &Files, team: &mut Draft, soldier: &Soldier, path: &str) -> Result<Kits> {
    let (start, count) = team.list(team.at(0)? + BOT_KITS_AT)?;
    let mut out = Kits::default();
    for number in 0..count {
        let at = start + POINTER_SIZE * number;
        let (stock, _) = team.imported(at).ok_or_else(|| Error::new("a team has no kit where it should"))?;
        let (file, id) = soldiers::kit(files, &stock, &format!("{path}_{number}"), soldier)?;
        team.import(at, id.0, id.1)?;
        out.files.push(file);
        out.ids.push(id);
    }
    Ok(out)
}

/// Give our sides the rows of the US and RU in a list that goes
/// by faction. Each row is a list of things and their faction.
fn take_over(file: &mut Draft, field: usize, factions: &[Faction]) -> Result<()> {
    let (start, count) = file.list(file.at(0)? + field)?;
    for (faction, number) in factions.iter().zip([US, RU]) {
        let mut rows = (0..count).map(|row| start + SIDE_ROW_SIZE * row + POINTER_SIZE);
        let row = rows.find(|&at| file.read(at, 4).is_ok_and(|known| known == number.to_le_bytes()));
        file.put(row.ok_or_else(|| Error::new("no row for one of the game's sides"))?, &faction_number(&faction.id).to_le_bytes())?;
    }
    Ok(())
}

/// Which vehicles each side has, and how many of a kind. The
/// game takes none for a faction that has no row in these. They
/// keep their names, and change in this map alone.
fn vehicles(files: &Files, factions: &[Faction], has: &HashSet<String>) -> Result<Vec<(String, Vec<u8>)>> {
    let entries = files.store.index.entries.iter().filter(|entry| has.contains(&entry.path));
    let lists = entries.filter_map(|entry| {
        let (_, field) = VEHICLE_LISTS.iter().find(|(class, _)| files.store.class(entry) == *class)?;
        Some((entry.path.clone(), *field))
    });
    let mut out = Vec::new();
    for (path, field) in lists {
        let mut file = files.open(&path)?;
        // one is for vehicles that belong to nobody
        let (start, count) = file.list(file.at(0)? + field)?;
        let is_sides = |row: usize| file.read(start + SIDE_ROW_SIZE * row + POINTER_SIZE, 4).is_ok_and(|side| [US, RU].iter().any(|number| side == number.to_le_bytes()));
        if !(0..count).any(is_sides) {
            continue;
        }
        take_over(&mut file, field, factions).map_err(|e| Error::new(format!("{path}: {e}")))?;
        out.push((path, file.to_bytes()));
    }
    Ok(out)
}

/// What squads can call in, such as vehicles. The game's lists
/// have rows for the US and RU, which ours take over.
fn call_ins(files: &Files, factions: &[Faction], teams: &mut Draft, path: &str) -> Result<Vec<File>> {
    let mut lists: Vec<(Guid, Guid)> = teams.needs().copied().filter(|(file, _)| files.path(file).is_some_and(|path| path.starts_with(CALL_INS))).collect();
    lists.sort();
    lists.dedup();
    let mut out = Vec::new();
    for old in lists {
        let stock = files.path(&old.0).unwrap_or_default();
        let name = format!("{path}/{}", stock.rsplit('/').next().unwrap_or(stock));
        let (mut file, moved) = copy_of(files, stock, &name)?;
        take_over(&mut file, CALL_IN_ROWS_AT, factions).map_err(|e| Error::new(format!("{stock}: {e}")))?;
        let new = main_of(&moved)?.1;
        for at in teams.references() {
            if teams.imported(at) == Some(old) {
                teams.import(at, new.0, new.1)?;
            }
        }
        out.push(File::Ebx(name, file.to_bytes()));
    }
    Ok(out)
}

/// Without the wire that takes any other faction for Portal.
fn setup(files: &Files, path: &str) -> Result<(Draft, Vec<Replaced>)> {
    let (mut file, moved) = copy_of(files, SETUP, path)?;
    let wires = file.at(0)? + WIRES_AT;
    let (_, before) = file.list(wires)?;
    file.keep_rows(wires, WIRE_SIZE, &|file, row| {
        let is_end = |at: usize, kind: &str| (0..file.len()).any(|object| is_a(file, object, kind) && file.at(object).ok() == file.target(at));
        !(is_end(row, PORTAL_WIRE[0]) && is_end(row + POINTER_SIZE, PORTAL_WIRE[1]))
    })?;
    if file.list(wires)?.1 + 1 != before {
        return Err(Error::new("the game sets a match up in another way than expected"));
    }
    Ok((file, moved))
}

/// `path` is the folder of the new files in the game.
/// `has` is the names of all that a match has loaded.
pub(super) fn make(files: &Files, plan: &Plan, folder: &Path, path: &str, has: &HashSet<String>) -> Result<Option<Teams>> {
    let Some(factions) = &plan.factions else { return Ok(None) };
    let (mut out, mut emblems) = (Vec::new(), Vec::new());
    let mut ours = Vec::new();
    let mut texts = Vec::new();
    let mut names = names::All::new();
    let (mut in_level, mut unlocks) = (Vec::new(), Vec::new());
    let (mut soldiers, mut bot_kits, mut kits) = (Vec::new(), Vec::new(), None);
    for (faction, stock) in factions.iter().zip(TEAM) {
        let name = format!("{path}/{}", faction.id.to_lowercase());
        let drawing = std::fs::read(inside(folder, &faction.emblem)?).map_err(|e| Error::new(format!("{}: {e}", faction.emblem)))?;
        let picture = emblem(files, &drawing, &emblem_path(path, &faction.id), &mut emblems).map_err(|e| Error::new(format!("{}: {e}", faction.emblem)))?;
        let (mut file, id) = team(files, stock, faction, picture, &name)?;
        if let Some(like) = &faction.soldier {
            let own = path.replace("/teams", "/soldiers");
            let soldier = soldiers::make(files, like, folder, &own, &faction.id.to_lowercase(), ours.len(), has)?;
            // players keep the game's kits, as menus know those
            // alone, and wear our soldiers
            let bots = dress(files, &mut file, &soldier, &format!("{name}_bot"))?;
            kits = Some(file.clone());
            in_level.extend(soldier.networked.iter().copied().chain(bots.ids));
            unlocks.extend(&soldier.unlocks);
            bot_kits.extend(bots.files);
            soldiers.push(soldier);
        }
        out.push(File::Ebx(name, file.to_bytes()));
        ours.push(id);
        texts.extend([(long_id(&faction.id), faction.name.trim().to_owned()), (short_id(&faction.id),faction.short.trim().to_owned())]);
        if let Some(file) = &faction.names {
            let own = names::load(folder, file)?;
            texts.extend(own.texts(&faction.id));
            names.insert(faction.id.clone(), own);
        }
    }

    let name = format!("{path}/teams");
    let is_swapped = plan.mode.is_breakthrough();
    let (mut teams, mut moved) = copy_of(files, TEAMS[usize::from(is_swapped)], &name)?;
    let placed: Vec<usize> = (0..teams.len()).filter(|&object| is_a(&teams, object, PLACED_TEAM)).collect();
    if placed.len() != ours.len() {
        return Err(Error::new(format!("the game places {} teams", placed.len())));
    }
    for object in placed {
        let at = teams.at(object)?;
        let old = teams.imported(at + CHOICE_AT).and_then(|(file, _)| files.path(&file));
        let number = TEAM.iter().position(|team| old == Some(team)).ok_or_else(|| Error::new("the game places an unknown team"))?;
        teams.import(at + CHOICE_AT, ours[number].0, ours[number].1)?;
        // the match looks for its factions here, and takes
        // the team's own when they are not among these
        let (start, count) = teams.list(at + CHOICES_AT)?;
        if count < ours.len() {
            return Err(Error::new("a team has too few files to choose from"));
        }
        let last = start + POINTER_SIZE * ours.len();
        teams.keep_rows(at + CHOICES_AT, POINTER_SIZE, &|_, row| row < last)?;
        for (row, id) in ours.iter().enumerate() {
            teams.import(start + POINTER_SIZE * row, id.0, id.1)?;
        }
    }
    out.extend(call_ins(files, factions, &mut teams, path)?);
    let main = main_of(&moved)?;
    out.push(File::Ebx(name, teams.to_bytes()));

    let name = format!("{path}/setup");
    let (setup, setup_moved) = setup(files, &name)?;
    let setup_main = main_of(&setup_moved)?;
    let soldiers: Vec<Soldier> = soldiers;
    let (soldiers, mut changed) = match (kits, <[Soldier; 2]>::try_from(soldiers)) {
        (Some(kits), Ok(both)) => {
            let outfits = soldiers::outfits(files, &kits, PLAYER_KITS_AT, &both, is_swapped, &plan.name.to_lowercase())?;
            (Vec::from(both), outfits)
        }
        (None, _) => (Vec::new(), Vec::new()),
        _ => return Err(Error::new("either both factions have soldiers of their own, or none")),
    };
    changed.extend(vehicles(files, factions, has)?);
    let spoken = briefing::make(files, factions, plan.mode, folder)?;
    texts.extend(spoken.texts.iter().cloned());
    let in_level_files = [vec![File::Ebx(name, setup.to_bytes())], bot_kits].into_iter().flatten().collect();
    moved.extend(setup_moved);
    Ok(Some(Teams { teams: main, setup: setup_main, moved, in_level, unlocks, files: out, emblems, level_files: in_level_files, soldiers, changed, spoken, names, texts }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Names and numbers that are in the game's program.
    #[test]
    fn a_faction_has_the_number_that_the_game_would_give_it() {
        for (name, place) in [("FactionITA", 0), ("FactionUSA_Pacific", 4), ("FactionRUS", 7), ("Count", 20)] {
            assert_eq!(faction_number(name), GAME_FACTIONS[place], "{name}");
        }
    }
}
