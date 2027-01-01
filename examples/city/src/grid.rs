//! The fixed grid that large things are cut on, in the game's axes: y up, whole metres, the same for models and collision.
use glam::{Quat, Vec3};

/// The source's city is moved this far north to lie in the middle of the map, in metres.
const MOVE_NORTH: f32 = -110.0;
/// And this far up, in metres: the game's terrain cannot be below 0, and has to lie under the sea floor.
/// Whole squares, so that the cuts stay where they are.
pub const RAISE: f32 = 2.0 * CELL[1];
/// Nothing lies farther out than this, in metres from the middle.
pub const WORLD_LIMIT: f32 = 2048.0;
/// Points of cut things lie on whole parts of this, in metres: a 16-bit float holds them exactly up to `REACH`.
pub const STEP: f32 = 1.0 / 32.0;
/// The farthest that a point may be from its pivot along an axis, in metres.
pub const REACH: f32 = 64.0;
/// The size of a square, east, up and south, in metres.
pub const CELL: [f32; 3] = [64.0, 128.0, 64.0];
/// Squares from the edge of the world to its middle, so that their numbers start at 0.
const MIDDLE: i32 = (WORLD_LIMIT / CELL[0]) as i32;

/// From the source's axes to the game's: z up becomes y up. A turn, so that faces keep their sides.
pub fn axes(at: Vec3) -> Vec3 {
    Vec3::new(at.x, at.z, -at.y)
}

pub fn place(at: Vec3) -> Vec3 {
    axes(at + Vec3::new(0.0, MOVE_NORTH, RAISE))
}

pub fn turn(turn: Quat) -> Quat {
    Quat::from_xyzw(turn.x, turn.z, -turn.y, turn.w)
}

pub fn round(at: Vec3) -> Vec3 {
    (at / STEP).round() * STEP
}

/// A square of the grid, by its number east, up and south.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct Cell(pub [i32; 3]);

impl Cell {
    /// Its middle, which is the pivot of what is in it.
    pub fn pivot(self) -> Vec3 {
        Vec3::from_array(std::array::from_fn(|axis| (self.0[axis] as f32 + if axis == 1 { 0.0 } else { 0.5 }) * CELL[axis]))
    }

    pub fn is_in_world(self) -> bool {
        [0, 2].iter().all(|&axis| (-MIDDLE..MIDDLE).contains(&self.0[axis]))
    }

    /// Such as `_31_40`, and with its floor when it is not the one at the ground.
    pub fn name(self) -> String {
        let [east, up, south] = self.0;
        let floor = match up {
            0 => String::new(),
            above if above > 0 => format!("_up{above}"),
            below => format!("_down{}", -below),
        };
        format!("_{}_{}{floor}", east + MIDDLE, south + MIDDLE)
    }

    /// Whether a point, measured from the pivot, is on a wall between two squares.
    pub fn is_on_wall(from_pivot: [f32; 3]) -> bool {
        (0..3).any(|axis| from_pivot[axis].abs() == CELL[axis] / 2.0)
    }
}

/// A point that can be cut from an edge.
pub trait Cut: Copy {
    fn at(&self) -> Vec3;
    /// The point this far along the edge to another, from 0 to 1, moved to `at`.
    fn between(&self, other: &Self, part: f32, at: Vec3) -> Self;
}

impl Cut for Vec3 {
    fn at(&self) -> Vec3 {
        *self
    }
    fn between(&self, _other: &Self, _part: f32, at: Vec3) -> Self {
        at
    }
}

fn order(a: Vec3, b: Vec3) -> std::cmp::Ordering {
    a.to_array().partial_cmp(&b.to_array()).unwrap_or(std::cmp::Ordering::Equal)
}

/// Where an edge crosses a wall. Both faces of the edge, and both sides of the wall, get the very same point.
fn cross<T: Cut>(a: &T, b: &T, axis: usize, wall: f32) -> T {
    let (a, b) = if order(a.at(), b.at()).is_gt() { (b, a) } else { (a, b) };
    let part = (wall - a.at()[axis]) / (b.at()[axis] - a.at()[axis]);
    let mut at = round(a.at().lerp(b.at(), part));
    at[axis] = wall;
    a.between(b, part, at)
}

