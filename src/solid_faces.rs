//! The faces of a solid surface, made fit for the game's physics.
//!
//! A face only holds what stands on its front, the side from which its corners
//! run counter-clockwise. So the order of corners is never changed here, and
//! two faces that lie back to back both stay.
use std::collections::{HashMap, HashSet};

use glam::Vec3;

use crate::{Error, Result};

/// Points are in one place when they round to the same tenth of a millimetre.
const SAME_PLACE: f32 = 10_000.0;
/// The game's own surfaces have no thinner faces, in metres.
pub const THINNEST_FACE: f64 = 0.001;
/// Details this small may close where nothing else makes a thin face wider.
const SMALL_DETAIL: f64 = 0.03; // metres
/// Turning one pair can make the next one thin. Few ever need a third pass.
const TURN_PASSES: usize = 8;

/// Triangles and what each is made of.
#[derive(Clone, Debug, Default)]
pub struct Faces {
    pub points: Vec<Vec3>,
    pub triangles: Vec<[u32; 3]>,
    /// One for each triangle.
    pub materials: Vec<u32>,
}

fn sides<T: Copy>(face: &[T; 3]) -> [(T, T); 3] {
    [(face[0], face[1]), (face[1], face[2]), (face[2], face[0])]
}

impl Faces {
    /// Leave out faces that are collapsed, doubled or too thin, and close the
    /// gaps they would leave.
    pub fn tidy(points: &[Vec3], triangles: &[[u32; 3]], materials: &[u32]) -> Result<Faces> {
        if triangles.len() != materials.len() {
            return Err(Error::new("every triangle needs a material"));
        }
        if triangles.iter().flatten().any(|&i| i as usize >= points.len()) {
            return Err(Error::new("a triangle uses a point that is not there"));
        }
        if points.iter().any(|p| !p.is_finite()) {
            return Err(Error::new("a point is not a number"));
        }
        let mut faces = Faces { points: Vec::new(), triangles: triangles.to_vec(), materials: materials.to_vec() };
        faces.join_places(points)?;
        faces.join_short_sides(&(0..triangles.len()).collect::<Vec<_>>(), THINNEST_FACE);
        faces.drop_useless();
        faces.turn_thin_pairs();
        faces.join_short_sides(&faces.thin(), SMALL_DETAIL);
        faces.drop_useless();
        faces.drop_thin();
        faces.part_shared_sides()?;
        Ok(faces)
    }

    /// Make points in one place one point. A model has several at its
    /// texture's seams, and there a solid would come apart into pieces.
    fn join_places(&mut self, points: &[Vec3]) -> Result<()> {
        let mut numbers = HashMap::new();
        let mut new = Vec::with_capacity(points.len());
        for &point in points {
            let place = point.to_array().map(|v| (v * SAME_PLACE).round() as i64);
            let next = number(self.points.len())?;
            let number = *numbers.entry(place).or_insert(next);
            if number == next {
                self.points.push(point);
            }
            new.push(number);
        }
        self.triangles.iter_mut().flatten().for_each(|i| *i = new[*i as usize]);
        Ok(())
    }

    /// Where these faces have a side that is too short, make its ends one
    /// point. All faces there move along, so that no gap opens.
    fn join_short_sides(&mut self, faces: &[usize], too_short: f64) {
        let mut target: Vec<u32> = (0..self.points.len() as u32).collect();
        let last = |target: &[u32], mut i: u32| {
            while target[i as usize] != i {
                i = target[i as usize];
            }
            i
        };
        for &face in faces {
            for (a, b) in sides(&self.triangles[face]) {
                let (a, b) = (last(&target, a), last(&target, b));
                // measured between the points that stay, so that nothing drifts
                let length = self.points[a as usize].as_dvec3().distance(self.points[b as usize].as_dvec3());
                if length < too_short {
                    target[b as usize] = a;
                }
            }
        }
        self.triangles.iter_mut().flatten().for_each(|i| *i = last(&target, *i));
    }

    fn keep(&mut self, mut is_kept: impl FnMut(&[u32; 3]) -> bool) {
        let kept: Vec<bool> = self.triangles.iter().map(&mut is_kept).collect();
        let mut at = kept.iter();
        self.triangles.retain(|_| *at.next().unwrap_or(&true));
        let mut at = kept.iter();
        self.materials.retain(|_| *at.next().unwrap_or(&true));
    }

    /// Drop faces with a point twice, and all but one of those with the same
    /// points in the same order.
    fn drop_useless(&mut self) {
        let mut seen = HashSet::new();
        self.keep(|&[a, b, c]| {
            let is_collapsed = a == b || b == c || c == a;
            let from_lowest = if a < b && a < c { [a, b, c] } else if b < c { [b, c, a] } else { [c, a, b] };
            !is_collapsed && seen.insert(from_lowest)
        });
    }

