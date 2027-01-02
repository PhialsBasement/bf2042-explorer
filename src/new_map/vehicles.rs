//! Where the vehicles of a base appear.
//!
//! A base of the game's asks for a free place by the sort of
//! vehicle, and takes one with the highest priority. Without any
//! all of them appear at the base itself.
use glam::{Vec2, Vec3};
use rayon::prelude::*;

use super::depths::Face;
use super::plan::{Base, Park, Sea};
use super::stands::height_at;
use super::POINTER_SIZE;
use crate::{Error, Result};

/// The links from a base to the places for each sort.
const PLANES: Link = [0, 0, 0, 0, 0xb9, 0xf6, 0x63, 0x8a];
const HELICOPTERS: Link = [0, 0, 0, 0, 0x78, 0x10, 0x2e, 0x63];
const HEAVY: Link = [0, 0, 0, 0, 0xc2, 0x0c, 0xee, 0x3d];
const LIGHT: Link = [0, 0, 0, 0, 0x1f, 0xc0, 0x2f, 0x3e];
const AMPHIBIOUS: Link = [0, 0, 0, 0, 0xb9, 0xd1, 0x05, 0x2a];

type Link = [u8; POINTER_SIZE];

/// As the game has them: for what belongs there, and for what
/// comes there when all its own places are taken.
const FIRST: f32 = 100.0;
const SECOND: f32 = 1.0;

/// The game leaves this much room to other vehicles, in metres.
const APART: f32 = 8.0;
/// What one on the ground needs, in metres: room to each side
/// and above, and how much higher one side may be.
const ROOM: f32 = 4.0;
const TALL: f32 = 4.5;
const SLOPE: f32 = 2.0;
/// How far the ground may be from where the plan says.
const STEP: f32 = 3.0;
/// So that no wheel starts in the ground.
const ABOVE: f32 = 0.5;
/// Aircraft appear in flight and at speed. They need this much
/// room to each side and below, in metres.
const WINGS: f32 = 12.0;
const CLEARANCE: f32 = 20.0;
/// What swims needs this much water, in metres.
const DRAUGHT: f32 = 2.0;
const AROUND: usize = 8;

/// A place for a vehicle, which looks along `ahead`.
pub struct Spot {
    pub at: Vec3,
    pub ahead: Vec3,
    pub link: Link,
    pub priority: f32,
}

enum Needs {
    Ground,
    Air,
    Water,
}

/// The places of each base, checked against all that stands in
/// the map.
pub fn spots(bases: &[Base], faces: &[Face], sea: Option<&Sea>) -> Result<Vec<Vec<Spot>>> {
    bases.iter().enumerate().map(|(number, base)| {
        let sorts = [
            (&base.vehicles.planes, "planes", Needs::Air, PLANES, Some(HELICOPTERS)),
            (&base.vehicles.helicopters, "helicopters", Needs::Air, HELICOPTERS, Some(PLANES)),
            (&base.vehicles.heavy, "heavy", Needs::Ground, HEAVY, Some(LIGHT)),
            (&base.vehicles.light, "light", Needs::Ground, LIGHT, Some(HEAVY)),
            (&base.vehicles.amphibious, "amphibious", Needs::Water, AMPHIBIOUS, None),
        ];
        let mut out: Vec<Spot> = Vec::new();
        for (parks, name, needs, link, other) in sorts {
            for park in parks {
                let failed = |e: Error| Error::new(format!("base {}, {name} at {:?}: {e}", number + 1, park.at));
                let at = place(park, &needs, faces, sea).map_err(failed)?;
                if out.iter().any(|known| known.at.distance(at) > 0.0 && known.at.distance(at) < APART) {
                    return Err(failed(Error::new(format!("another vehicle is within {APART} m"))));
                }
                let ahead = ahead(park.facing);
                out.push(Spot { at, ahead, link, priority: FIRST });
                out.extend(other.map(|link| Spot { at, ahead, link, priority: SECOND }));
            }
        }
        Ok(out)
    }).collect()
}

/// Clockwise from the north, which is where z gets smaller.
fn ahead(degrees: f32) -> Vec3 {
    let (sin, cos) = degrees.to_radians().sin_cos();
    Vec3::new(sin, 0.0, -cos)
}

/// The heights of all there is at a few points of a circle.
fn heights(faces: &[Face], at: Vec3, radius: f32) -> Vec<Vec<f32>> {
    let side = |number: usize| Vec2::from_angle(std::f32::consts::TAU * number as f32 / AROUND as f32);
    let rings = [radius / 2.0, radius].into_iter().flat_map(|ring| (0..AROUND).map(move |number| side(number) * ring));
    let points: Vec<Vec2> = std::iter::once(Vec2::ZERO).chain(rings).map(|away| Vec2::new(at.x, at.z) + away).collect();
    let near: Vec<&Face> = faces.par_iter().filter(|[a, b, c]| {
        let (low, high) = (a.min(*b).min(*c), a.max(*b).max(*c));
        low.x <= at.x + radius && high.x >= at.x - radius && low.z <= at.z + radius && high.z >= at.z - radius
    }).collect();
    points.iter().map(|point| near.iter().filter_map(|face| height_at(face, *point)).collect()).collect()
}

