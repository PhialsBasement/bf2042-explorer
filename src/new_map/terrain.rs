//! The terrain under a map, written from nothing. Nobody sees it, but the game
//! asks it how high the ground is, to draw the outlines of sectors and bases.
//! Nothing of a stock map's terrain is in it: it has our heights, one plain
//! layer without a texture, no holes, no plants and no decals.
use bytemuck::cast_slice;
use glam::Vec2;
use rayon::prelude::*;

use super::depths::{Depths, REACH};
use super::{id_of, POINTER_SIZE};
use crate::archive::Guid;
use crate::bundle_list::Resource;
use crate::ebx_new::{Class, Kind, Link, List, NewFile, Row};
use crate::ebx_write::Draft;
use crate::scenery::resource_id;
use crate::stack::Writer;
use crate::{kinds, Error, Result};

pub const ENTITY: &str = "TerrainEntityData";
/// Of its number, which no other listed object of the level may have.
const NUMBER: u32 = 0x0170_0000;

/// The finest level of pieces: 4 by 4 with heights, each 1024 m wide. Those
/// above have none, as in the game's own. All fit in the game's memory at once.
const DEEPEST: u32 = 2;
/// In metres. Heights are parts of this.
const HIGHEST: f32 = 512.0;
/// Where the four parts of a piece are, in the order that the game has them.
const PARTS: [(f32, f32); 4] = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)];

/// A tile has this many heights along each side, with a border of its
/// neighbours' around it.
const TILE_SIDE: usize = 265;
const BORDER: usize = 4;
const SQUARES: usize = 256;
/// Levels in a piece's table of lowest and highest heights.
const TABLE_LEVELS: usize = 5;
/// Behind those, a tile has grids of 2, 3, 5, 9, 17 and 33 heights to a side. They
/// are below the land, and the game hides what is behind them. Ours are at 0, so
/// that the terrain hides nothing.
const HIDING_GRIDS: [usize; 6] = [2, 3, 5, 9, 17, 33];
/// Then marks for each square of 4 by 4 heights, of which ours has none.
const MARKS_SIDE: usize = 67;
/// Then a picture of the ground from above, in blocks of 4 by 4 pixels.
const GROUND_SIDE: usize = 132;
const GREY_BLOCK: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0x10, 0x84, 0x10, 0x84, 0, 0, 0, 0];
/// How far the shape of a piece may be off, in metres.
const ERROR: f32 = 1.0;

// the layers of a terrain, by the game's numbers
const HEIGHTS: u8 = 0;
const SURFACES: u8 = 1;
const GROUND: u8 = 2;
const MATERIALS: u8 = 5;
const HOLES: u8 = 6;
const LAST: u8 = 0xff;
/// The part of a square that a surface covers: 85 bits, all of them set.
const ALL_OF_IT: [u8; 11] = [0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x1f];
/// Packed rows where all squares are the same: two squares, the same again, and
/// how many times more. The first material, and no hole.
const FIRST_MATERIAL: [u8; 3] = [0x00, 0x00, 0x7f];
const NO_HOLE: [u8; 3] = [0xff, 0xff, 0x84];
const MATERIAL_SIDE: u32 = 256;
/// Of something without a material of its own.
const NO_MATERIAL: u32 = 0x80;

const TREE_KIND: &str = "terrain tree";
const SETTINGS_KIND: &str = "terrain";
const DECALS_KIND: &str = "terrain decals";

/// A piece of the land and the heights in it.
struct Piece {
    low: Vec2,
    size: f32,
    level: u32,
    table: Vec<u16>,
    tile: Option<Tile>,
}

impl Piece {
    fn has_parts(&self) -> bool {
        self.level < DEEPEST
    }
}

fn tiles_in(pieces: &[Piece]) -> u32 {
    pieces.iter().filter(|piece| piece.tile.is_some()).count() as u32
}

struct Tile {
    id: Guid,
    data: Vec<u8>,
}

