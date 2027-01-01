//! Where soldiers can appear around a flag.
use glam::{Vec2, Vec3};

use super::depths::Face;

/// From the flag, in metres.
const NEAREST: f32 = 6.0;
const FARTHEST: f32 = 45.0;
const BETWEEN: f32 = 3.0;
/// How much higher or lower than the flag, in metres.
const STEP: f32 = 3.0;
/// What a soldier needs: this much room above the ground, and ground as flat as
/// this so far to each side.
const HEIGHT: f32 = 2.2;
const WIDTH: f32 = 0.7;
const FLAT: f32 = 0.35;
/// Floors are as steep as this at most.
const WALL: f32 = 0.5;

/// Where a face is above or below a place.
pub(super) fn height_at(face: &Face, place: Vec2) -> Option<f32> {
    let [a, b, c] = *face;
    let (ab, ac, ap) = (b - a, c - a, place - Vec2::new(a.x, a.z));
    let whole = ab.x * ac.z - ac.x * ab.z;
    if whole.abs() < f32::EPSILON {
        return None;
    }
    let (along, across) = ((ap.x * ac.z - ac.x * ap.y) / whole, (ab.x * ap.y - ap.x * ab.z) / whole);
    (along >= 0.0 && across >= 0.0 && along + across <= 1.0).then(|| a.y + along * ab.y + across * ac.y)
}

/// The floor that a soldier could stand on here, near some height.
fn floor(faces: &[&Face], place: Vec2, near: f32) -> Option<f32> {
    let heights: Vec<(f32, bool)> = faces.iter().filter_map(|face| {
        let [a, b, c] = **face;
        Some((height_at(face, place)?, (b - a).cross(c - a).normalize_or_zero().y.abs() >= WALL))
    }).collect();
    let floor = heights.iter().filter(|(height, is_flat)| *is_flat && (height - near).abs() <= STEP).map(|(height, _)| *height).min_by(|a, b| (a - near).abs().total_cmp(&(b - near).abs()))?;
    let is_free = heights.iter().all(|(height, _)| *height <= floor + FLAT || *height >= floor + HEIGHT);
    is_free.then_some(floor)
}

fn is_near(face: &Face, at: Vec3) -> bool {
    let (low, high) = (face[0].min(face[1]).min(face[2]), face[0].max(face[1]).max(face[2]));
    let reach = FARTHEST + WIDTH;
    low.x <= at.x + reach && high.x >= at.x - reach && low.z <= at.z + reach && high.z >= at.z - reach
}

/// Up to `count` places around a flag, spread over all sides.
pub fn around(faces: &[Face], flag: Vec3, count: usize) -> Vec<Vec3> {
    let near: Vec<&Face> = faces.iter().filter(|face| is_near(face, flag)).collect();
    let rings = ((FARTHEST - NEAREST) / BETWEEN) as usize;
    let mut found: Vec<Vec3> = Vec::new();
    for ring in 0..=rings {
        let radius = NEAREST + BETWEEN * ring as f32;
        let places = (std::f32::consts::TAU * radius / BETWEEN) as usize;
        for number in 0..places {
            let side = Vec2::from_angle(std::f32::consts::TAU * number as f32 / places as f32);
            let place = Vec2::new(flag.x, flag.z) + side * radius;
            let Some(height) = floor(&near, place, flag.y) else { continue };
            let sides = [Vec2::X, Vec2::Y, Vec2::NEG_X, Vec2::NEG_Y];
            if sides.iter().all(|side| floor(&near, place + *side * WIDTH, height).is_some_and(|beside| (beside - height).abs() <= FLAT)) {
                found.push(Vec3::new(place.x, height, place.y));
            }
        }
    }
    let every = found.len().div_ceil(count.max(1)).max(1);
    found.into_iter().step_by(every).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn floor_at(height: f32, reach: f32) -> [Face; 2] {
        let at = |x: f32, z: f32| Vec3::new(x * reach, height, z * reach);
        [[at(-1.0, -1.0), at(1.0, 1.0), at(1.0, -1.0)], [at(-1.0, -1.0), at(-1.0, 1.0), at(1.0, 1.0)]]
    }

    #[test]
    fn soldiers_stand_on_open_ground_around_the_flag() {
        let places = around(&floor_at(20.0, 60.0), Vec3::new(0.0, 20.0, 0.0), 16);
        assert!((12..=16).contains(&places.len()), "{}", places.len());
        assert!(places.iter().all(|place| place.y == 20.0 && place.with_y(0.0).length() >= NEAREST - 0.01));
    }

    #[test]
    fn nobody_appears_where_the_ceiling_is_low_or_there_is_no_ground() {
        let low_room = [floor_at(20.0, 60.0), floor_at(21.5, 60.0)].concat();
        assert!(around(&low_room, Vec3::new(0.0, 20.0, 0.0), 16).is_empty(), "a room of 1.5 m");
        assert!(around(&[], Vec3::ZERO, 16).is_empty(), "no ground");
    }
}
