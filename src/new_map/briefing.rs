//! What the commanders of a map's own factions say before the
//! round, and that they are heard at all.
//!
//! The game picks a line by the number of the level, of the
//! faction's voice, and of its place in the briefing. This map
//! is the stock one to it, whose lines are other ones here.
use std::path::Path;

use super::plan::{Briefing, Faction, Mode};
use super::teams::{faction_number, RU, US};
use super::{id_of, inside, is_a, Files, POINTER_SIZE};
use crate::archive::Guid;
use crate::assemble::list_at;
use crate::ebx_write::Draft;
use crate::sound_write::Recording;
use crate::{bytes, kinds, Error, Result};

/// The game's list of who has which voice.
pub const VOICE_LIST: &str = "common/sound/system/bf01_system_voiceoversystem";
const VOICES_AT: usize = 128;
const VOICE_SIZE: usize = 8;
/// The same for sounds that are not voices.
const SOUND_SIDES: &str = "common/sound/shared/bf01_shared_faction-converter_enumdict_01";
const SIDE: &str = "EnumDictionaryMapping";
const SIDE_NUMBER_AT: usize = 44;

/// Tells the number of a level by its name.
const LEVELS: &str = "common/sound/vo/lobby/bf01_vo_levelid_prefab";
const LEVEL: &str = "EnumEntityData";
const PICK: &str = "PropertySelectEntityData";
/// Its events: from, to, and which one starts which.
const EVENTS_AT: usize = 64;
const WIRE_SIZE: usize = 32;
const WIRE_TO_AT: usize = 20;
/// The stock map's, as its lines have it.
const LIKE_LEVEL: u32 = 5;

/// The commanders' lines of each side, and how many of them are
/// for the stock map.
const LINES: [(&str, &str); 2] = [("kin-us", "KIN-US"), ("kin-ru", "KIN-RU")];
const MOST: usize = 4;
const LINES_AT: usize = 32;
const FOR_LEVEL: &str = "briefing-levelridge-";
/// Its words go by the line's name, so ours has another one. It
/// is as long, and no map of the game's has it.
const ITS_LEVEL: &str = "LEVELRIDGE";
const OUR_LEVEL: &str = "LEVELOFOUR";

/// In a line: its chunks, one for each language.
const CHUNKS_AT: usize = 32;
const CHUNK_SIZE: usize = 20;
const LANGUAGES: usize = 12;
const GUID_SIZE: usize = 16;
/// In its description, the fields that say how long it is in
/// seconds and in bytes. Each has a value, and what to add to it
/// for each language.
const SECONDS: u32 = 0x6cfc_ce5b;
const SIZE: u32 = 0xdc19_107b;
const FIELD_VALUE_AT: usize = 8;
const FIELD_TABLE_AT: usize = 16;