pub struct Terrain {
    /// The file with the object of the level, which is its first.
    pub entity: Draft,
    path: String,
    data: Vec<u8>,
    settings: Vec<u8>,
    tree: Vec<u8>,
    tiles: Vec<Tile>,
}

/// Puts values one behind the other, as the game reads them.
#[derive(Default)]
struct Bytes(Vec<u8>);

impl Bytes {
    fn bytes(&mut self, values: &[u8]) -> &mut Bytes {
        self.0.extend(values);
        self
    }

    fn numbers(&mut self, values: &[u32]) -> &mut Bytes {
        self.bytes(cast_slice(values))
    }

    fn floats(&mut self, values: &[f32]) -> &mut Bytes {
        self.bytes(cast_slice(values))
    }

    /// The whole world, as its lowest x and z and its highest.
    fn world(&mut self) -> &mut Bytes {
        self.floats(&[-REACH, -REACH, REACH, REACH])
    }
}

/// All pieces, each in front of its parts.
fn places() -> Vec<(Vec2, f32, u32)> {
    let mut out = Vec::new();
    let mut waiting = vec![(Vec2::splat(-REACH), 2.0 * REACH, 0)];
    while let Some((low, size, level)) = waiting.pop() {
        out.push((low, size, level));
        if level < DEEPEST {
            let half = size / 2.0;
            waiting.extend(PARTS.iter().rev().map(|&(x, z)| (low + Vec2::new(x, z) * half, half, level + 1)));
        }
    }
    out
}

fn heights(depths: &Depths, low: Vec2, size: f32) -> Vec<u16> {
    let step = size / SQUARES as f32;
    let along = |number: usize| (number as f32 - BORDER as f32) * step;
    let part = |metres: f32| (metres / HIGHEST * 65536.0).clamp(0.0, 65535.0) as u16;
    (0..TILE_SIDE * TILE_SIDE).map(|i| part(depths.at(low + Vec2::new(along(i % TILE_SIDE), along(i / TILE_SIDE))))).collect()
}

/// The lowest and the highest of the whole, of each quarter, and so on.
fn table(heights: &[u16]) -> Vec<u16> {
    let mut out = Vec::new();
    for level in 0..TABLE_LEVELS {
        let (count, size) = (1 << level, SQUARES >> level);
        for square in 0..count * count {
            let (left, top) = (BORDER + square % count * size, BORDER + square / count * size);
            let rows = (top..=top + size).map(|row| &heights[row * TILE_SIDE + left..=row * TILE_SIDE + left + size]);
            let (low, high) = rows.flatten().fold((u16::MAX, 0), |(low, high), &height| (low.min(height), high.max(height)));
            out.extend([low, high]);
        }
    }
    out
}

/// All parts of a tile, in the order that the layers read them.
fn tile(heights: &[u16], table: &[u16]) -> Vec<u8> {
    let hiding = vec![0_u16; HIDING_GRIDS.iter().map(|side| side * side).sum()];
    let marks = [0; MARKS_SIDE * MARKS_SIDE];
    let ground = GREY_BLOCK.repeat(GROUND_SIDE * GROUND_SIDE / GREY_BLOCK.len());
    [cast_slice(heights), cast_slice(table), cast_slice(&hiding), &marks, &ground].concat()
}

fn pieces(map: &str, depths: &Depths) -> Vec<Piece> {
    places().into_par_iter().map(|(low, size, level)| {
        let heights = heights(depths, low, size);
        let table = table(&heights);
        let tile = (level == DEEPEST).then(|| Tile {
            id: id_of(&format!("{map} terrain {low}")),
            data: tile(&heights, &table),
        });
        Piece { low, size, level, table, tile }
    }).collect()
}

