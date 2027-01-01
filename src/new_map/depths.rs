//! How high the ground under a map is: below all that can be stood on, and
//! close to it where nothing is under the streets.
use glam::{Vec2, Vec3, Vec3Swizzles};
use rayon::prelude::*;

/// From the middle of the world to its edge, in metres.
pub const REACH: f32 = 2048.0;
/// The size of a square, in metres.
const STEP: f32 = 4.0;
const SIDE: usize = (2.0 * REACH / STEP) as usize;
/// How far below everything it stays, in metres. The game hides what is behind
/// it by a picture of few rows, where ground close below a street is in front of
/// the houses a kilometre away.
const BELOW: f32 = 40.0;
/// The lowest room under a street is this far below the sea at most, in metres.
const DEEPEST_ROOM: f32 = 6.0;
/// Half the width of the widest bridge or pier, in squares. One can dive under
/// those. What is wider is land, and nobody gets to the sea floor under it.
const HALF_BRIDGE: usize = 6;
/// The ground stays below the lowest street in so many squares around. The game
/// hides what is behind it, and from afar it only has rough heights: where some
/// tower has no floor, a hill in it would spread out over the streets.
const AROUND: usize = 32;
/// Heights between two squares are mixed, so that each needs to be below its
/// neighbours too.
const MIXED: usize = 2;
/// Of a face's direction: walls are steeper, and nobody stands on them.
const WALL: f32 = 0.3;

pub type Face = [Vec3; 3];

/// The lowest and highest floor in each square.
struct Floors {
    low: Vec<f32>,
    /// The lowest of those that are not deep below the sea.
    dry: Vec<f32>,
    high: Vec<f32>,
}

impl Floors {
    fn none() -> Floors {
        Floors { low: vec![f32::MAX; SIDE * SIDE], dry: vec![f32::MAX; SIDE * SIDE], high: vec![f32::MIN; SIDE * SIDE] }
    }

    fn add(&mut self, face: &Face, deepest: f32) {
        let [a, b, c] = *face;
        let way = (b - a).cross(c - a).normalize_or_zero();
        if way.y.abs() < WALL {
            return;
        }
        let (low, high) = (a.min(b).min(c), a.max(b).max(c));
        // the height of the face's plane anywhere, kept within the face
        let height = |x: f32, z: f32| (a.y - (way.x * (x - a.x) + way.z * (z - a.z)) / way.y).clamp(low.y, high.y);
        for z in square(low.z)..=square(high.z) {
            for x in square(low.x)..=square(high.x) {
                let middle = Vec2::new(edge(x), edge(z)) + STEP / 2.0;
                let inside = depth_in(face, middle);
                // from a square's middle to its corner
                if inside < -STEP * std::f32::consts::FRAC_1_SQRT_2 {
                    continue;
                }
                let corners = [0.0, STEP].map(|dx| [0.0, STEP].map(|dz| height(edge(x) + dx, edge(z) + dz)));
                let bottom = corners.as_flattened().iter().copied().fold(f32::MAX, f32::min);
                let top = corners.as_flattened().iter().copied().fold(f32::MIN, f32::max);
                let i = z * SIDE + x;
                self.low[i] = self.low[i].min(bottom);
                if inside >= 0.0 {
                    self.high[i] = self.high[i].max(top);
                }
                if bottom > deepest {
                    self.dry[i] = self.dry[i].min(bottom);
                }
            }
        }
    }

    fn with(mut self, other: Floors) -> Floors {
        self.low.iter_mut().zip(other.low).for_each(|(mine, theirs)| *mine = mine.min(theirs));
        self.dry.iter_mut().zip(other.dry).for_each(|(mine, theirs)| *mine = mine.min(theirs));
        self.high.iter_mut().zip(other.high).for_each(|(mine, theirs)| *mine = mine.max(theirs));
        self
    }
}

/// How far a place is inside of a face, seen from above. Below 0 it is outside.
fn depth_in(face: &Face, place: Vec2) -> f32 {
    let [a, b, c] = face.map(|corner| corner.xz());
    let side = (b - a).perp_dot(c - a).signum();
    [(a, b), (b, c), (c, a)].map(|(from, to)| side * (to - from).normalize_or_zero().perp_dot(place - from)).into_iter().fold(f32::MAX, f32::min)
}

fn edge(square: usize) -> f32 {
    square as f32 * STEP - REACH
}

fn square(at: f32) -> usize {
    (((at + REACH) / STEP).floor().max(0.0) as usize).min(SIDE - 1)
}

/// The lowest (or highest) of the squares around each one.
fn spread(from: &[f32], squares: usize, pick: fn(f32, f32) -> f32) -> Vec<f32> {
    let along = |from: &[f32], step: usize| -> Vec<f32> {
        (0..SIDE * SIDE).into_par_iter().map(|i| {
            let place = if step == 1 { i % SIDE } else { i / SIDE };
            let (back, ahead) = (place.min(squares), (SIDE - 1 - place).min(squares));
            (i - back * step..=i + ahead * step).step_by(step).map(|k| from[k]).fold(from[i], pick)
        }).collect()
    };
    along(&along(from, 1), SIDE)
}

pub struct Depths(Vec<f32>);

