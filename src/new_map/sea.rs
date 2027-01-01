//! The sea of a map: flat surfaces from edge to edge of the world, with the
//! stock map's ocean shader and its waves.
use super::level::{Linked, LINKS_AT, LINK_SIZE, LINK_KIND_AT};
use super::plan;
use super::{id_of, is_a, Files, FOLDER, POINTER_SIZE};
use crate::ebx_write::Draft;
use crate::{Error, Result};

const SURFACE: &str = "WaterSurfaceEntityData";
/// The stock map's file with the waves.
const WAVES: &str = "water_large_schematic";
/// From the middle of the world, in metres. Some of the game's maps reach as far.
const REACH: f32 = 4096.0;

// where a surface has these
const TRANSFORM_AT: usize = 32;
const HALF_WIDTH_AT: usize = 176;
const HALF_DEPTH_AT: usize = 184;
/// What may find its way over it, which needs files that the match has not.
const PATHS_AT: usize = 144;

#[derive(Default)]
pub struct Sea {
    /// Each with the file that it is in.
    pub objects: Vec<(Draft, usize)>,
    /// From surfaces to their waves, by the numbers of the objects above. The
    /// game does not draw a surface without waves.
    pub links: Vec<Linked>,
}

pub fn make(files: &Files, sea: &plan::Sea) -> Result<Sea> {
    let stock = files.open(&format!("{FOLDER}/water_large"))?;
    let surface = (0..stock.len()).find(|&object| is_a(&stock, object, SURFACE)).ok_or_else(|| Error::new("the stock map has no water"))?;
    let waves = waves_of(files, &stock, surface)?;
    let mut out = Sea::default();
    for &(object, _) in &waves {
        out.objects.push((files.open(&format!("{FOLDER}/{WAVES}"))?, object));
    }
    for (number, part) in parts(sea.dry).into_iter().enumerate() {
        let mut file = files.open(&format!("{FOLDER}/water_large"))?;
        // each part needs components of its own
        file.set_guid(id_of(&format!("sea {number}")));
        place(&mut file, surface, sea.level, part)?;
        let links = waves.iter().enumerate().map(|(to, &(_, kind))| Linked { from: out.objects.len(), to, kind });
        out.links.extend(links);
        out.objects.push((file, surface));
    }
    Ok(out)
}

/// The stock map's waves of a surface, each with the kind of its link.
fn waves_of(files: &Files, stock: &Draft, surface: usize) -> Result<Vec<(usize, [u8; POINTER_SIZE])>> {
    let world = files.open(&format!("{FOLDER}/content_large"))?;
    let waves = files.open(&format!("{FOLDER}/{WAVES}"))?;
    let surface = stock.object_guid(surface).map(|id| (stock.guid(), id));
    let (start, count) = world.list(world.at(0)? + LINKS_AT)?;
    let mut out = Vec::new();
    for at in (0..count).map(|row| start + LINK_SIZE * row) {
        if surface.is_none() || world.imported(at) != surface {
            continue;
        }
        let Some((file, id)) = world.imported(at + POINTER_SIZE) else { continue };
        if file != waves.guid() {
            continue;
        }
        let object = (0..waves.len()).find(|&object| waves.object_guid(object) == Some(id)).ok_or_else(|| Error::new("the water's waves are missing"))?;
        out.push((object, crate::bytes::array(world.read(at + LINK_KIND_AT, POINTER_SIZE)?, 0)?));
    }
    if out.is_empty() {
        return Err(Error::new("the stock map's water has no waves"));
    }
    Ok(out)
}

/// The sea around the dry place, as the lowest x and z of each part and the highest.
fn parts(dry: Option<[f32; 4]>) -> Vec<[f32; 4]> {
    let Some([west, south, east, north]) = dry else { return vec![[-REACH, -REACH, REACH, REACH]] };
    vec![[-REACH, -REACH, REACH, south], [-REACH, north, REACH, REACH], [-REACH, south, west, north], [east, south, REACH, north]]
}

fn place(file: &mut Draft, surface: usize, level: f32, [west, south, east, north]: [f32; 4]) -> Result<()> {
    let at = file.at(surface)?;
    let (width, depth) = (east - west, north - south);
    let middle = [(west + east) / 2.0, level, (south + north) / 2.0, 0.0];
    let transform = [[width, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, depth, 0.0], middle];
    file.put(at + TRANSFORM_AT, bytemuck::bytes_of(&transform))?;
    file.put(at + HALF_WIDTH_AT, &(width / 2.0).to_le_bytes())?;
    file.put(at + HALF_DEPTH_AT, &(depth / 2.0).to_le_bytes())?;
    file.keep_rows(at + PATHS_AT, POINTER_SIZE, &|_, _| false)
}