fn height_layer(pieces: &[Piece]) -> Vec<u8> {
    let side = TILE_SIDE as u32;
    let mut out = Bytes::default();
    // a picture of 4096 by 3072 that has all tiles the game draws at once
    out.numbers(&[side, 4096, 3072, 0]).floats(&[HIGHEST, -1.0]).numbers(&[u32::MAX, 5, 6, 4, 2, side, 4, 4, 0, 67, 1, 64]).floats(&[0.25]);
    // the game makes room for this many tables and no more
    let tables = pieces.len() as u32 - tiles_in(pieces);
    out.numbers(&[pieces.len() as u32, 0, tiles_in(pieces), tables, BORDER as u32]);
    for piece in pieces {
        // the table of a tile is in the tile's own file
        let table: &[u16] = if piece.tile.is_some() { &[] } else { &piece.table };
        let metres = |height: u16| f32::from(height) / 65536.0 * HIGHEST;
        let high = piece.low + piece.size;
        out.floats(&[piece.low.x, metres(piece.table[0]), piece.low.y, high.x, metres(piece.table[1]), high.y, ERROR]);
        // not empty, and with a table or a tile, never both
        out.bytes(&[0, u8::from(!table.is_empty()), u8::from(piece.tile.is_some()), 0, 0]).bytes(cast_slice(table));
        out.bytes(&[u8::from(piece.has_parts())]);
    }
    out.0
}

/// One plain surface everywhere.
fn surface_layer(pieces: &[Piece]) -> Vec<u8> {
    let (count, rows) = (pieces.len() as u32, pieces.len() as u32);
    let mut out = Bytes::default();
    out.numbers(&[66, 2, 1, 1024, 1024, 1]).world().numbers(&[count, rows, 0, 4]);
    for piece in pieces {
        let high = piece.low + piece.size;
        // no tiles of its own, and one row: the first surface covers all of it
        out.bytes(&[0]).bytes(cast_slice(&[1_u16, 0, 0]));
        out.bytes(&[0, 0]).floats(&[piece.low.x, piece.low.y, high.x, high.y]).bytes(&[1, 1]).bytes(&ALL_OF_IT);
        out.bytes(&[0, u8::from(piece.has_parts())]);
    }
    out.0
}

/// The pictures of the ground, which those pieces have that have heights.
fn ground_layer(pieces: &[Piece]) -> Vec<u8> {
    let mut out = Bytes::default();
    out.numbers(&[GROUND_SIDE as u32, 2, 2048, 3072, 1]).world().numbers(&[60, 4, pieces.len() as u32, 0]);
    for piece in pieces {
        out.bytes(&[1, u8::from(piece.tile.is_some()), 0, u8::from(piece.has_parts())]);
    }
    out.0
}

/// Pieces whose squares are all the same, as rows that are packed, and then how
/// long each row is. The game looks for a piece where the heights have one.
fn same_everywhere(out: &mut Bytes, pieces: &[Piece], side: u32, row: [u8; 3]) {
    let squares = row.repeat(side as usize);
    for piece in pieces {
        if piece.tile.is_some() {
            out.bytes(&[1, 1]).numbers(&[squares.len() as u32]).bytes(&squares);
            out.bytes(cast_slice(&vec![row.len() as u16; side as usize]));
        } else {
            out.bytes(&[0, 0]);
        }
        out.bytes(&[u8::from(piece.has_parts())]);
    }
}

fn material_layer(pieces: &[Piece]) -> Vec<u8> {
    let mut out = Bytes::default();
    out.numbers(&[MATERIAL_SIDE, 0]).world().numbers(&[pieces.len() as u32, tiles_in(pieces), DEEPEST]);
    same_everywhere(&mut out, pieces, MATERIAL_SIDE, FIRST_MATERIAL);
    // the materials, by their count, and what is used beside them
    out.numbers(&[1, NO_MATERIAL, NO_MATERIAL]);
    out.0
}

fn hole_layer(pieces: &[Piece]) -> Vec<u8> {
    let side = TILE_SIDE as u32;
    let mut out = Bytes::default();
    out.numbers(&[side, 0]).world().numbers(&[pieces.len() as u32, tiles_in(pieces), DEEPEST, BORDER as u32]);
    same_everywhere(&mut out, pieces, side, NO_HOLE);
    out.0
}

