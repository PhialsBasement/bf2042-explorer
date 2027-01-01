//! Give maps of our own a tile in the menu, and a loading screen.
//!
//! The menu has a record for every map, with its pictures and the ids of its
//! texts. It is found by a number made from the map's name, such as
//! `MP_Ridge`. The texts come from the backend.
use sha1::{Digest, Sha1};

use crate::archive::Guid;
use crate::bytes;
use crate::ebx_new::{Link, List, Row};
use crate::ebx_write::Draft;
use crate::map::Rename;
use crate::scenery::texture_ids;
use crate::{Error, Result};

const RECORD: &str = "UILevelDescription";
const POINTER_SIZE: usize = 8;
/// Mixed into the numbers of all maps' records.
const RECORD_MARK: u32 = 0xF97E_2A7F;
/// Where the loading screens' file has its list. A row has an empty list,
/// flags, the path of the level it is for, and the screen.
const SCREENS_AT: usize = 48;
const SCREEN_ROW_SIZE: usize = 40;
const LEVEL_AT: usize = 24;
const SCREEN_AT: usize = 32;
/// Where the file has its list of records.
const RECORDS_AT: usize = 40;
/// Where a record has its number, its map's name and its title.
const NUMBER_AT: usize = 24;
const NAME_AT: usize = 32;
const TITLE_AT: usize = 80;
const PLACE_AT: usize = 88;
/// Where a record has its pictures.
const SMALL_AT: usize = 48;
const PIN_AT: usize = 56;
const LARGE_AT: usize = 64;
/// Where a loading screen has the id of its widget.
const WIDGET_AT: usize = 40;
/// Where a level's description has a picture and a drawing of where it is.
const DESCRIPTION: &str = "UILevelDescriptionComponent";
const LEVEL_PIN_AT: usize = 176;
const LEVEL_DRAWING_AT: usize = 136;
/// Where a text has the hash of its id.
const HASH_AT: usize = 24;
/// Where the file beside a level has its title.
const LEVEL_TITLE_AT: usize = 48;
const LEVEL_PLACE_AT: usize = 32;

/// The bundles that hold the menu's records, those of the levels, and the stock
/// map's loading screen.
pub const MENU_BUNDLE: &str = "common/ui/static/uistaticbundle";
pub const LEVELS_BUNDLE: &str = "common/gamesetup/gameconfigurations/kingstongameconfiguration";
pub const LOADING_BUNDLE: &str = "season01/game/levels/mp_ridge/ui/loadingscreen/loadingscreen_mp_ridge_bundle";
/// What a map's own pictures are called in their folder.
pub const SMALL: &str = "small";
pub const LARGE: &str = "large";
pub const PIN: &str = "pin";
pub const SCREEN_PICTURE: &str = "loading";

/// The ids of a map's own pictures, and of its loading screen.
pub struct Art {
    small: (Guid, Guid),
    large: (Guid, Guid),
    pin: (Guid, Guid),
    pub screen: (Guid, Guid),
    pub screen_path: String,
}

impl Art {
    pub fn in_folder(folder: &str) -> Art {
        let ids = |name: &str| texture_ids(&format!("{folder}/{name}"));
        let screen = ids("loading_screen");
        Art { small: ids(SMALL), large: ids(LARGE), pin: ids(PIN), screen, screen_path: format!("{folder}/loading_screen") }
    }
}

/// The id under which the backend sends where a map is.
fn place_id(map: &str) -> String {
    format!("ID_ARRIVAL_PLACE_{}", map.to_ascii_uppercase())
}

/// The id under which the backend sends a map's title.
fn title_id(map: &str) -> String {
    format!("ID_ARRIVAL_MAP_{}", map.to_ascii_uppercase())
}

/// How the game refers to a text by its id.
pub fn text_hash(id: &str) -> u32 {
    id.bytes().fold(u32::MAX, |hash, byte| hash.wrapping_mul(33).wrapping_add(byte as u32))
}

/// The number under which the menu looks for a map's record.
pub fn number(map: &str) -> u32 {
    bytes::name_hash(map) ^ RECORD_MARK
}

/// Always the same for a map, so that building twice gives the same files.
fn guid(map: &str, part: &str) -> Guid {
    let sum = Sha1::digest(format!("{map}/menu/{part}"));
    std::array::from_fn(|i| sum[i])
}

