//! The game's trees of boxes, which find what a bullet or a foot touches.
//!
//! A tree over n things has n - 1 nodes of 8 bytes. Node i leads to nodes
//! 2i + 1 and 2i + 2, and the numbers after the last node are the things
//! themselves, in order. A node says how far each side of its box moves
//! inward for one of its two children; the other child keeps that side.
use glam::Vec3;

use crate::{bytes, Result};

pub const NODE_SIZE: usize = 8;
/// Distances are in steps of this fraction of the box.
const STEPS: f32 = 1024.0;
const STEP_LIMIT: u32 = 1023;
/// Rounding must never make a box smaller than what is in it.
const SPARE_STEPS: f32 = 0.05;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub low: Vec3,
    pub high: Vec3,
}

impl Bounds {
    const NOTHING: Bounds = Bounds { low: Vec3::INFINITY, high: Vec3::NEG_INFINITY };

    pub fn around(points: impl IntoIterator<Item = Vec3>) -> Bounds {
        points.into_iter().fold(Bounds::NOTHING, |b, p| Bounds { low: b.low.min(p), high: b.high.max(p) })
    }

    /// The box around this and another one.
    pub fn with(&self, other: &Bounds) -> Bounds {
        Bounds { low: self.low.min(other.low), high: self.high.max(other.high) }
    }

    pub fn corners(&self) -> [Vec3; 8] {
        let ends = [self.low, self.high];
        std::array::from_fn(|i| Vec3::new(ends[i & 1].x, ends[i >> 1 & 1].y, ends[i >> 2].z))
    }

    fn of(all: &[Bounds]) -> Bounds {
        all.iter().fold(Bounds::NOTHING, |b, o| Bounds { low: b.low.min(o.low), high: b.high.max(o.high) })
    }

    pub fn holds(&self, other: &Bounds, slack: f32) -> bool {
        (self.low - slack).cmple(other.low).all() && (self.high + slack).cmpge(other.high).all()
    }
}

/// How many of `count` things, at least two, are below the top node's first
/// child.
fn first_share(count: usize) -> usize {
    // a full tree, some of whose ends are split again, from the left
    let full = 1 << count.ilog2();
    full / 2 + (count - full).min(full / 2)
}

/// The order the things must have, for things in one node to be close.
pub fn order(all: &[Bounds]) -> Vec<usize> {
    let count = all.len();
    let mut out = vec![0; count];
    let mut waiting = vec![(0, (0..count).collect::<Vec<_>>())];
    while let Some((node, mut items)) = waiting.pop() {
        if let [only] = items[..] {
            out[node + 1 - count] = only;
            continue;
        }
        if items.is_empty() {
            continue;
        }
        let share = first_share(items.len());
        let rest = split(all, &mut items, share);
        waiting.push((2 * node + 1, items));
        waiting.push((2 * node + 2, rest));
    }
    out
}

/// Take all but the first `share` items away, along the longest side.
fn split(all: &[Bounds], items: &mut Vec<usize>, share: usize) -> Vec<usize> {
    let middle = |i: usize| all[i].low + all[i].high;
    let spread = Bounds::around(items.iter().map(|&i| middle(i)));
    let size = (spread.high - spread.low).to_array();
    let axis = (0..3).max_by(|&a, &b| size[a].total_cmp(&size[b])).unwrap_or(0);
    items.sort_by(|&a, &b| middle(a)[axis].total_cmp(&middle(b)[axis]));
    items.split_off(share)
}

/// Groups of things that are close, none with more than `limit`.
pub fn divide(all: &[Bounds], limit: usize) -> Vec<Vec<usize>> {
    let mut out = Vec::new();
    let mut waiting = vec![(0..all.len()).collect::<Vec<_>>()];
    while let Some(mut items) = waiting.pop() {
        if items.len() > limit {
            let half = items.len() / 2;
            waiting.push(split(all, &mut items, half));
            waiting.push(items);
        } else if !items.is_empty() {
            out.push(items);
        }
    }
    out
}