/// The part of a polygon on one side of a wall.
fn keep<T: Cut>(polygon: &[T], axis: usize, wall: f32, is_above: bool) -> Vec<T> {
    let depth = |point: &T| if is_above { point.at()[axis] - wall } else { wall - point.at()[axis] };
    let mut kept = Vec::with_capacity(polygon.len() + 1);
    for (i, point) in polygon.iter().enumerate() {
        let next = &polygon[(i + 1) % polygon.len()];
        let (here, there) = (depth(point), depth(next));
        if here >= 0.0 {
            kept.push(*point);
        }
        if here * there < 0.0 {
            kept.push(cross(point, next, axis, wall));
        }
    }
    kept
}

/// The squares along an axis that a polygon reaches into. One that lies in a wall is in one of them only.
fn span<T: Cut>(polygon: &[T], axis: usize) -> std::ops::RangeInclusive<i32> {
    let shift = if axis == 1 { 0.5 } else { 0.0 };
    let number = |at: f32| at / CELL[axis] + shift;
    let low = polygon.iter().map(|p| number(p.at()[axis])).fold(f32::MAX, f32::min);
    let high = polygon.iter().map(|p| number(p.at()[axis])).fold(f32::MIN, f32::max);
    let first = low.floor() as i32;
    first..=(high.ceil() as i32 - 1).max(first)
}

/// Cuts a triangle of rounded points along the walls of the grid.
pub fn split<T: Cut>(triangle: [T; 3]) -> Vec<(Cell, Vec<T>)> {
    let mut parts = vec![([0; 3], triangle.to_vec())];
    for axis in 0..3 {
        let shift = if axis == 1 { 0.5 } else { 0.0 };
        let mut finer = Vec::new();
        for (cell, polygon) in parts {
            let numbers = span(&polygon, axis);
            let last = *numbers.end();
            // What is left is cut off wall by wall, so that both sides of a wall cut the very same edges.
            let mut left = polygon;
            for number in numbers {
                let wall = (number as f32 + 1.0 - shift) * CELL[axis];
                let (piece, rest) = if number < last { (keep(&left, axis, wall, false), keep(&left, axis, wall, true)) } else { (left, Vec::new()) };
                left = rest;
                let mut cell = cell;
                cell[axis] = number;
                if piece.len() >= 3 {
                    finer.push((cell, piece));
                }
            }
        }
        parts = finer;
    }
    parts.into_iter().map(|(cell, polygon)| (Cell(cell), polygon)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn area(polygon: &[Vec3]) -> f32 {
        (1..polygon.len() - 1).map(|i| (polygon[i] - polygon[0]).cross(polygon[i + 1] - polygon[0]).length() / 2.0).sum()
    }

    fn on_wall(parts: &[(Cell, Vec<Vec3>)], east: i32, wall: f32) -> BTreeSet<[i32; 3]> {
        let points = parts.iter().filter(|(cell, _)| cell.0[0] == east).flat_map(|(_, polygon)| polygon);
        points.filter(|p| p.x == wall).map(|p| (*p / STEP).as_ivec3().to_array()).collect()
    }

    #[test]
    fn both_sides_of_a_cut_have_the_same_points() {
        let road = [Vec3::new(-50.0, 0.0, 3.0), Vec3::new(90.0, 7.5, 11.0), Vec3::new(20.0, 2.0, 60.0)];
        let parts = split(road);
        let (west, east) = (on_wall(&parts, 0, CELL[0]), on_wall(&parts, 1, CELL[0]));
        assert!(!west.is_empty());
        assert_eq!(west, east);
    }

    #[test]
    fn a_cut_triangle_keeps_its_area() {
        let wall = [Vec3::new(-100.0, -70.0, 5.0), Vec3::new(130.0, 10.0, 5.0), Vec3::new(0.0, 150.0, 5.0)];
        let whole = area(&wall);
        let cut: f32 = split(wall).iter().map(|(_, polygon)| area(polygon)).sum();
        // A point moves by half a step at most, along walls of a few hundred metres.
        assert!((whole - cut).abs() < 10.0, "{whole} square metres became {cut}");
    }

    #[test]
    fn a_face_that_lies_in_a_wall_is_in_one_square_only() {
        let flat = [Vec3::new(64.0, 1.0, 1.0), Vec3::new(64.0, 9.0, 1.0), Vec3::new(64.0, 1.0, 9.0)];
        assert_eq!(split(flat).len(), 1);
    }

    #[test]
    fn nothing_in_a_square_is_out_of_reach() {
        let long = [Vec3::new(-900.0, -200.0, 3.0), Vec3::new(700.0, 300.0, 11.0), Vec3::new(20.0, 2.0, 600.0)];
        for (cell, polygon) in split(long) {
            assert!(polygon.iter().all(|p| (*p - cell.pivot()).abs().max_element() <= REACH));
        }
    }
}