fn place(park: &Park, needs: &Needs, faces: &[Face], sea: Option<&Sea>) -> Result<Vec3> {
    let at = Vec3::from(park.at);
    match needs {
        Needs::Ground => on_ground(faces, at),
        Needs::Air => {
            let highest = heights(faces, at, WINGS).into_iter().flatten().fold(f32::MIN, f32::max);
            if highest > at.y - CLEARANCE {
                return Err(Error::new(format!("it is {:.1} m above what is there, and aircraft need {CLEARANCE}", at.y - highest)));
            }
            Ok(at)
        }
        Needs::Water => {
            let highest = heights(faces, at, ROOM).into_iter().flatten().fold(f32::MIN, f32::max);
            match sea.filter(|sea| highest < sea.level - DRAUGHT) {
                Some(sea) => Ok(at.with_y(sea.level + ABOVE)),
                None => on_ground(faces, at),
            }
        }
    }
}

fn on_ground(faces: &[Face], at: Vec3) -> Result<Vec3> {
    let mut floors = Vec::new();
    for heights in heights(faces, at, ROOM) {
        let near = heights.iter().copied().filter(|height| (height - at.y).abs() <= STEP);
        let floor = near.reduce(f32::max).ok_or_else(|| Error::new("there is no ground at that height"))?;
        if heights.iter().any(|height| *height > floor && *height < floor + TALL) {
            return Err(Error::new("something is above it"));
        }
        floors.push(floor);
    }
    let (low, high) = floors.iter().fold((f32::MAX, f32::MIN), |(low, high), floor| (low.min(*floor), high.max(*floor)));
    if high - low > SLOPE {
        return Err(Error::new(format!("the ground there is {:.1} m higher on one side", high - low)));
    }
    Ok(at.with_y(high + ABOVE))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::new_map::plan::Vehicles;

    fn slab(height: f32, [west, north, east, south]: [f32; 4]) -> [Face; 2] {
        let at = |x: f32, z: f32| Vec3::new(x, height, z);
        [[at(west, north), at(east, south), at(east, north)], [at(west, north), at(west, south), at(east, south)]]
    }

    fn base(vehicles: Vehicles) -> Base {
        Base { at: [0.0, 20.0, 0.0], spawns: 1, zone: Vec::new(), vehicles, limits: Default::default() }
    }

    fn park(x: f32, y: f32) -> Park {
        Park { at: [x, y, 0.0], facing: 90.0 }
    }

    const GROUND: [f32; 4] = [-60.0, -60.0, 60.0, 60.0];

    #[test]
    fn vehicles_stand_on_the_ground_and_fly_above_it() {
        let vehicles = Vehicles { heavy: vec![park(0.0, 21.0)], planes: vec![park(30.0, 80.0)], ..Vehicles::default() };
        let spots = spots(&[base(vehicles)], &slab(20.0, GROUND), None).unwrap();
        let says: Vec<(f32, Link, f32)> = spots[0].iter().map(|spot| (spot.at.y, spot.link, spot.priority)).collect();
        assert_eq!(says, [(80.0, PLANES, 100.0), (80.0, HELICOPTERS, 1.0), (20.5, HEAVY, 100.0), (20.5, LIGHT, 1.0)]);
        assert!(spots[0][0].ahead.distance(Vec3::X) < 1e-5, "90 degrees is east");
    }

    #[test]
    fn what_swims_starts_on_the_water_or_the_shore() {
        let sea = Sea { level: 15.0, dry: None };
        let floor = [slab(5.0, [-60.0, -60.0, 0.0, 60.0]), slab(16.0, [0.0, -60.0, 60.0, 60.0])].concat();
        let vehicles = Vehicles { amphibious: vec![park(-30.0, 15.0), park(30.0, 16.0)], ..Vehicles::default() };
        let heights: Vec<f32> = spots(&[base(vehicles)], &floor, Some(&sea)).unwrap()[0].iter().map(|spot| spot.at.y).collect();
        assert_eq!(heights, [15.5, 16.5]);
    }

    #[test]
    fn a_vehicle_without_room_is_an_error() {
        let roof = [slab(20.0, GROUND), slab(23.0, GROUND)].concat();
        let heavy = |parks: Vec<Park>| Vehicles { heavy: parks, ..Vehicles::default() };
        let wrong = [
            (heavy(vec![park(0.0, 19.0)]), roof.as_slice(), "above it"),
            (heavy(vec![park(0.0, 60.0)]), &roof[..2], "no ground"),
            (heavy(vec![park(0.0, 20.0), park(5.0, 20.0)]), &roof[..2], "another vehicle"),
            (Vehicles { planes: vec![park(0.0, 30.0)], ..Vehicles::default() }, &roof[..2], "aircraft need"),
        ];
        for (vehicles, faces, says) in wrong {
            let error = spots(&[base(vehicles)], faces, None).err().expect(says).to_string();
            assert!(error.contains(says), "{error}");
        }
    }
}
