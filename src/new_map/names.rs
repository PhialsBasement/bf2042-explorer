//! What the bots and squads of a faction are called.
//!
//! The game keeps these for all maps in lists that go by
//! faction. Ours are added there, and the others stay.
use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::teams::faction_number;
use super::{id_of, inside, is_a, POINTER_SIZE};
use crate::assemble::list_at;
use crate::ebx_new::{Link, Row};
use crate::ebx_write::Draft;
use crate::menu::text_hash;
use crate::{Error, Result};

pub const BOT_LIST: &str = "diceai/settings/diceainamesettingsdefault";
pub const SQUAD_LIST: &str = "common/ui/static/squadnamemapping";
/// In a map's folder: the names of its factions, by their ids.
pub const FILE: &str = "names.json";

/// In the list for bots: a row for each side, with its lists.
const BOT_ROWS_AT: usize = 40;
const BOT_ROW_SIZE: usize = 72;
const SIDES_AT: usize = 16;
const LAST_AT: usize = 32;
const FIRST_AT: usize = 48;
const MIDDLE_AT: usize = 56;
/// Whole names of some people, which the game gives to few.
const RARE_AT: [usize; 2] = [0, 24];
/// The same for women, and the names of guests: both empty.
const EMPTY_AT: [usize; 2] = [8, 40];
/// A name with how likely it is.
const NAME_SIZE: usize = 16;

/// In the list for squads.
const SQUAD_ROWS_AT: usize = 32;
const SQUAD_ROW_SIZE: usize = 16;
const TEXT: &str = "LocalizedStringId";
const HASH_AT: usize = 24;
/// Squads are numbered from 1, and the list has a 0 too.
const SQUADS: usize = 64;

/// The game puts a bot's name together as `first middle. last`
/// and its mark, and cuts all behind this many letters.
const MARK: usize = " [AI]".len();
const LONGEST: usize = 63;
/// With a rare name goes one of the last of these.
const WITH_RARE: usize = 3;
const MOST: usize = 4096;

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Names {
    /// Such as a rank, each with how likely it is.
    pub first: Vec<(String, f32)>,
    /// Such as an initial. The game puts a dot behind it.
    pub middle: Vec<(String, f32)>,
    pub last: Vec<(String, f32)>,
    /// Whole names that few bots get, behind one of the last
    /// three of `first`.
    pub rare: Vec<String>,
    /// Squads from the first on. They start over at the end.
    pub squads: Vec<String>,
}

pub type All = BTreeMap<String, Names>;

pub fn load(folder: &Path, name: &str) -> Result<Names> {
    let data = std::fs::read(inside(folder, name)?).map_err(|e| Error::new(format!("{name}: {e}")))?;
    let names: Names = serde_json::from_slice(&data).map_err(|e| Error::new(format!("{name}: {e}")))?;
    names.check().map_err(|e| Error::new(format!("{name}: {e}")))?;
    Ok(names)
}

impl Names {
    fn check(&self) -> Result<()> {
        let parts = [&self.first, &self.middle, &self.last];
        if parts.iter().any(|part| part.is_empty() || part.len() > MOST) || self.first.len() < WITH_RARE || self.rare.is_empty() || self.squads.is_empty() {
            return Err(Error::new(format!("each list needs names, up to {MOST}, and the first one at least {WITH_RARE}")));
        }
        let texts = parts.into_iter().flatten().map(|(text, _)| text).chain(&self.rare).chain(&self.squads);
        let is_plain = |text: &String| !text.trim().is_empty() && text.bytes().all(|letter| (b' '..=b'~').contains(&letter));
        if let Some(text) = texts.into_iter().find(|text| !is_plain(text)) {
            return Err(Error::new(format!("{text:?} has to be of plain letters")));
        }
        if let Some((text, _)) = parts.into_iter().flatten().find(|(_, weight)| !weight.is_finite() || *weight <= 0.0) {
            return Err(Error::new(format!("{text} needs a likelihood above 0")));
        }
        let longest = |part: &[(String, f32)]| part.iter().map(|(text, _)| text.len()).max().unwrap_or(0);
        let usual = longest(&self.first) + 1 + longest(&self.middle) + 2 + longest(&self.last) + MARK;
        let rare = longest(&self.first[self.first.len() - WITH_RARE..]) + 1 + self.rare.iter().map(String::len).max().unwrap_or(0) + MARK;
        if usual.max(rare) > LONGEST {
            return Err(Error::new(format!("a name can get {} letters long, and the game cuts it at {LONGEST}", usual.max(rare))));
        }
        Ok(())
    }

