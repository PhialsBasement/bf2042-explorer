//! Where bots can vault a wall, climb a ledge or drop from
//! one: between outer sides of areas that face each other,
//! with nothing solid in the way.
use std::collections::HashMap;

use glam::{Vec2, Vec3};
use rayon::prelude::*;

use super::depths::Face;
use crate::navmesh::{Area, Landing, Leap};

/// What a sort of leap may be like, in metres. The limits
/// are those that hold for all leaps of the stock meshes.
pub struct Rule {
    pub drop: (f32, f32),
    pub gap: f32,
    pub both_ways: bool,
}

/// How somebody leaps, in metres.
pub struct Leaper {
    /// Each sort, in the order of the game's list.
    pub rules: &'static [Rule],
    pub tall: f32,
    /// How high above the upper place one may pass.
    pub heights: &'static [f32],
    /// From the lower place to where one has to get over.
    pub climb: f32,
}

/// How much of both sides is beside each other.
const WIDTH: f32 = 0.5;
pub const WIDEST: f32 = 10.0;
const NEAREST: f32 = 0.2;
/// How much the sides face each other, as a cosine.
const FACING: f32 = -0.6;
/// What is this close to the ground is no obstacle.
const ABOVE_GROUND: f32 = 0.3;
/// Nobody leaps to where a few areas lead as well.
const FEW: usize = 5;
/// Where along a leap the way has to be free.
const ALONG: [f32; 3] = [0.15, 0.5, 0.85];
const BOX: f32 = 4.0;

struct Side {
    area: usize,
    side: usize,
    ends: [Vec3; 2],
    /// Away from the area.
    out: Vec2,
}

fn flat(at: Vec3) -> Vec2 {
    Vec2::new(at.x, at.z)
}

fn open_sides(areas: &[Area]) -> Vec<Side> {
    let of = |(number, area): (usize, &Area)| {
        let count = area.corners.len();
        let open = (0..count).filter(|&side| area.beside[side].is_none());
        open.filter_map(|side| {
            let ends = [area.corners[side], area.corners[(side + 1) % count]];
            let way = flat(ends[1] - ends[0]);
            let out = Vec2::new(-way.y, way.x).try_normalize()?;
            (way.length() >= WIDTH).then_some(Side { area: number, side, ends, out })
        }).collect::<Vec<_>>()
    };
    areas.par_iter().enumerate().flat_map_iter(of).collect()
}

fn boxes(low: Vec2, high: Vec2) -> impl Iterator<Item = (i32, i32)> {
    let place = |metres: f32| (metres / BOX).floor() as i32;
    (place(low.x)..=place(high.x)).flat_map(move |x| (place(low.y)..=place(high.y)).map(move |z| (x, z)))
}

/// Whether a line from one place to another meets a face.
fn is_hit([a, b, c]: &Face, from: Vec3, to: Vec3) -> bool {
    let (way, one, other) = (to - from, *b - *a, *c - *a);
    let across = way.cross(other);
    let whole = one.dot(across);
    if whole.abs() < 1e-9 {
        return false;
    }
    let off = from - *a;
    let first = off.dot(across) / whole;
    let turned = off.cross(one);
    let second = way.dot(turned) / whole;
    first >= 0.0 && second >= 0.0 && first + second <= 1.0 && (0.0..=1.0).contains(&(other.dot(turned) / whole))
}

/// The height that one can get over the gap at, above the
/// upper place, if there is one.
fn way_over(leaper: &Leaper, near: &[&Face], from: Vec3, to: Vec3) -> Option<f32> {
    let is_free = |from: Vec3, to: Vec3| !near.iter().any(|face| is_hit(face, from, to));
    leaper.heights.iter().copied().find(|height| {
        let (low, high) = (from.y + height, from.y + height + leaper.tall);
        let over = [low, (low + high) / 2.0, high];
        over.iter().all(|&y| is_free(from.with_y(y), to.with_y(y)))
            && is_free(from + Vec3::Y * ABOVE_GROUND, from.with_y(high))
            && is_free(to + Vec3::Y * ABOVE_GROUND, to.with_y(high))
    })
}