/// Add a record for `map` to a file that has one for `like`. False when the
/// file has none, as the maps of a season have a file of their own.
///
/// `art` is for a map with pictures and a place of its own.
pub fn add_record(file: &mut Draft, like: &str, map: &str, art: Option<&Art>) -> Result<bool> {
    let lost = || Error::new(format!("{like} has lost its record"));
    if record_of(file, like)?.is_none() {
        return Ok(false);
    }
    let title = [(TITLE_AT, "title", title_id(map))].into_iter();
    let texts: Vec<_> = title.chain(art.map(|_| (PLACE_AT, "place", place_id(map)))).collect();
    for (at, part, id) in &texts {
        // each copy may move the stock record
        let text = file.target(file.at(record_of(file, like)?.ok_or_else(lost)?)? + at);
        let text = (0..file.len()).find(|&object| file.at(object).ok() == text);
        let text = text.ok_or_else(|| Error::new(format!("{like} has no {part} in the menu")))?;
        let text = file.copy(text, guid(map, part))?;
        file.put(file.at(text)? + HASH_AT, &text_hash(id).to_le_bytes())?;
    }
    let stock = record_of(file, like)?.ok_or_else(lost)?;
    let record = file.copy(stock, guid(map, "record"))?;
    for (at, part, _) in &texts {
        let text = file.number_of(&guid(map, part)).ok_or_else(|| Error::new(format!("a new {part} was lost")))?;
        file.point(file.at(record)? + at, file.at(text)?)?;
    }
    for (at, (picture, asset)) in art.iter().flat_map(|art| [(SMALL_AT, art.small), (PIN_AT, art.pin), (LARGE_AT, art.large)]) {
        file.import(file.at(record)? + at, picture, asset)?;
    }
    let name = Row { data: vec![0; POINTER_SIZE], links: vec![(0, Link::Text(map.to_owned()))] };
    file.put_row(file.at(record)? + NAME_AT, &name)?;

    let row = file.grow(file.at(0)? + RECORDS_AT, 1, POINTER_SIZE)?;
    file.point(row, file.at(record)?)?;
    // last, as the new list goes behind all the others
    let number_at = file.at(record)? + NUMBER_AT;
    let (numbers, _) = file.list(number_at)?;
    let (_, about) = file.list_description(numbers).ok_or_else(|| Error::new("a menu record has no number"))?;
    let flags = u16::from_le_bytes([about[4], about[5]]);
    let list = List { hash: bytes::u32_le(&about, 0)?, flags, kind: None, inside: None, alignment: size_of::<u32>() };
    file.new_list(number_at, &list, &[Row { data: number(map).to_le_bytes().to_vec(), links: Vec::new() }])?;
    Ok(true)
}

/// Give the file beside a new level the title of its own.
pub fn set_level_title(file: &mut Draft, map: &str, has_place: bool) -> Result<()> {
    let title = [(LEVEL_TITLE_AT, title_id(map))].into_iter();
    for (at, id) in title.chain(has_place.then(|| (LEVEL_PLACE_AT, place_id(map)))) {
        let text = file.target(file.at(0)? + at).ok_or_else(|| Error::new("the level has no title"))?;
        file.put(text + HASH_AT, &text_hash(&id).to_le_bytes())?;
    }
    Ok(())
}

/// Show in a new level's description where it is. The drawing of it is of the
/// stock map's place, and some of the game's levels have none.
pub fn set_level_pin(file: &mut Draft, art: &Art) -> Result<()> {
    let about = (0..file.len()).find(|&object| file.kind(object).is_some_and(|kind| kind.name == DESCRIPTION));
    let at = file.at(about.ok_or_else(|| Error::new("the level says nothing about the menu"))?)?;
    file.import(at + LEVEL_PIN_AT, art.pin.0, art.pin.1)?;
    file.unlink(at + LEVEL_DRAWING_AT)
}

/// Give a new map a loading screen like its stock map's, with its own picture if
/// it has one.
pub fn add_loading_screen(file: &mut Draft, rename: &Rename, map: &str, art: Option<&Art>) -> Result<()> {
    let field = file.at(0)? + SCREENS_AT;
    let (rows, count) = file.list(field)?;
    for row in 0..count {
        let at = rows + SCREEN_ROW_SIZE * row;
        let level = file.target(at + LEVEL_AT).map(|text| file.text(text)).transpose()?.unwrap_or_default();
        let new_level = rename.text(&level);
        if new_level == level {
            continue;
        }
        let data = file.read(at, SCREEN_ROW_SIZE)?.to_vec();
        let screen = file.target(at + SCREEN_AT).and_then(|to| (0..file.len()).find(|&object| file.at(object).ok() == Some(to)));
        let mut screen = screen.ok_or_else(|| Error::new(format!("{level} has no loading screen")))?;
        if let Some(art) = art {
            screen = file.copy(screen, guid(map, "screen"))?;
            let widget = file.at(screen)? + WIDGET_AT;
            file.put(widget, &art.screen.1)?;
        }
        // the copy may have moved the list
        let field = file.at(0)? + SCREENS_AT;
        let new = file.grow(field, 1, SCREEN_ROW_SIZE)?;
        return file.put_row(new, &Row { data, links: vec![(0, Link::Empty), (LEVEL_AT, Link::Text(new_level)), (SCREEN_AT, Link::Object(screen))] });
    }
    Err(Error::new("the stock map has no loading screen"))
}

fn record_of(file: &Draft, map: &str) -> Result<Option<usize>> {
    for object in 0..file.len() {
        if file.kind(object).is_none_or(|kind| kind.name != RECORD) {
            continue;
        }
        if name_of(file, object)?.eq_ignore_ascii_case(map) {
            return Ok(Some(object));
        }
    }
    Ok(None)
}

/// The map that a record is for.
pub fn name_of(file: &Draft, record: usize) -> Result<String> {
    match file.target(file.at(record)? + NAME_AT) {
        Some(at) => file.text(at),
        None => Ok(String::new()),
    }
}
