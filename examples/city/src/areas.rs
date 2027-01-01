//! Splits the city by place into areas that each keep inside the game's limits.
use std::collections::{HashMap, HashSet};

use glam::Vec3;

/// Things in one area: models and pieces of ground. The game's packed numbers allow 2,046; the plan asks for 900.
pub const MOST_OBJECTS: usize = 900;
pub const MOST_PLACES: usize = 1000;
/// Bytes of collision in one area, as large as the largest of the game's own.
pub const MOST_SOLID: usize = 16 << 20;
/// No area is fuller than this, so that the real file has room to differ from the estimate.
const FULL: f32 = 0.95;

/// One thing that stands somewhere.
#[derive(Clone)]
pub struct Item {
    /// Which object it is; equal for copies.
    pub object: usize,
    pub at: Vec3,
    /// Bytes of its collision, counted once for all copies in an area.
    pub solid: usize,
}

fn is_too_full(items: &[Item]) -> bool {
    let mut copies: HashMap<usize, usize> = HashMap::new();
    let mut solid = 0;
    for item in items {
        let count = copies.entry(item.object).or_default();
        *count += 1;
        solid += if *count == 1 { item.solid } else { 0 };
    }
    let is_over = |value: usize, most: usize| value as f32 > FULL * most as f32;
    is_over(copies.len(), MOST_OBJECTS) || is_over(solid, MOST_SOLID) || copies.values().any(|c| is_over(*c, MOST_PLACES))
}

fn objects(items: &[Item]) -> usize {
    items.iter().map(|item| item.object).collect::<HashSet<_>>().len()
}

/// Cuts the items across the longer side until there are `count` areas with about as many objects each.
fn divide(mut items: Vec<Item>, count: usize) -> Vec<Vec<Item>> {
    if count < 2 || items.len() < 2 {
        return vec![items];
    }
    let low = items.iter().fold(Vec3::MAX, |low, item| low.min(item.at));
    let high = items.iter().fold(Vec3::MIN, |high, item| high.max(item.at));
    let is_wide = high.x - low.x > high.z - low.z;
    let along = |item: &Item| if is_wide { item.at.x } else { item.at.z };
    items.sort_by(|a, b| along(a).total_cmp(&along(b)));
    let first = count / 2;
    let (mut left, mut right) = (1, items.len() - 1);
    while left < right {
        let middle = (left + right) / 2;
        if objects(&items[..middle]) * (count - first) < objects(&items[middle..]) * first {
            left = middle + 1;
        } else {
            right = middle;
        }
    }
    let rest = items.split_off(left);
    let mut areas = divide(items, first);
    areas.extend(divide(rest, count - first));
    areas
}

/// As few areas as the limits allow.
pub fn split(items: Vec<Item>) -> Vec<Vec<Item>> {
    for count in 1..items.len() {
        let areas = divide(items.clone(), count);
        if !areas.iter().any(|area| is_too_full(area)) {
            return areas;
        }
    }
    vec![items]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_area_is_inside_the_limits_and_nothing_is_lost() {
        let count = 5000;
        let items: Vec<Item> = (0..count).map(|i| Item { object: i, at: Vec3::new((i * 37 % 4000) as f32, 0.0, (i * 91 % 3000) as f32), solid: 20_000 }).collect();
        let areas = split(items);
        assert_eq!(areas.iter().map(Vec::len).sum::<usize>(), count);
        assert!(areas.iter().all(|area| objects(area) <= MOST_OBJECTS && area.len() * 20_000 <= MOST_SOLID));
    }
}