fn tree(pieces: &[Piece]) -> Vec<u8> {
    let mut out = Bytes::default();
    out.numbers(&[256]).bytes(&[1]).floats(&[2.0, 5.0]).numbers(&[0, 2, 2, pieces.len() as u32]).bytes(&[1]);
    for (number, layer) in [(HEIGHTS, height_layer(pieces)), (SURFACES, surface_layer(pieces)), (GROUND, ground_layer(pieces)), (MATERIALS, material_layer(pieces)), (HOLES, hole_layer(pieces))] {
        out.bytes(&[number]).numbers(&[layer.len() as u32]).bytes(&layer);
    }
    out.bytes(&[LAST]);
    for piece in pieces {
        let (size, id) = piece.tile.as_ref().map_or((0, [0; 16]), |tile| (tile.data.len() as u32, tile.id));
        // without a second file, whether it is in the bundle, and whether it has parts
        out.numbers(&[size]).bytes(&id).bytes(&[0, u8::from(piece.tile.is_some()), u8::from(piece.has_parts())]);
    }
    out.0
}

/// How the game draws it. The numbers are those that most of its maps have: how
/// large its pictures are and from how far it is coarser. It has one surface,
/// and no meshes on it.
fn settings() -> Vec<u8> {
    let mut out = Bytes::default();
    out.floats(&[1.0, 1.2, 1.2, 1.2, 0.7]).numbers(&[64, 0x20_0000, 0x4_0000, 3]).floats(&[0.35, 1.0, 0.5]).bytes(&[1]);
    out.floats(&[32.0, 32.0, 64.0, 128.0, 13.0, 16.0, 25.0, 40.0]).numbers(&[2048, 2560, 3072, 4096, 2048, 2560, 3072, 4096, 6, 4, 0, 4096, 8192]);
    out.floats(&[1024.0, 1024.0, 1024.0, 1024.0, 4.0, 1000.0, 0.0, 5.0, 5.0]).bytes(&[1; 5]).floats(&[1.0; 4]);
    out.numbers(&[u32::MAX, 0x4000, 1]);
    // the surfaces by their count: no plants on it, and what all have
    out.numbers(&[1, 0]).bytes(&[0, 1]);
    // no meshes, of four sizes
    out.numbers(&[0; 5]);
    out.0
}

/// No decals, in none of the three groups. The game draws some up to 120 m away.
fn decals() -> Vec<u8> {
    let mut out = Bytes::default();
    out.numbers(&[1, 0]).floats(&[120.0]).numbers(&[1, 0, 0, 0]);
    out.0
}

const fn class(name: &'static str, signature: u32, size: usize, alignment: usize) -> Class {
    Class { kind: Kind { name, signature }, size, alignment }
}

const DATA: Class = class("TerrainData", 0x1aca_193b, 232, 8);
const OBJECT: Class = class(ENTITY, 0x79ed_20dd, 192, 16);
const HEALTH: Class = class("TerrainHealthComponentData", 0xf69a_734c, 112, 16);
const PHYSICS: Class = class("FBPhysicsComponentData", 0xbf0b_f172, 144, 16);
const UPDATER: Class = class("PhysicsTerrainUpdaterComponentData", 0xa1a7_dfa2, 128, 16);
const LOD: Kind = Kind { name: "PhysicsTerrainLod", signature: 0xadb6_ca80 };
const COMPONENTS: List = List { hash: 0x9293_ba52, flags: 0x68, kind: None, inside: None, alignment: 8 };
const LODS: List = List { hash: 0x22c1_6ac7, flags: 0x48, kind: Some(LOD), inside: None, alignment: 4 };
/// The sort of shape that collides, by its hash.
const SHAPE: u32 = 0xa2b4_e76c;
const IDENTITY: [[f32; 4]; 4] = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0; 4]];
const TRANSFORM_AT: usize = 32;
const VISIBLE_AT: usize = 176;

