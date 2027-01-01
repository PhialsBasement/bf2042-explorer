//! Keeps a large map within what the game can draw. Every surface of every mesh
//! in view is a draw of its own, and takes its share of a table that the game
//! has one of for each frame. The client crashed on a city that filled it.
//!
//! What is too small to make out from where a level of detail begins gets plain
//! colours there, and all such surfaces of a mesh become a single one.
use std::collections::HashMap;

use glam::{Vec2, Vec3};
use image::{Rgba, RgbaImage};
use rayon::prelude::*;

use crate::city_model::{Detailed, Paint};
use crate::material::Surface;
use crate::model::Model;
use crate::{Error, Result};

/// The picture that has all plain colours. It is made, not read.
pub const PLAIN: &str = "plain colours";
/// Steps in each of red, green and blue.
const STEPS: u32 = 16;
/// Colours in a row of the picture.
const ROW: u32 = 64;
/// Each colour fills one block of the picture's format, so none runs into the next.
const CELL: u32 = 4;
const SIDE: u32 = ROW * CELL;
/// How wide a surface has to be to keep its picture, in metres, at each level
/// after the first: a twentieth of the distance where that begins, and a tenth at
/// the last, which most of the map has.
const MADE_OUT: [f32; LEVELS - 1] = [4.0, 8.0, 16.0, 60.0];
/// What covers less than this of its own picture is left out instead.
const MOSTLY_HOLES: f32 = 0.5;
/// More would leave too little of the game's room for meshes to the near ones.
const LEVELS: usize = 5;

/// A picture from far away: its colour, and how much of it is there.
#[derive(Clone, Copy)]
pub struct Mean {
    pub colour: [u8; 3],
    pub cover: f32,
}

pub fn plain() -> Paint {
    Paint { kind: "solid".to_owned(), colour: PLAIN.to_owned(), normal: None, shine: None, glow: None }
}

pub fn picture() -> RgbaImage {
    RgbaImage::from_fn(SIDE, SIDE, |x, y| {
        let number = y / CELL * ROW + x / CELL;
        let step = |at: u32| (number / STEPS.pow(at) % STEPS * 255 / (STEPS - 1)) as u8;
        Rgba([step(0), step(1), step(2), 255])
    })
}

/// Where the picture has the colour that is nearest to this one.
fn place_of(colour: [u8; 3]) -> Vec2 {
    let step = |byte: u8| (u32::from(byte) * (STEPS - 1) + 127) / 255;
    let number = step(colour[0]) + step(colour[1]) * STEPS + step(colour[2]) * STEPS * STEPS;
    (Vec2::new((number % ROW) as f32, (number / ROW) as f32) + 0.5) / ROW as f32
}

fn surface_of(model: &Model) -> f32 {
    let corner = |index: u32| model.positions[index as usize];
    model.indices.as_chunks().0.iter().map(|&[a, b, c]: &[u32; 3]| (corner(b) - corner(a)).cross(corner(c) - corner(a)).length() / 2.0).sum()
}

fn add_plain(to: &mut Model, part: &Model, colour: [u8; 3]) {
    let start = to.positions.len() as u32;
    to.positions.extend(&part.positions);
    to.normals.extend(&part.normals);
    to.influences.extend(part.influences.iter().cloned());
    to.uvs.resize(to.positions.len(), place_of(colour));
    to.indices.extend(part.indices.iter().map(|index| index + start));
}

/// Take out what has less surface than `least`, and give it back as one part in
/// plain colours. Something always stays: the game needs it.
fn take_small(level: &mut [Model], paints: &[Paint], least: f32, means: &HashMap<Paint, Mean>) -> Result<Model> {
    let mut all = Model::default();
    let (mut small, mut stays) = (Vec::new(), false);
    for (number, paint) in paints.iter().enumerate().filter(|(number, _)| !level[*number].indices.is_empty()) {
        let mean = means.get(paint).ok_or_else(|| Error::new(format!("{} has no colour", paint.colour)))?;
        let is_small = surface_of(&level[number]) < least;
        stays |= !is_small || mean.cover >= MOSTLY_HOLES;
        if is_small {
            small.push((number, mean));
        }
    }
    if !stays {
        return Ok(all);
    }
    for (number, mean) in small {
        let part = std::mem::take(&mut level[number]);
        if mean.cover >= MOSTLY_HOLES {
            add_plain(&mut all, &part, mean.colour);
        }
    }
    Ok(all)
}

/// Give a model all levels, with plain colours for what nobody can make out.
pub fn simplify(model: &mut Detailed, means: &HashMap<Paint, Mean>) -> Result<()> {
    let last = model.levels.last().cloned().ok_or_else(|| Error::new("a model has no levels"))?;
    model.levels.resize(LEVELS, last);
    let plain_at = model.paints.len();
    for (level, width) in model.levels[1..].iter_mut().zip(MADE_OUT) {
        let all = take_small(level, &model.paints, width.powi(2), means)?;
        level.push(all);
    }
    model.levels[0].push(Model::default());
    if model.levels.iter().all(|level| level[plain_at].indices.is_empty()) {
        model.levels.iter_mut().for_each(|level| level.truncate(plain_at));
        return Ok(());
    }
    model.paints.push(plain());
    Ok(())
}

/// What a mesh takes of the table at each level, and where those begin.
pub struct Cost {
    pub levels: Vec<u32>,
    /// From its middle, in metres, for each level after the first.
    pub begins: Vec<f32>,
}

