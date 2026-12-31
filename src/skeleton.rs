//! Skeletons, and moving a model from its own skeleton onto the game's.
use std::collections::{HashMap, HashSet};

use glam::{Mat4, Quat, Vec3};

use crate::ebx::{Ebx, Value};
use crate::model::Model;
use crate::types::Types;
use crate::{bytes, Error, Result};

const POSE_SIZE: usize = 64;
/// Limbs may stretch this much to reach the game's joints.
const STRETCH: std::ops::RangeInclusive<f32> = 0.6..=1.6;
/// These move as one piece, so that a face or chest is not squashed.
const TORSO: [&str; 7] = ["Hips", "Spine", "Spine1", "Spine2", "Neck", "Head", "HeadEnd"];

pub struct Skeleton {
    pub names: Vec<String>,
    /// Where each bone starts when at rest.
    pub places: Vec<Vec3>,
    numbers: HashMap<String, usize>,
}

impl Skeleton {
    pub fn parse(raw: &[u8]) -> Result<Skeleton> {
        let ebx = Ebx::parse(raw)?;
        let object = ebx.object(0);
        let names: Vec<String> = match object.fields.iter().find(|(name, _)| name == "BoneNames") {
            Some((_, Value::List(rows))) => rows.iter().map(|v| ebx.show(v, &|_| None)).collect(),
            _ => return Err(Error::new("skeleton has no bone names")),
        };
        let field = object
            .kind
            .and_then(|kind| Types::get().fields(kind).into_iter().find(|f| f.name == "ModelPose"))
            .ok_or_else(|| Error::new("skeleton has no pose"))?;
        let places = ebx
            .rows(0, field.offset, POSE_SIZE)?
            .into_iter()
            // three axes, then the position, four numbers each
            .map(|row| Ok(Vec3::new(bytes::f32_le(row, 48)?, bytes::f32_le(row, 52)?, bytes::f32_le(row, 56)?)))
            .collect::<Result<Vec<_>>>()?;
        if places.len() != names.len() {
            return Err(Error::new("skeleton pose does not match its bones"));
        }
        let numbers = names.iter().enumerate().map(|(i, n)| (n.clone(), i)).collect();
        Ok(Skeleton { names, places, numbers })
    }

    pub fn number(&self, name: &str) -> Option<usize> {
        self.numbers.get(name).copied()
    }
}

/// A bone of the model being imported.
#[derive(Debug, Clone)]
pub struct Joint {
    pub name: String,
    pub parent: Option<usize>,
    pub place: Vec3,
}

/// Pose the model like the game's skeleton at rest, and renumber its bones.
pub fn fit(model: &mut Model, skeleton: &Skeleton) -> Result<()> {
    let known: Vec<Option<usize>> = model.joints.iter().map(|j| skeleton.number(&j.name)).collect();
    // a bone the game lacks, such as a fingertip, follows the one before it
    let mut targets: Vec<usize> = Vec::new();
    for (j, joint) in model.joints.iter().enumerate() {
        let before = joint.parent.and_then(|p| targets.get(p)).copied();
        let missing = || Error::new(format!("the game's skeleton has no bone {}", joint.name));
        targets.push(known[j].or(before).ok_or_else(missing)?);
    }
    let moves = moves(&model.joints, &targets, skeleton);
    for v in 0..model.positions.len() {
        let (mut place, mut normal) = (Vec3::ZERO, Vec3::ZERO);
        let mut total = 0.0;
        for (joint, weight) in &mut model.influences[v] {
            let (whole, turn) = moves[*joint];
            place += whole.transform_point3(model.positions[v]) * *weight;
            normal += turn * model.normals[v] * *weight;
            total += *weight;
            *joint = targets[*joint];
        }
        if total > 0.0 {
            model.positions[v] = place / total;
            model.normals[v] = normal.normalize_or(Vec3::Y);
        }
    }
    Ok(())
}