/// The asset that names the settings and the tree by their numbers. Its lists
/// of surfaces and shaders stay empty.
fn asset(path: &str) -> Result<Vec<u8>> {
    let mut file = NewFile::new(id_of(path));
    let data = file.add(DATA, Some(id_of(&format!("{path}/data"))));
    file.link(data, 24, Link::Text(path.to_owned()));
    // the sum of no file at all
    file.put(data, 32, &[0xd4, 0x1d, 0x8c, 0xd9, 0x8f, 0x00, 0xb2, 0x04]);
    file.put(data, 48, &[0x7f]);
    for list in [80, 88, 112, 144, 224] {
        file.link(data, list, Link::Empty);
    }
    // two shaders by names that the game knows none of, so that nothing is drawn
    file.link(data, 96, Link::Text(format!("{path}/holes")));
    file.link(data, 104, Link::Text(format!("{path}/surface")));
    file.put(data, 120, cast_slice(&[1_u32, 7, 1]));
    file.link(data, 176, Link::Resource(resource_id(path)));
    file.link(data, 184, Link::Resource(resource_id(&tree_path(path))));
    file.put(data, 192, &id_of(&format!("{path}/id")));
    file.put(data, 208, cast_slice(&[4_u32, 6]));
    file.put(data, 217, &[1]);
    file.to_bytes()
}

/// The object in the level, with its parts.
fn entity(path: &str) -> Result<Draft> {
    let mut file = NewFile::new(id_of(&format!("{path}/level")));
    let object = file.add(OBJECT, Some(id_of(&format!("{path}/object"))));
    let parts = [HEALTH, PHYSICS, UPDATER].map(|class| file.add(class, None));
    for number in [object].into_iter().chain(parts) {
        file.put(number, TRANSFORM_AT, cast_slice(&IDENTITY));
        file.link(number, 96, Link::Empty);
    }
    file.put(object, 24, &NUMBER.to_le_bytes());
    let rows = parts.iter().map(|&part| Row { data: vec![0; POINTER_SIZE], links: vec![(0, Link::Object(part))] }).collect();
    file.link(object, 96, Link::Rows(COMPONENTS, rows));
    file.link(object, 104, Link::Empty);
    file.put(object, 114, &[3, 3]);
    file.put(object, 128, &[1, 1]);
    file.link(object, 144, Link::Resource(resource_id(&decals_path(path))));
    file.link(object, 152, Link::Import(id_of(path), id_of(&format!("{path}/data"))));
    file.put(object, 172, &[0x80]);
    // `Visible` is off: it only gives heights, and the game has no shader for it
    file.put(object, VISIBLE_AT, &[0]);

    let [_, physics, updater] = parts;
    file.put(physics, 105, &[1, 1]);
    file.link(physics, 120, Link::Empty);
    file.put(physics, 128, &[2]);
    file.put(updater, 105, &[2, 2]);
    file.link(updater, 112, Link::Rows(LODS, vec![Row { data: cast_slice(&[SHAPE, DEEPEST]).to_vec(), links: Vec::new() }]));
    file.put(updater, 120, &SHAPE.to_le_bytes());
    file.put(updater, 124, &0.5_f32.to_le_bytes());
    Draft::parse(&file.to_bytes()?)
}

fn tree_path(path: &str) -> String {
    format!("{path}.streamingtree")
}

fn decals_path(path: &str) -> String {
    format!("{path}.decals")
}

/// `path` is where its files are in the game.
pub fn make(path: &str, depths: &Depths) -> Result<Terrain> {
    let pieces = pieces(path, depths);
    let tree = tree(&pieces);
    Ok(Terrain {
        entity: entity(path)?,
        path: path.to_owned(),
        data: asset(path)?,
        settings: settings(),
        tree,
        tiles: pieces.into_iter().filter_map(|piece| piece.tile).collect(),
    })
}