impl Depths {
    /// `sea` is the height of the water, where a map has any.
    pub fn under(faces: &[Face], sea: Option<f32>) -> Depths {
        let deepest = sea.map_or(f32::MIN, |level| level - DEEPEST_ROOM);
        let parts = faces.par_chunks(faces.len().div_ceil(rayon::current_num_threads()).max(1));
        let floors = parts.map(|faces| {
            let mut floors = Floors::none();
            faces.iter().for_each(|face| floors.add(face, deepest));
            floors
        }).reduce(Floors::none, Floors::with);

        // open water has nothing above it
        let open: Vec<f32> = floors.high.iter().map(|&high| f32::from(u8::from(high != f32::MIN && sea.is_some_and(|level| high < level)))).collect();
        // narrow land is gone once its shores move in, and does not come back
        let inland: Vec<f32> = spread(&open, HALF_BRIDGE, f32::max).iter().map(|near_water| 1.0 - near_water).collect();
        // one less, as squares on the shore are partly water
        let land = spread(&inland, HALF_BRIDGE - 1, f32::max);
        let lowest = floors.low.iter().copied().fold(f32::MAX, f32::min);
        let streets: Vec<f32> = floors.dry.iter().zip(&land).map(|(&floor, &land)| if land > 0.0 { floor } else { f32::MAX }).collect();
        let street = spread(&streets, AROUND, f32::min);
        let heights = (0..SIDE * SIDE).map(|i| {
            let floor = if land[i] == 0.0 || floors.dry[i] == f32::MAX { floors.low[i] } else { floors.dry[i] };
            (if floor == f32::MAX { lowest } else { floor.min(street[i]) }) - BELOW
        }).collect::<Vec<_>>();
        Depths(spread(&heights, MIXED, f32::min))
    }

    /// The height at a place, mixed from the squares around it.
    pub fn at(&self, place: Vec2) -> f32 {
        let from = ((place + REACH) / STEP - 0.5).clamp(Vec2::ZERO, Vec2::splat((SIDE - 1) as f32));
        let (x, z) = (from.x as usize, from.y as usize);
        let (right, down) = ((x + 1).min(SIDE - 1), (z + 1).min(SIDE - 1));
        let part = from.fract();
        let row = |z: usize| self.0[z * SIDE + x] * (1.0 - part.x) + self.0[z * SIDE + right] * part.x;
        row(z) * (1.0 - part.y) + row(down) * part.y
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEA: f32 = 100.0;

    /// A flat floor from one corner to another.
    fn floor(west: f32, south: f32, east: f32, north: f32, height: f32) -> [Face; 2] {
        let at = |x, z| Vec3::new(x, height, z);
        [[at(west, south), at(east, north), at(east, south)], [at(west, south), at(west, north), at(east, north)]]
    }

    #[test]
    fn it_is_below_a_street_and_below_the_room_under_it() {
        let (street, room) = (110.0, 97.0);
        let faces = [floor(-400.0, -400.0, 400.0, 400.0, street), floor(-20.0, -20.0, 20.0, 20.0, room)].concat();
        let depths = Depths::under(&faces, Some(SEA));
        assert_eq!(depths.at(Vec2::new(200.0, 0.0)), street - BELOW);
        for corner in [Vec2::ZERO, Vec2::new(20.0, 20.0), Vec2::new(-20.0, 20.0)] {
            assert!(depths.at(corner) <= room - BELOW, "below the room at {corner}");
        }
    }

    #[test]
    fn the_sea_floor_counts_in_the_sea_and_under_bridges_but_not_under_land() {
        let (bed, land) = (50.0, 105.0);
        let all = floor(-500.0, -500.0, 500.0, 500.0, bed);
        let coast = floor(0.0, -500.0, 500.0, 500.0, land);
        let bridge = floor(-300.0, -10.0, 0.0, 10.0, land);
        let depths = Depths::under(&[all, coast, bridge].concat(), Some(SEA));
        assert_eq!(depths.at(Vec2::new(-200.0, 200.0)), bed - BELOW, "in the sea");
        assert_eq!(depths.at(Vec2::new(-200.0, 0.0)), bed - BELOW, "under the bridge");
        assert_eq!(depths.at(Vec2::new(200.0, 0.0)), land - BELOW, "under land");
        assert_eq!(depths.at(Vec2::new(16.0, 200.0)), land - BELOW, "under the beach");
    }

    #[test]
    fn it_does_not_fill_a_tower_that_has_no_floor() {
        let (street, roof) = (110.0, 400.0);
        let around = [floor(-400.0, -400.0, -20.0, 400.0, street), floor(20.0, -400.0, 400.0, 400.0, street)].concat();
        let depths = Depths::under(&[around, floor(-20.0, -400.0, 20.0, 400.0, roof).to_vec()].concat(), Some(SEA));
        assert_eq!(depths.at(Vec2::ZERO), street - BELOW);
    }

    #[test]
    fn water_beside_a_slanted_shore_is_open() {
        let (bed, land) = (50.0, 105.0);
        let at = |x, z| Vec3::new(x, land, z);
        // land to the south west of a line from corner to corner
        let shore = vec![[at(-500.0, -500.0), at(-500.0, 500.0), at(500.0, -500.0)]];
        let depths = Depths::under(&[floor(-500.0, -500.0, 500.0, 500.0, bed).to_vec(), shore].concat(), Some(SEA));
        for along in [-300.0, 0.0, 300.0] {
            assert_eq!(depths.at(Vec2::new(along + 4.0, 4.0 - along)), bed - BELOW, "in the water at {along}");
            assert_eq!(depths.at(Vec2::new(along - 30.0, -30.0 - along)), land - BELOW, "under land at {along}");
        }
    }

    #[test]
    fn a_wall_is_no_floor() {
        let at = Vec3::new;
        let wall = [at(0.0, 40.0, 0.0), at(50.0, 40.0, 0.0), at(50.0, 130.0, 0.0)];
        let faces = [floor(-100.0, -100.0, 100.0, 100.0, 110.0).to_vec(), vec![wall]].concat();
        assert_eq!(Depths::under(&faces, None).at(Vec2::new(25.0, 0.0)), 110.0 - BELOW);
    }
}