    /// How far the nearest corner is from the side opposite to it, in metres.
    fn thickness(&self, face: &[u32; 3]) -> f64 {
        let [a, b, c] = face.map(|i| self.points[i as usize].as_dvec3());
        let longest = a.distance(b).max(b.distance(c)).max(c.distance(a));
        (b - a).cross(c - a).length() / longest.max(f64::MIN_POSITIVE)
    }

    fn thin(&self) -> Vec<usize> {
        (0..self.triangles.len()).filter(|&f| self.thickness(&self.triangles[f]) < THINNEST_FACE).collect()
    }

    /// The same face, its longest side first.
    fn from_longest_side(&self, face: [u32; 3]) -> [u32; 3] {
        let [a, b, c] = face;
        let length = |(a, b): (u32, u32)| self.points[a as usize].distance_squared(self.points[b as usize]);
        let [first, second, third] = sides(&face).map(length);
        if first >= second && first >= third {
            return face;
        }
        if second >= third { [b, c, a] } else { [c, a, b] }
    }

    /// A thin face has a corner that nearly lies on its longest side. Lead the
    /// face behind that side through the corner too, so both become wide.
    fn turn_thin_pairs(&mut self) {
        for _ in 0..TURN_PASSES {
            let thin = self.thin();
            if thin.is_empty() || !self.turn(&thin) {
                return;
            }
        }
    }

    /// Returns whether any face could be turned.
    fn turn(&mut self, thin: &[usize]) -> bool {
        let owners = self.owners();
        let mut turned = HashSet::new();
        for &face in thin {
            let [a, b, corner] = self.from_longest_side(self.triangles[face]);
            let Some(&behind) = owners.get(&(b, a)) else { continue };
            if turned.contains(&face) || turned.contains(&behind) {
                continue;
            }
            let Some(&far) = self.triangles[behind].iter().find(|&&i| i != a && i != b) else { continue };
            let pair = [[a, far, corner], [far, b, corner]];
            let is_wider = far != corner && pair.iter().all(|new| self.thickness(new) > self.thickness(&self.triangles[face]));
            if !is_wider {
                continue;
            }
            [self.triangles[face], self.triangles[behind]] = pair;
            self.materials[face] = self.materials[behind];
            turned.extend([face, behind]);
        }
        !turned.is_empty()
    }

    /// Which face has each side.
    fn owners(&self) -> HashMap<(u32, u32), usize> {
        self.triangles.iter().enumerate().flat_map(|(f, face)| sides(face).map(|side| (side, f))).collect()
    }

    /// What is still thin is a hair at a border or between faces that do not
    /// fit together. Without it a line of less than a millimetre is open.
    fn drop_thin(&mut self) {
        let thin: HashSet<usize> = self.thin().into_iter().collect();
        let mut number = 0..;
        self.keep(|_| number.next().is_none_or(|face| !thin.contains(&face)));
    }

    /// The game's surfaces never use a side twice the same way, so a face
    /// that would gets points of its own.
    fn part_shared_sides(&mut self) -> Result<()> {
        let mut used = HashSet::new();
        for face in &mut self.triangles {
            if sides(face).iter().any(|side| used.contains(side)) {
                let first = number(self.points.len() + 2)? - 2;
                self.points.extend(face.map(|i| self.points[i as usize]));
                *face = [first, first + 1, first + 2];
            }
            used.extend(sides(face));
        }
        Ok(())
    }
}

fn number(value: usize) -> Result<u32> {
    u32::try_from(value).map_err(|_| Error::new("a solid has too many points"))
}

/// How far a contact may lean at the side after each corner: the cosine of
/// half the angle for a side that points outward, and 1 for any other, where
/// it has to be straight away from the face. Faces meet where they share points.
pub fn edges(points: &[Vec3], faces: &[[u16; 3]]) -> Vec<f32> {
    let normals: Vec<Vec3> = faces
        .iter()
        .map(|face| {
            let [a, b, c] = face.map(|i| points[i as usize]);
            (b - a).cross(c - a).normalize_or_zero()
        })
        .collect();
    let owners: HashMap<(u16, u16), usize> = faces.iter().enumerate().flat_map(|(f, face)| sides(face).map(|side| (side, f))).collect();
    let lean = |face: usize, (from, to): (u16, u16)| {
        let Some(&other) = owners.get(&(to, from)) else { return 1.0 };
        let Some(&far) = faces[other].iter().find(|&&i| i != from && i != to) else { return 1.0 };
        let (a, b) = (normals[face], normals[other]);
        let is_outward = a.dot(points[far as usize] - points[from as usize]) < 0.0;
        if is_outward { ((1.0 + a.dot(b)) / 2.0).clamp(0.0, 1.0).sqrt() } else { 1.0 }
    };
    faces.iter().enumerate().flat_map(|(f, face)| sides(face).map(|side| lean(f, side))).collect()
}