/// Move every weight onto bones in `used`, to the one that rests nearest.
/// The game does not pose bones that the replaced mesh never needed.
pub fn restrict(model: &mut Model, skeleton: &Skeleton, used: &HashSet<usize>) -> Result<Vec<(usize, usize)>> {
    let side = |bone: usize| ["Left", "Right"].iter().position(|s| skeleton.names[bone].starts_with(s));
    let mut swaps: HashMap<usize, usize> = HashMap::new();
    for &(bone, _) in model.influences.iter().flatten() {
        if used.contains(&bone) || swaps.contains_key(&bone) {
            continue;
        }
        let far = |other: usize| skeleton.places[bone].distance_squared(skeleton.places[other]);
        let nearest = used
            .iter()
            .copied()
            .filter(|&other| other < skeleton.names.len() && side(other) == side(bone))
            // the number settles ties, so the result is always the same
            .min_by(|&a, &b| far(a).total_cmp(&far(b)).then(a.cmp(&b)));
        let nearest = nearest.ok_or_else(|| Error::new(format!("nothing can stand in for {}", skeleton.names[bone])))?;
        swaps.insert(bone, nearest);
    }
    for row in &mut model.influences {
        let mut merged: Vec<(usize, f32)> = Vec::new();
        for &(bone, weight) in row.iter() {
            let bone = swaps.get(&bone).copied().unwrap_or(bone);
            match merged.iter_mut().find(|m| m.0 == bone) {
                Some(found) => found.1 += weight,
                None => merged.push((bone, weight)),
            }
        }
        *row = merged;
    }
    let mut swaps: Vec<_> = swaps.into_iter().collect();
    swaps.sort_unstable();
    Ok(swaps)
}

/// How each joint moves: everything, and its turn alone.
fn moves(joints: &[Joint], targets: &[usize], skeleton: &Skeleton) -> Vec<(Mat4, Quat)> {
    let goal = |j: usize| skeleton.places[targets[j]];
    let has_goal = |j: usize| skeleton.names[targets[j]] == joints[j].name;
    let hips = joints.iter().position(|j| j.name == TORSO[0]);
    let torso = hips.map_or(Vec3::ZERO, |j| goal(j) - joints[j].place);
    let mut out: Vec<(Mat4, Quat)> = Vec::new();
    for (j, joint) in joints.iter().enumerate() {
        if TORSO.contains(&joint.name.as_str()) {
            out.push((Mat4::from_translation(torso), Quat::IDENTITY));
            continue;
        }
        // parents come first, so theirs is known
        let before = joint.parent.filter(|&p| p < j).map_or(Quat::IDENTITY, |p| out[p].1);
        if !has_goal(j) {
            let start = Mat4::from_translation(-joint.place);
            out.push((Mat4::from_translation(goal(j)) * Mat4::from_quat(before) * start, before));
            continue;
        }
        let (turn, stretch) = match next_along(joints, j).filter(|&c| has_goal(c)) {
            Some(child) => {
                let from = before * (joints[child].place - joint.place);
                let to = goal(child) - goal(j);
                let turn = Quat::from_rotation_arc(from.normalize_or(Vec3::Y), to.normalize_or(Vec3::Y));
                let amount = (to.length() / from.length().max(1e-4)).clamp(*STRETCH.start(), *STRETCH.end());
                (turn * before, along(to.normalize_or(Vec3::Y), amount))
            }
            None => (before, Mat4::IDENTITY),
        };
        let whole = Mat4::from_translation(goal(j)) * stretch * Mat4::from_quat(turn) * Mat4::from_translation(-joint.place);
        out.push((whole, turn));
    }
    out
}

/// The bone that continues a limb; a hand points along its middle finger.
fn next_along(joints: &[Joint], of: usize) -> Option<usize> {
    let children = || (0..joints.len()).filter(|&c| joints[c].parent == Some(of));
    children().find(|&c| joints[c].name.contains("Middle")).or_else(|| children().next())
}

/// Stretch in one direction only.
fn along(axis: Vec3, amount: f32) -> Mat4 {
    let turn = Quat::from_rotation_arc(Vec3::X, axis);
    Mat4::from_quat(turn) * Mat4::from_scale(Vec3::new(amount, 1.0, 1.0)) * Mat4::from_quat(turn.inverse())
}