/// The box around everything, and the tree's nodes. `all` must be in the
/// order that `order` gives.
pub fn build(all: &[Bounds]) -> (Bounds, Vec<u8>) {
    let nodes = all.len().saturating_sub(1);
    // the real box of every node, from the things upward
    let mut real = vec![Bounds::NOTHING; nodes];
    real.extend(all);
    for i in (0..nodes).rev() {
        real[i] = Bounds::of(&real[2 * i + 1..2 * i + 3]);
    }
    let whole = Bounds::of(all);
    // the game works from boxes that were rounded, so this has to as well
    let mut rounded = vec![whole; real.len()];
    let mut out = Vec::with_capacity(nodes * NODE_SIZE);
    for i in 0..nodes {
        let node = encode(rounded[i], real[2 * i + 1], real[2 * i + 2]);
        [rounded[2 * i + 1], rounded[2 * i + 2]] = open(rounded[i], node);
        out.extend(node.to_le_bytes());
    }
    (whole, out)
}

fn encode(parent: Bounds, first: Bounds, second: Bounds) -> u64 {
    let size = parent.high - parent.low;
    // how far a child's sides are inside its parent's
    let steps = |distance: Vec3| {
        let rows = distance / size * STEPS - SPARE_STEPS;
        rows.to_array().map(|v| if v.is_finite() { (v.max(0.0) as u32).min(STEP_LIMIT) } else { 0 })
    };
    let low = [first, second].map(|b| steps(b.low - parent.low));
    let high = [first, second].map(|b| steps(parent.high - b.high));
    // the side that gains most from moving is the one that does; on the x
    // axis the low side can only move for the second child
    let mover = |rows: &[[u32; 3]; 2], axis: usize| usize::from(rows[1][axis] >= rows[0][axis]);
    let lows = [1, mover(&low, 1), mover(&low, 2)];
    let highs = [0, 1, 2].map(|axis| mover(&high, axis));
    let l = [0, 1, 2].map(|axis| low[lows[axis]][axis]);
    let h = [0, 1, 2].map(|axis| high[highs[axis]][axis]);
    let flag = |mover: usize| 1 - mover as u32;
    let left = l[0] | l[1] << 10 | l[2] << 20 | flag(lows[1]) << 30 | flag(lows[2]) << 31;
    // the high side of y has one bit less
    let right = h[0] | h[1] / 2 << 10 | h[2] << 19 | flag(highs[0]) << 29 | flag(highs[1]) << 30 | flag(highs[2]) << 31;
    left as u64 | (right as u64) << 32
}

/// The boxes of a node's two children.
fn open(parent: Bounds, node: u64) -> [Bounds; 2] {
    let (left, right) = (node as u32, (node >> 32) as u32);
    let mover = |word: u32, bit: u32| 1 - (word >> bit & 1) as usize;
    let lows = [1, mover(left, 30), mover(left, 31)];
    let highs = [mover(right, 29), mover(right, 30), mover(right, 31)];
    let low = [left & 1023, left >> 10 & 1023, left >> 20 & 1023];
    let high = [right & 1023, (right >> 10 & 511) * 2, right >> 19 & 1023];
    let step = (parent.high - parent.low) / STEPS;
    let mut out = [parent; 2];
    for axis in 0..3 {
        out[lows[axis]].low[axis] += low[axis] as f32 * step[axis];
        out[highs[axis]].high[axis] -= high[axis] as f32 * step[axis];
    }
    out
}

/// The box the tree gives each thing.
pub fn leaves(whole: Bounds, nodes: &[u8]) -> Result<Vec<Bounds>> {
    let count = nodes.len() / NODE_SIZE;
    let mut all = vec![whole; 2 * count + 1];
    for i in 0..count {
        [all[2 * i + 1], all[2 * i + 2]] = open(all[i], bytes::u64_le(nodes, i * NODE_SIZE)?);
    }
    Ok(all.split_off(count))
}
