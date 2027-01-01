//! Models and pictures for objects that have none of their own.
use glam::{Vec2, Vec3};
use image::{Rgba, RgbaImage};

use crate::model::Model;

/// One picture covers a square this wide, in metres.
const TILE: f32 = 20.0;
const PICTURE_SIZE: u32 = 512;
const SQUARES: u32 = 8;
/// From 0 to 255.
pub const SMOOTHNESS: u8 = 40;

/// A closed box that stands on the middle of its lower side. It is cut into
/// tiles, so that the picture repeats.
pub fn tiled_box(size: Vec3) -> Model {
    cut_box(size, TILE)
}

/// The same box with as few faces as it can have.
pub fn plain_box(size: Vec3) -> Model {
    cut_box(size, f32::MAX)
}

fn cut_box(size: Vec3, tile: f32) -> Model {
    let mut out = Model::default();
    for axis in 0..3 {
        // the two directions along a side, in an order that faces outward
        let (along, across) = ((axis + 1) % 3, (axis + 2) % 3);
        let steps = |axis: usize| (size[axis] / tile).ceil().max(1.0) as u32;
        for is_high in [false, true] {
            for (i, j) in (0..steps(along)).flat_map(|i| (0..steps(across)).map(move |j| (i, j))) {
                side(&mut out, size, (axis, is_high), [i, j], [steps(along), steps(across)]);
            }
        }
    }
    out
}

/// One tile of a side.
fn side(out: &mut Model, size: Vec3, (axis, is_high): (usize, bool), tile: [u32; 2], steps: [u32; 2]) {
    let (along, across) = ((axis + 1) % 3, (axis + 2) % 3);
    let low = Vec3::new(-size.x / 2.0, 0.0, -size.z / 2.0);
    let first = out.positions.len() as u32;
    let mut normal = Vec3::ZERO;
    normal[axis] = if is_high { 1.0 } else { -1.0 };
    for corner in [[0, 0], [1, 0], [1, 1], [0, 1]] {
        let part = |i: usize| (tile[i] + corner[i]) as f32 / steps[i] as f32;
        let mut point = if is_high { low + size } else { low };
        point[along] = low[along] + size[along] * part(0);
        point[across] = low[across] + size[across] * part(1);
        let covered = |axis: usize, i: usize| size[axis] / steps[i] as f32 / TILE * corner[i] as f32;
        out.positions.push(point);
        out.normals.push(normal);
        out.uvs.push(Vec2::new(covered(along, 0), covered(across, 1)));
        out.influences.push(vec![(0, 1.0)]);
    }
    let faces = if is_high { [0, 1, 2, 0, 2, 3] } else { [0, 2, 1, 0, 3, 2] };
    out.indices.extend(faces.map(|corner| first + corner));
}

/// A grey grid, to see distances by.
pub fn grid() -> RgbaImage {
    let square = PICTURE_SIZE / SQUARES;
    RgbaImage::from_fn(PICTURE_SIZE, PICTURE_SIZE, |x, y| {
        let is_line = x == 0 || y == 0;
        let shade = if is_line { 230 } else if (x / square + y / square) % 2 == 0 { 120 } else { 90 };
        Rgba([shade, shade, shade, SMOOTHNESS])
    })
}