/// How many entries of the table drawing a surface takes, shadows with it: the
/// textures that the game's shaders for it read, and two for its place.
fn entries(surface: Surface) -> u32 {
    const PLACE: u32 = 2;
    const SHADOW_PASSES: u32 = 4;
    let holed = SHADOW_PASSES * (PLACE + 1) + PLACE + 1;
    match surface {
        Surface::Solid | Surface::Glass => 19 + PLACE,
        Surface::Glow => 20 + PLACE,
        Surface::Cutout => 19 + PLACE + holed,
        Surface::GlowWithHoles => 20 + PLACE + holed,
        Surface::Leaves => 2 + PLACE + holed,
        Surface::Decal => 3 + PLACE,
    }
}

impl Cost {
    pub fn of(levels: &[Vec<Model>], surfaces: &[Surface], begins: Vec<f32>) -> Cost {
        const SOLID_SHADOWS: u32 = 4 * 2;
        let level = |parts: &Vec<Model>| {
            let drawn = parts.iter().zip(surfaces).filter(|(part, _)| !part.indices.is_empty());
            SOLID_SHADOWS + drawn.map(|(_, surface)| entries(*surface)).sum::<u32>()
        };
        Cost { levels: levels.iter().map(level).collect(), begins }
    }

    fn from(&self, distance: f32) -> u32 {
        let level = self.begins.iter().filter(|begin| distance >= **begin).count();
        self.levels[level.min(self.levels.len() - 1)]
    }
}

/// The most that any place in the map takes, seen all around: a player who
/// turns has less, and never more. `meshes` has the places of each.
pub fn heaviest(meshes: &[(Cost, Vec<Vec3>)]) -> u32 {
    const STEP: f32 = 64.0;
    let mut eyes: Vec<[i32; 3]> = meshes.iter().flat_map(|(_, places)| places).map(|at| (*at / STEP).round().as_ivec3().to_array()).collect();
    eyes.sort_unstable();
    eyes.dedup();
    let seen = |eye: &[i32; 3]| {
        let eye = Vec3::from(eye.map(|at| at as f32 * STEP));
        // copies of a mesh at one level are drawn together
        let of = |(cost, places): &(Cost, Vec<Vec3>)| {
            let mut levels: Vec<u32> = places.iter().map(|at| cost.from(at.distance(eye))).collect();
            levels.sort_unstable();
            levels.dedup();
            levels.iter().sum::<u32>()
        };
        meshes.iter().map(of).sum()
    };
    eyes.par_iter().map(seen).max().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A flat square, `side` metres wide.
    fn square(side: f32) -> Model {
        let at = |x: f32, z: f32| Vec3::new(x * side, 0.0, z * side);
        Model {
            positions: vec![at(0.0, 0.0), at(1.0, 0.0), at(1.0, 1.0), at(0.0, 1.0)],
            normals: vec![Vec3::Y; 4],
            uvs: vec![Vec2::ZERO; 4],
            influences: vec![vec![(0, 1.0)]; 4],
            indices: vec![0, 1, 2, 0, 2, 3],
            ..Model::default()
        }
    }

    fn paint(name: &str) -> Paint {
        Paint { colour: name.to_owned(), ..plain() }
    }

    #[test]
    fn the_picture_has_each_colour_where_it_says() {
        let picture = picture();
        let most_off = 255 / (STEPS as i32 - 1) / 2 + 1;
        for colour in [[0, 0, 0], [255, 255, 255], [200, 90, 30], [17, 130, 240]] {
            let at = place_of(colour) * SIDE as f32;
            let found = picture.get_pixel(at.x as u32, at.y as u32).0;
            assert!((0..3).all(|i| (i32::from(found[i]) - i32::from(colour[i])).abs() <= most_off), "{colour:?} became {found:?}");
        }
    }

    #[test]
    fn only_what_is_too_small_to_make_out_gets_a_plain_colour() {
        let (wall, sign, fence) = (30.0, 2.0, 2.0);
        let mut model = Detailed { paints: vec![paint("wall"), paint("sign"), paint("fence")], levels: vec![vec![square(wall), square(sign), square(fence)]] };
        let mean = |cover| Mean { colour: [200, 90, 30], cover };
        let means = HashMap::from([(paint("wall"), mean(1.0)), (paint("sign"), mean(1.0)), (paint("fence"), mean(0.1))]);
        simplify(&mut model, &means).unwrap();
        let faces = |level: usize| model.levels[level].iter().map(|part| part.indices.len() / 3).collect::<Vec<_>>();
        assert_eq!(model.paints.len(), 4);
        assert_eq!(faces(0), [2, 2, 2, 0], "all is as it was up close");
        assert_eq!(faces(1), [2, 0, 0, 2], "the sign is plain and the fence is gone");
        assert_eq!(faces(4), [0, 0, 0, 2 + 2], "a wall of 30 m cannot be made out 600 m away");
    }

    #[test]
    fn a_view_takes_the_level_of_each_mesh_that_is_seen_there() {
        let cost = |near, far| Cost { levels: vec![near, far], begins: vec![100.0] };
        let (here, away) = (Vec3::ZERO, Vec3::X * 640.0);
        let meshes = [(cost(50, 5), vec![here]), (cost(30, 3), vec![away])];
        assert_eq!(heaviest(&meshes), 50 + 3);
    }
}
