//! How a map looks in the menu, while it loads, and from above.
use std::path::Path;

use image::imageops::{crop_imm, resize, FilterType};
use image::RgbaImage;
use rayon::prelude::*;

use super::depths::REACH;
use super::level::linked_to;
use super::plan::Menu;
use super::{id_of, inside, is_a, Files, FOLDER};
use crate::archive::Guid;
use crate::assemble::{Assembly, Pick};
use crate::ebx_new::{Link, NewFile, Row};
use crate::ebx_write::Draft;
use crate::menu::{self, Art};
use crate::scenery::{texture_files, File};
use crate::stack::Writer;
use crate::texture::Texture;
use crate::{Error, Result};

const LOADING: &str = "season01/game/levels/mp_ridge/ui/loadingscreen";
const MENU_GROUP: &str = "UI_DefaultTexture";
const LOADING_GROUP: &str = "UI_BundledTexture";
const TILE_GROUP: &str = "UI_MinimapTiles";
const POINTER_SIZE: usize = 8;
const GUID_SIZE: usize = 16;

const MINIMAP: &str = "ui/minimaps/mp_ridge_minimap";
const MINIMAP_ENTITY: &str = "Minimap2DEntityData";
/// The side of the minimap's finest version and of a tile, in points.
const MINIMAP_SIDE: u32 = 4096;
const TILE_SIDE: u32 = 256;
/// Where a box has its middle, and half its size.
const BOX_MIDDLE_AT: usize = 80;
const BOX_HALF_AT: usize = 96;

fn open_picture(folder: &Path, name: &str, size: Option<(u32, u32)>) -> Result<RgbaImage> {
    let picture = image::open(inside(folder, name)?).map_err(|e| Error::new(format!("{name}: {e}")))?.into_rgba8();
    match size {
        Some((width, height)) if picture.dimensions() != (width, height) => Err(Error::new(format!("{name} has to be {width} by {height}"))),
        _ => Ok(picture),
    }
}