impl Terrain {
    pub fn save(&self, output: &Writer, bundle: &str) -> Result<()> {
        let (tree, decals_path) = (tree_path(&self.path), decals_path(&self.path));
        output.new_ebx(bundle, &self.path, &self.data)?;
        for (path, kind, data) in [(&self.path, SETTINGS_KIND, &self.settings), (&tree, TREE_KIND, &self.tree), (&decals_path, DECALS_KIND, &decals())] {
            let number = kinds::resource(&kinds::extension(kind)).flatten().ok_or_else(|| Error::new(format!("{kind} has no type")))?;
            output.new_resource(bundle, path, Resource { kind: number, id: resource_id(path), meta: [0; 16] }, data)?;
        }
        // all of it, from the start on, is in the bundle and beside it
        self.tiles.iter().try_for_each(|tile| output.streamed_chunk(bundle, &tree, &tile.id, &tile.data, 0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads what `same_everywhere` wrote as the game does. Gives the depths that
    /// have a tile, and what is left.
    fn read<'a>(mut from: &'a [u8], level: u32, side: usize, found: &mut Vec<u32>) -> &'a [u8] {
        let mut take = |count: usize| {
            let (taken, rest) = from.split_at(count);
            from = rest;
            taken
        };
        if take(2) == [1, 1] {
            let size = u32::from_le_bytes(take(4).try_into().unwrap()) as usize;
            take(size);
            let rows = take(2 * side).as_chunks().0.iter().map(|row| usize::from(u16::from_le_bytes(*row)));
            assert_eq!(rows.sum::<usize>(), size, "the rows are as long as all squares");
            found.push(level);
        }
        if take(1) == [1] {
            for _ in PARTS {
                from = read(from, level + 1, side, found);
            }
        }
        from
    }

    /// More tables than the head says overwrite the memory
    /// behind them, and the game crashes some time later.
    #[test]
    fn there_are_as_many_tables_as_the_game_makes_room_for() {
        const HEAD: usize = 96;
        const TABLES_AT: usize = 88;
        const FLAGS_AT: usize = 28;
        const TABLE_SIZE: usize = 1364;
        let pieces = pieces("test", &Depths::under(&[], None));
        let layer = height_layer(&pieces);
        let (mut at, mut tables) = (HEAD, 0);
        for piece in &pieces {
            let [_, has_table, has_tile] = layer[at + FLAGS_AT..at + FLAGS_AT + 3] else { panic!("the layer ends early") };
            assert_eq!((has_table, has_tile), if piece.tile.is_some() { (0, 1) } else { (1, 0) });
            tables += u32::from(has_table);
            at += FLAGS_AT + 5 + usize::from(has_table) * TABLE_SIZE + 1;
        }
        assert_eq!(at, layer.len());
        assert_eq!(layer[TABLES_AT..TABLES_AT + 4], tables.to_le_bytes());
    }

    /// The server crashed on tiles that did not say how long their rows are.
    #[test]
    fn holes_and_materials_have_a_tile_where_the_heights_have_one() {
        const HOLES_HEAD: usize = 40;
        const MATERIALS_HEAD: usize = 36;
        const MATERIALS_LIST: usize = 12;
        let pieces = pieces("test", &Depths::under(&[], None));
        let heights: Vec<u32> = pieces.iter().filter(|piece| piece.tile.is_some()).map(|piece| piece.level).collect();
        for (layer, head, side, behind) in [(hole_layer(&pieces), HOLES_HEAD, TILE_SIDE, 0), (material_layer(&pieces), MATERIALS_HEAD, MATERIAL_SIDE as usize, MATERIALS_LIST)] {
            let mut found = Vec::new();
            assert_eq!(read(&layer[head..], 0, side, &mut found).len(), behind, "all of the layer is read");
            assert_eq!(found, heights);
        }
    }
}