/// What this map has in place of the game's.
#[derive(Default)]
pub struct Spoken {
    /// Data files and sounds, by their paths and kinds.
    pub changed: Vec<(String, &'static str, Vec<u8>)>,
    pub chunks: Vec<(Guid, Vec<u8>)>,
    pub texts: Vec<(String, String)>,
}

/// Give a faction the commander of one of the game's sides: the
/// first that of the US, and the second that of the RU.
pub fn add_voice(file: &mut Draft, faction: &str, side: usize) -> Result<bool> {
    let number = faction_number(faction).to_le_bytes();
    let field = file.at(0)? + VOICES_AT;
    let (start, count) = file.list(field)?;
    let voice_of = |number: [u8; 4]| (0..count).map(|row| start + VOICE_SIZE * row).find(|&row| file.read(row, 4).is_ok_and(|known| known == number));
    if voice_of(number).is_some() {
        return Ok(false);
    }
    let stock = *[US, RU].get(side).ok_or_else(|| Error::new("a map has two sides"))?;
    let like = voice_of(stock.to_le_bytes()).ok_or_else(|| Error::new("the game's sides have no voices"))?;
    let voice = file.read(like + 4, 4)?.to_vec();
    let row = file.grow(field, 1, VOICE_SIZE)?;
    file.put(row, &[number.as_slice(), &voice].concat())?;
    Ok(true)
}

/// A line that a side's commander has for the stock map. They
/// are heard in order, from 1 on.
fn stock_line(mode: &str, side: &str, number: usize) -> String {
    format!("common/sound/vo/en/{mode}/{side}/commander/bf01_vo_en_{mode}_{side}_commander_{FOR_LEVEL}gamemode{mode}-sequence{number:02}_wave_01")
}

pub(super) fn make(files: &Files, factions: &[Faction], mode: Mode, folder: &Path) -> Result<Spoken> {
    let mode = if mode.is_breakthrough() { "breakthrough" } else { "conquest" };
    let mut out = Spoken::default();
    let mut sides = files.open(SOUND_SIDES)?;
    for (faction, stock) in factions.iter().zip([US, RU]) {
        let side = (0..sides.len()).filter(|&object| is_a(&sides, object, SIDE)).find_map(|object| {
            let at = sides.at(object).ok()? + SIDE_NUMBER_AT;
            sides.read(at, 4).is_ok_and(|number| number == stock.to_le_bytes()).then_some(at)
        });
        sides.put(side.ok_or_else(|| Error::new("the game's sounds know other sides than expected"))?, &faction_number(&faction.id).to_le_bytes())?;
    }
    out.changed.push((SOUND_SIDES.to_owned(), kinds::EBX, sides.to_bytes()));
    if factions.iter().all(|faction| faction.briefing.is_empty()) {
        return Ok(out);
    }
    if let Some(faction) = factions.iter().find(|faction| faction.briefing.len() > MOST) {
        return Err(Error::new(format!("the briefing of {} has more than {MOST} parts", faction.id)));
    }

    let mut levels = files.open(LEVELS)?;
    for object in (0..levels.len()).filter(|&object| is_a(&levels, object, LEVEL)).collect::<Vec<_>>() {
        let at = levels.field(object, "Value")?;
        levels.put(at, &LIKE_LEVEL.to_le_bytes())?;
    }
    one_answer(&mut levels)?;
    out.changed.push((LEVELS.to_owned(), kinds::EBX, levels.to_bytes()));
    for ((side, name), faction) in LINES.iter().zip(factions) {
        let bank = format!("common/sound/vo/wavebanks/gamemodes/bf01_vo_wavebanks_gamemodes_{mode}-{side}_bank_01");
        let own: Vec<String> = (1..=faction.briefing.len()).map(|number| stock_line(mode, side, number)).collect();
        if let Some(line) = own.iter().find(|line| files.store.find(line, kinds::EBX).is_none()) {
            return Err(Error::new(format!("the briefing of {} has too many parts, as the game has no {line}", faction.id)));
        }
        let mut lines = files.open(&bank)?;
        let field = lines.at(0)? + LINES_AT;
        let (_, size) = list_at(&lines, lines.list(field)?.0)?.ok_or_else(|| Error::new("the commanders have no lines"))?;
        // what the map has no part for would be the stock one's
        lines.keep_rows(field, size, &|lines, row| {
            let path = lines.imported(row).and_then(|(file, _)| files.path(&file)).unwrap_or_default();
            !path.contains(FOR_LEVEL) || own.iter().any(|line| *line == path)
        })?;
        out.changed.push((bank, kinds::EBX, lines.to_bytes()));
        for (number, (path, part)) in own.iter().zip(&faction.briefing).enumerate() {
            line(files, path, (&mode.to_uppercase(), name, number + 1), part, folder, &mut out).map_err(|e| Error::new(format!("{}: {e}", part.sound)))?;
        }
    }
    Ok(out)
}

/// Each name that the game knows picks a number, and one that it
/// does not know picks that of maps without a briefing. Have
/// them all pick the same.
fn one_answer(levels: &mut Draft) -> Result<()> {
    let lost = || Error::new("the game finds a level's number in another way than expected");
    let pick = (0..levels.len()).find(|&object| is_a(levels, object, PICK)).ok_or_else(lost)?;
    let pick = levels.at(pick)?;
    let (start, count) = levels.list(levels.at(0)? + EVENTS_AT)?;
    let wires: Vec<usize> = (0..count).map(|row| start + WIRE_SIZE * row).filter(|row| levels.target(row + POINTER_SIZE) == Some(pick)).collect();
    let first = levels.read(wires.first().ok_or_else(lost)? + WIRE_TO_AT, 4)?.to_vec();
    wires.iter().try_for_each(|wire| levels.put(wire + WIRE_TO_AT, &first))
}

/// Put a recording in the place of a line, for all languages.
fn line(files: &Files, path: &str, (mode, side, number): (&str, &str, usize), briefing: &Briefing, folder: &Path, out: &mut Spoken) -> Result<()> {
    let recording = Recording::from_wav(&std::fs::read(inside(folder, &briefing.sound)?)?)?;
    let stream = recording.stream();
    let chunk = id_of(&format!("{path}/{}", bytes::hex(&id_of(&bytes::hex(&stream)))));
    let size = (stream.len() as u32).to_le_bytes();

    let mut asset = files.open(path)?;
    let (start, count) = asset.list(asset.at(0)? + CHUNKS_AT)?;
    if count != LANGUAGES {
        return Err(Error::new(format!("the game has the line in {count} languages")));
    }
    let sizes = (0..count).map(|row| bytes::u32_le(asset.read(start + CHUNK_SIZE * row + GUID_SIZE, 4)?, 0)).collect::<Result<Vec<_>>>()?;
    let sound = files.store.find(path, kinds::SOUND).ok_or_else(|| Error::new("the game's line has no sound"))?;
    let mut about = files.store.read(&files.store.index.entries[sound])?;
    for row in (0..count).map(|row| start + CHUNK_SIZE * row) {
        // the description names the chunks too, and is the one
        // that the game plays from
        let old = asset.read(row, GUID_SIZE)?.to_vec();
        if bytes::replace(&mut about, &old, &chunk) != 1 {
            return Err(Error::new("a line's description has other chunks than expected"));
        }
        asset.put(row, &chunk)?;
        asset.put(row + GUID_SIZE, &size)?;
    }
    describe(&mut about, &sizes, stream.len() as u32, recording.seconds())?;
    let text = |level: &str| format!("ID_BF01_VO_EN_{mode}_{side}_COMMANDER_BRIEFING-{level}-GAMEMODE{mode}-SEQUENCE{number:02}_WAVE_01");
    let (old, text) = (text(ITS_LEVEL), text(OUR_LEVEL));
    if bytes::replace(&mut about, old.as_bytes(), text.as_bytes()) != 1 {
        return Err(Error::new("the game's line has another name than expected"));
    }
    out.texts.push((text, briefing.text.split_whitespace().collect::<Vec<_>>().join(" ")));
    out.changed.push((path.to_owned(), kinds::EBX, asset.to_bytes()));
    out.changed.push((path.to_owned(), kinds::SOUND, about));
    out.chunks.push((chunk, stream));
    Ok(())
}

/// Where a description has a field, and the table of it.
fn field_of(about: &[u8], field: u32) -> Result<(usize, usize)> {
    let mut places = about.as_chunks().0.iter().enumerate().filter(|(_, word): &(usize, &[u8; 4])| **word == field.to_le_bytes());
    let (Some((place, _)), None) = (places.next(), places.next()) else {
        return Err(Error::new("a line is not described as expected"));
    };
    Ok((4 * place, bytes::u32_le(about, 4 * place + FIELD_TABLE_AT)? as usize))
}

/// Say of all languages that they are this long. `sizes` is what
/// they were, to see that the description is understood.
fn describe(about: &mut [u8], sizes: &[u32], size: u32, seconds: f32) -> Result<()> {
    let lost = || Error::new("a line's description is not understood");
    let (at, table) = field_of(about, SIZE)?;
    let value = bytes::u32_le(about, at + FIELD_VALUE_AT)?;
    let parts = (0..sizes.len()).map(|number| bytes::array(about, table + 2 * number).map(|part| u32::from(u16::from_le_bytes(part)))).collect::<Result<Vec<u32>>>()?;
    // small differences are whole, and larger ones in fours
    let fits = |step: u32| parts.iter().zip(sizes).all(|(part, size)| value.checked_add(part * step) == Some(*size));
    if !(fits(1) || fits(4)) {
        return Err(lost());
    }
    // sorted copies follow, then the order, which may stay
    let order: Vec<u8> = (0..sizes.len() as u8).map(|number| number << 4).collect();
    let end = (table..about.len()).find(|&at| about[at..].starts_with(&order)).ok_or_else(lost)?;
    about[at + FIELD_VALUE_AT..][..4].copy_from_slice(&size.to_le_bytes());
    about[table..end].fill(0);

    let (at, table) = field_of(about, SECONDS)?;
    let value = bytes::u32_le(about, at + FIELD_VALUE_AT)?;
    let rows = table..table + 2 * 4 * sizes.len();
    for row in rows.clone().step_by(4) {
        let known = f32::from_bits(value.checked_add(bytes::u32_le(about, row)?).ok_or_else(lost)?);
        if !(0.1..60.0).contains(&known) {
            return Err(lost());
        }
    }
    about[at + FIELD_VALUE_AT..][..4].copy_from_slice(&seconds.to_bits().to_le_bytes());
    about[rows].fill(0);
    Ok(())
}