    /// The ids and words of the squads, which players are sent.
    pub fn texts<'a>(&'a self, faction: &'a str) -> impl Iterator<Item = (String, String)> + 'a {
        (1..=SQUADS).map(move |number| (squad_id(faction, number), self.squads[(number - 1) % self.squads.len()].trim().to_owned()))
    }
}

fn squad_id(faction: &str, number: usize) -> String {
    format!("ID_SQUAD_{}_{number}", faction.to_ascii_uppercase())
}

fn number_row(number: u32) -> Row {
    Row { data: number.to_le_bytes().to_vec(), links: Vec::new() }
}

/// The row of a list that goes by faction for the one with this
/// number, whose numbers are `sides_at` in each.
fn row_of(file: &Draft, rows_at: usize, size: usize, sides_at: usize, number: u32) -> Result<Option<usize>> {
    let (start, count) = file.list(file.at(0)? + rows_at)?;
    for row in (0..count).map(|row| start + size * row) {
        let (sides, many) = file.list(row + sides_at)?;
        if (0..many).any(|side| file.read(sides + 4 * side, 4).is_ok_and(|known| known == number.to_le_bytes())) {
            return Ok(Some(row));
        }
    }
    Ok(None)
}

/// Where the last row of a list is.
fn last_row(file: &Draft, rows_at: usize, size: usize) -> Result<usize> {
    let (start, count) = file.list(file.at(0)? + rows_at)?;
    Ok(start + size * count.checked_sub(1).ok_or_else(|| Error::new("a list of names is empty"))?)
}

/// The names of a side's bots, in a row of its own.
pub fn add_bots(file: &mut Draft, faction: &str, names: &Names) -> Result<bool> {
    let number = faction_number(faction);
    if row_of(file, BOT_ROWS_AT, BOT_ROW_SIZE, SIDES_AT, number)?.is_some() {
        return Ok(false);
    }
    let (stock, _) = file.list(file.at(0)? + BOT_ROWS_AT)?;
    let described = |file: &Draft, field: usize| -> Result<_> {
        let about = list_at(file, file.list(stock + field)?.0)?;
        Ok(about.ok_or_else(|| Error::new("the game's names are not as expected"))?.0)
    };
    let (people, sides) = (described(file, LAST_AT)?, described(file, SIDES_AT)?);
    let new = file.grow(file.at(0)? + BOT_ROWS_AT, 1, BOT_ROW_SIZE)?;
    let links = EMPTY_AT.iter().map(|field| (*field, Link::Empty)).collect();
    file.put_row(new, &Row { data: vec![0; BOT_ROW_SIZE], links })?;

    let row = |text: &str, weight: f32| {
        let data = [[0; POINTER_SIZE].as_slice(), &weight.to_le_bytes(), &[0; 4]].concat();
        debug_assert_eq!(data.len(), NAME_SIZE);
        Row { data, links: vec![(0, Link::Text(text.trim().to_owned()))] }
    };
    let rare: Vec<Row> = names.rare.iter().map(|name| row(name, 1.0)).collect();
    let rows = |part: &[(String, f32)]| part.iter().map(|(text, weight)| row(text, *weight)).collect();
    let lists: [(usize, Vec<Row>); 5] = [
        (RARE_AT[0], rare.clone()), (RARE_AT[1], rare), (LAST_AT, rows(&names.last)), (FIRST_AT, rows(&names.first)), (MIDDLE_AT, rows(&names.middle)),
    ];
    for (field, rows) in lists {
        // each new list may move what is behind it
        let new = last_row(file, BOT_ROWS_AT, BOT_ROW_SIZE)?;
        file.new_list(new + field, &people, &rows)?;
    }
    let new = last_row(file, BOT_ROWS_AT, BOT_ROW_SIZE)?;
    file.new_list(new + SIDES_AT, &sides, &[number_row(number)])?;
    Ok(true)
}