/// Whether a few steps lead from one area to the other.
fn is_close(areas: &[Area], from: usize, to: usize) -> bool {
    let mut seen = vec![from];
    let mut first = 0;
    for _ in 0..FEW {
        let last = seen.len();
        for i in first..last {
            for &next in areas[seen[i]].beside.iter().flatten() {
                if !seen.contains(&next) {
                    seen.push(next);
                }
            }
        }
        first = last;
    }
    seen.contains(&to)
}

/// The leap from one side to a lower one, if there is one.
fn between<'a>(leaper: &Leaper, areas: &[Area], solid: &(dyn Fn(Vec3) -> &'a [Face] + Sync), from: &Side, to: &Side) -> Option<Leap> {
    if from.area == to.area || from.out.dot(to.out) > FACING {
        return None;
    }
    // the part where both are beside each other
    let start = flat(from.ends[0]);
    let way = flat(from.ends[1]) - start;
    let long = way.length();
    let way = way / long;
    let [one, other] = to.ends.map(|end| (flat(end) - start).dot(way));
    let (low, high) = (one.min(other).max(0.0), one.max(other).min(long));
    if high - low < WIDTH {
        return None;
    }
    let (middle, half) = ((low + high) / 2.0, ((high - low) / 2.0).min(WIDEST / 2.0));
    let (low, high) = (middle - half, middle + half);
    let on_to = |along: f32| (along - one) / (other - one);
    let at = |along: f32| (from.ends[0].lerp(from.ends[1], along / long), to.ends[0].lerp(to.ends[1], on_to(along)));
    let (upper, lower) = at(middle);
    let (drop, gap) = (upper.y - lower.y, flat(lower - upper).dot(from.out));
    // of two as high as each other, one goes first
    if drop < 0.0 || (drop == 0.0 && from.area > to.area) || gap < NEAREST {
        return None;
    }
    let sort = leaper.rules.iter().position(|rule| (rule.drop.0..rule.drop.1).contains(&drop) && gap <= rule.gap)?;
    if is_close(areas, from.area, to.area) {
        return None;
    }

    let box_low = upper.min(lower).min(at(low).0).min(at(high).0) - Vec3::splat(1.0);
    let box_high = upper.max(lower).max(at(low).0).max(at(high).0) + Vec3::new(1.0, leaper.tall + 2.0, 1.0);
    let near: Vec<&Face> = solid(upper).iter().filter(|[a, b, c]| {
        let (face_low, face_high) = (a.min(*b).min(*c), a.max(*b).max(*c));
        face_low.cmple(box_high).all() && face_high.cmpge(box_low).all()
    }).collect();
    let mut highest = 0.0_f32;
    for part in ALONG {
        let (upper, lower) = at(low + (high - low) * part);
        highest = highest.max(way_over(leaper, &near, upper, lower)?);
    }
    let [start, end] = [on_to(low), on_to(high)].map(|along| along.clamp(0.0, 1.0));
    Some(Leap {
        from: Landing { area: from.area, side: from.side, start: (low / long).clamp(0.0, 1.0), end: (high / long).clamp(0.0, 1.0) },
        to: Landing { area: to.area, side: to.side, start: start.min(end), end: start.max(end) },
        both_ways: leaper.rules[sort].both_ways && drop + highest <= leaper.climb,
        sort: sort as u32,
    })
}

/// `solid` gives all that is solid around a place, as far
/// as a leap can reach.
pub fn find<'a>(leaper: &Leaper, areas: &[Area], solid: &(dyn Fn(Vec3) -> &'a [Face] + Sync)) -> Vec<Leap> {
    let sides = open_sides(areas);
    let widest = leaper.rules.iter().map(|rule| rule.gap).fold(0.0, f32::max);
    let mut places: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    for (number, side) in sides.iter().enumerate() {
        let [a, b] = side.ends.map(flat);
        boxes(a.min(b), a.max(b)).for_each(|at| places.entry(at).or_default().push(number));
    }
    sides.par_iter().flat_map_iter(|from| {
        let [a, b] = from.ends.map(flat);
        let [c, d] = [a, b].map(|end| end + from.out * widest);
        let mut near: Vec<usize> = boxes(a.min(b).min(c).min(d), a.max(b).max(c).max(d)).filter_map(|at| places.get(&at)).flatten().copied().collect();
        near.sort_unstable();
        near.dedup();
        near.into_iter().filter_map(|to| between(leaper, areas, solid, from, &sides[to])).collect::<Vec<_>>()
    }).collect()
}