/// The files of a map's menu, by the bundles that get them.
pub struct MenuFiles(Vec<(&'static str, File)>);

/// `art` is the folder of the new files in the game.
pub fn menu(files: &Files, menu: &Menu, folder: &Path, art: &str) -> Result<MenuFiles> {
    let mut out = Vec::new();
    let mut add = |bundle: &'static str, name: &str, group: &str, picture: &str, size| -> Result<(Guid, Guid)> {
        let picture = open_picture(folder, picture, Some(size))?;
        let mut made = Vec::new();
        let ids = texture_files(&mut made, &format!("{art}/{name}"), group, |chunk| Texture::of_interface(&picture, chunk))?;
        out.extend(made.into_iter().map(|file| (bundle, file)));
        Ok(ids)
    };
    add(menu::MENU_BUNDLE, menu::SMALL, MENU_GROUP, &menu.small, (312, 144))?;
    add(menu::MENU_BUNDLE, menu::LARGE, MENU_GROUP, &menu.large, (1920, 768))?;
    // the records of the menu and of the levels both show it
    add(menu::MENU_BUNDLE, menu::PIN, MENU_GROUP, &menu.pin, (128, 96))?;
    add(menu::LEVELS_BUNDLE, menu::PIN, MENU_GROUP, &menu.pin, (128, 96))?;
    let screen = add(menu::LOADING_BUNDLE, menu::SCREEN_PICTURE, LOADING_GROUP, &menu.loading, (3440, 1360))?;
    out.push((menu::LOADING_BUNDLE, loading_screen(files, art, screen)?));
    Ok(MenuFiles(out))
}

/// The stock map's loading screen with another picture.
fn loading_screen(files: &Files, art: &str, picture: (Guid, Guid)) -> Result<File> {
    let mut file = files.open(&format!("{LOADING}/loadingscreen_mp_ridge"))?;
    let stock = files.open(&format!("{LOADING}/mp_ridge_loadingscreen"))?.guid();
    let at = file.references().into_iter().find(|&at| file.imported(at).is_some_and(|(id, _)| id == stock));
    let at = at.ok_or_else(|| Error::new("the loading screen has no picture"))?;
    file.import(at, picture.0, picture.1)?;
    let art = Art::in_folder(art);
    file.set_guid(art.screen.0);
    // an object's id is in front of it
    let id_at = file.at(0)? - GUID_SIZE;
    file.put(id_at, &art.screen.1)?;
    let name = file.field(0, "Name")?;
    file.put_row(name, &Row { data: vec![0; POINTER_SIZE], links: vec![(0, Link::Text(art.screen_path.clone()))] })?;
    Ok(File::Ebx(art.screen_path, file.to_bytes()))
}

impl MenuFiles {
    pub fn save(&self, output: &Writer) -> Result<()> {
        self.0.iter().try_for_each(|(bundle, file)| file.save(output, bundle))
    }
}

pub struct Minimap {
    /// The object of the level, with the file that it is in.
    pub object: (Draft, usize),
    /// What the picture shows of the world, and where the map opens: the file
    /// with the boxes, then each with the kind of its link. Nothing is shown
    /// without them.
    pub boxes: (Draft, Vec<(usize, [u8; POINTER_SIZE])>),
    /// The stock map's picture and ours.
    pub replaced: ((Guid, Guid), (Guid, Guid)),
    /// The asset, then its tiles.
    pub files: Vec<File>,
}

/// Which part of the picture a stock tile shows: the level of detail, the
/// column and the row.
fn tile_of(name: &str) -> Option<[u32; 3]> {
    let mut numbers = name.rsplit_once("_mip")?.1.split('_').map(|number| number.parse().ok());
    Some([numbers.next()??, numbers.next()??, numbers.next()??])
}

pub fn minimap(files: &Files, folder: &Path, name: &str, path: &str) -> Result<Minimap> {
    let whole = open_picture(folder, name, Some((MINIMAP_SIDE, MINIMAP_SIDE)))?;
    let levels = (MINIMAP_SIDE / TILE_SIDE).ilog2() + 1;
    let pictures: Vec<RgbaImage> = (0..levels).into_par_iter().map(|level| {
        let side = MINIMAP_SIDE >> level;
        resize(&whole, side, side, FilterType::Triangle)
    }).collect();

    let stock = files.open(&format!("{FOLDER}/{MINIMAP}"))?;
    let mut tiles: Vec<(Guid, Guid)> = stock.needs().copied().collect();
    tiles.sort();
    tiles.dedup();
    let made = tiles.into_par_iter().map(|old| {
        let tile = files.path(&old.0).and_then(tile_of).ok_or_else(|| Error::new("the minimap has an unknown tile"))?;
        let [level, column, row] = tile;
        let picture = pictures.get(level as usize).ok_or_else(|| Error::new("the minimap has an unknown level"))?;
        let picture = crop_imm(picture, column * TILE_SIDE, row * TILE_SIDE, TILE_SIDE, TILE_SIDE).to_image();
        let mut made = Vec::new();
        let new = texture_files(&mut made, &format!("{path}_{level}_{column}_{row}"), TILE_GROUP, |chunk| Texture::of_interface(&picture, chunk))?;
        Ok((old, new, made))
    }).collect::<Result<Vec<_>>>()?;

    let ids = (id_of(path), id_of(&format!("{path}/asset")));
    let mut assembly = Assembly::default();
    assembly.replaced.extend(made.iter().map(|(old, new, _)| (*old, Some(*new))));
    let mut out = NewFile::new(ids.0);
    assembly.add_all(&mut out, 0, &[Pick { from: &stock, object: 0, guid: Some(ids.1) }])?;
    let mut out = Draft::parse(&out.to_bytes()?)?;
    let name = out.field(0, "Name")?;
    out.put_row(name, &Row { data: vec![0; POINTER_SIZE], links: vec![(0, Link::Text(path.to_owned()))] })?;
    let mut all = vec![File::Ebx(path.to_owned(), out.to_bytes())];
    all.extend(made.into_iter().flat_map(|(_, _, files)| files));

    let level = files.open(&format!("{FOLDER}/ui_shared_schematic"))?;
    let object = (0..level.len()).find(|&object| is_a(&level, object, MINIMAP_ENTITY)).ok_or_else(|| Error::new("the stock map has no minimap"))?;
    let old = (stock.guid(), stock.object_guid(0).ok_or_else(|| Error::new("the minimap has no id"))?);
    let mut boxes = files.open(&format!("{FOLDER}/ui_shared"))?;
    let linked = linked_to(files, "content", (&level, object), &boxes)?;
    if linked.is_empty() {
        return Err(Error::new("the stock map's minimap has no place in the world"));
    }
    for &(number, _) in &linked {
        let at = boxes.at(number)?;
        for (field, metres) in [(BOX_MIDDLE_AT, 0.0), (BOX_HALF_AT, REACH)] {
            // east and south; the height stays
            for side in [0, 8] {
                boxes.put(at + field + side, &f32::to_le_bytes(metres))?;
            }
        }
    }
    Ok(Minimap { object: (level, object), boxes: (boxes, linked), replaced: (old, ids), files: all })
}