/// The names of a side's squads. Their words are sent by the
/// server, as all texts are.
pub fn add_squads(file: &mut Draft, faction: &str) -> Result<bool> {
    let number = faction_number(faction);
    if row_of(file, SQUAD_ROWS_AT, SQUAD_ROW_SIZE, 0, number)?.is_some() {
        return Ok(false);
    }
    let lost = || Error::new("the game's squads are not as expected");
    let (stock, _) = file.list(file.at(0)? + SQUAD_ROWS_AT)?;
    let described = |file: &Draft, field: usize| -> Result<_> { Ok(list_at(file, file.list(stock + field)?.0)?.ok_or_else(lost)?.0) };
    let (sides, squads) = (described(file, 0)?, described(file, POINTER_SIZE)?);
    let id = |number: usize| id_of(&squad_id(faction, number));
    for number in 1..=SQUADS {
        let like = (0..file.len()).find(|&object| is_a(file, object, TEXT)).ok_or_else(lost)?;
        let text = file.copy(like, id(number))?;
        file.put(file.at(text)? + HASH_AT, &text_hash(&squad_id(faction, number)).to_le_bytes())?;
    }
    file.grow(file.at(0)? + SQUAD_ROWS_AT, 1, SQUAD_ROW_SIZE)?;
    // number 0 is the first too, as with the game's own
    let rows = (0..=SQUADS).map(|number| {
        let text = file.number_of(&id(number.max(1))).ok_or_else(lost)?;
        Ok(Row { data: vec![0; SQUAD_ROW_SIZE], links: vec![(0, Link::Object(text)), (POINTER_SIZE, Link::Object(text))] })
    }).collect::<Result<Vec<_>>>()?;
    let new = last_row(file, SQUAD_ROWS_AT, SQUAD_ROW_SIZE)?;
    file.new_list(new + POINTER_SIZE, &squads, &rows)?;
    let new = last_row(file, SQUAD_ROWS_AT, SQUAD_ROW_SIZE)?;
    file.new_list(new, &sides, &[number_row(number)])?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Names {
        let some = |texts: &[&str]| texts.iter().map(|text| ((*text).to_owned(), 1.0)).collect();
        Names { first: some(&["A", "B", "C"]), middle: some(&["D"]), last: some(&["E"]), rare: vec!["F".to_owned()], squads: vec!["G".to_owned(), "H".to_owned()] }
    }

    #[test]
    fn names_that_the_game_would_cut_or_cannot_show_are_an_error() {
        names().check().unwrap();
        let wrong: [(&str, fn(&mut Names)); 5] = [
            ("cuts it", |names| names.last[0].0 = "E".repeat(60)),
            ("cuts it", |names| names.rare[0] = "F".repeat(60)),
            ("plain letters", |names| names.squads[0] = "Gr\u{fc}n".to_owned()),
            ("likelihood", |names| names.first[0].1 = 0.0),
            ("at least 3", |names| names.first.truncate(2)),
        ];
        for (says, change) in wrong {
            let mut names = names();
            change(&mut names);
            let error = names.check().unwrap_err().to_string();
            assert!(error.contains(says), "{error}");
        }
    }

    #[test]
    fn squads_start_over_when_there_are_no_more_names() {
        let names = names();
        let texts: Vec<_> = names.texts("North").collect();
        assert_eq!(texts.len(), SQUADS);
        assert_eq!(texts[2], ("ID_SQUAD_NORTH_3".to_owned(), "G".to_owned()));
    }
}
