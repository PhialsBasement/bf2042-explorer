//! Joins what stands once in an area into blocks with one mesh each. The game
//! has room for 4,096 meshes, and crashes on the next one.
use std::collections::HashMap;

use glam::{Mat3, Quat, Vec2, Vec3};


use super::plan::{Area, Shape, Stand, Thing};
use crate::boxes::Bounds;
use crate::city_model::{Detailed, Paint};
use crate::model::Model;

/// Points further from the middle of a mesh are off by more than 16 mm.
const REACH: f32 = 64.0;
/// A little more is no harm, such as for a sign that sticks out.
const SLACK: f32 = 0.5;
/// The game's own meshes have up to 14 surfaces. Solid ones from about the 30th on
/// were plain grey, and those up to the 24th were as they should be.
const MOST_PAINTS: usize = 20;
/// A surface more is as bad as a block that gets this much larger.
const METRES_FOR_A_PAINT: f32 = 8.0;
const MOST_TRIANGLES: usize = 250_000;

/// Objects of an area, by number, that become one.
pub struct Block {
    pub middle: Vec3,
    pub members: Vec<usize>,
    /// What it has of them. An object with too many surfaces is in several blocks.
    paints: Vec<Paint>,
    /// Whether it has their collision too, which only one block does.
    pub is_solid: bool,
}

pub fn place(stand: &Stand) -> (Mat3, Vec3) {
    (Mat3::from_quat(Quat::from_array(stand.turn).normalize()), Vec3::from(stand.at))
}

fn model<'a>(thing: &Thing, models: &'a HashMap<String, Detailed>) -> Option<&'a Detailed> {
    match &thing.shape {
        Shape::Model(name) => models.get(name),
        Shape::Box(_) => None,
    }
}

/// A block that still grows.
struct Part {
    around: Bounds,
    members: Vec<usize>,
    paints: Vec<Paint>,
    triangles: usize,
    is_rest: bool,
}

impl Part {
    fn done(self) -> Block {
        let middle = middle_of(&self.around);
        Block { middle, members: self.members, paints: self.paints, is_solid: !self.is_rest }
    }

    fn new_paints<'a>(&'a self, paints: &'a [Paint]) -> impl Iterator<Item = &'a Paint> {
        paints.iter().filter(|paint| !self.paints.contains(paint))
    }

    /// What it costs to have this object too, if it can.
    fn price(&self, around: &Bounds, paints: &[Paint], triangles: usize) -> Option<f32> {
        let all = self.around.with(around);
        let new = self.new_paints(paints).count();
        let fits = reaches(&all) && self.paints.len() + new <= MOST_PAINTS && self.triangles + triangles <= MOST_TRIANGLES;
        let size = |around: &Bounds| (around.high - around.low).element_sum();
        fits.then(|| new as f32 * METRES_FOR_A_PAINT + size(&all) - size(&self.around))
    }
}

/// Whole metres keep the edges of neighbours on the same points.
fn middle_of(around: &Bounds) -> Vec3 {
    ((around.low + around.high) / 2.0).round()
}

fn reaches(around: &Bounds) -> bool {
    let middle = middle_of(around);
    (around.low - middle).abs().max((around.high - middle).abs()).max_element() <= REACH + SLACK
}

/// Divide the objects that stand once into blocks: each comes to those that are
/// near and look alike. `is_single` says which do so in the whole map.
pub fn divide(area: &Area, models: &HashMap<String, Detailed>, is_single: &dyn Fn(&Thing) -> bool) -> Vec<Block> {
    let singles = area.objects.iter().enumerate().filter(|(_, thing)| is_single(thing));
    let mut known: Vec<(usize, &Detailed)> = singles.filter_map(|(number, thing)| Some((number, model(thing, models)?))).collect();
    known.sort_by_key(|(number, model)| (std::cmp::Reverse(model.paints.len()), *number));
    let mut out: Vec<Part> = Vec::new();
    for (number, model) in known {
        let (turn, at) = place(&area.objects[number].places[0]);
        let around = Bounds::around(model.levels.iter().flatten().flat_map(|model| &model.positions).map(|point| turn * *point + at));
        let triangles = model.levels[0].iter().map(|model| model.indices.len() / 3).sum::<usize>();
        let prices = out.iter_mut().filter_map(|part| Some((part.price(&around, &model.paints, triangles)?, part)));
        if let Some((_, part)) = prices.min_by(|a, b| a.0.total_cmp(&b.0)) {
            let new: Vec<Paint> = part.new_paints(&model.paints).cloned().collect();
            part.paints.extend(new);
            part.members.push(number);
            part.triangles += triangles;
            part.around = part.around.with(&around);
            continue;
        }
        let pieces = model.paints.chunks(MOST_PAINTS).enumerate();
        // what has too much alone takes nothing else
        let triangles = if model.paints.len() > MOST_PAINTS { MOST_TRIANGLES } else { triangles };
        out.extend(pieces.map(|(piece, paints)| Part { around, members: vec![number], paints: paints.to_vec(), triangles, is_rest: piece > 0 }));
    }
    out.into_iter().map(Part::done).collect()
}

/// One model of all of a block, around its middle.
pub fn join(block: &Block, area: &Area, models: &HashMap<String, Detailed>) -> Detailed {
    let members: Vec<(&Detailed, Mat3, Vec3)> = block.members.iter().filter_map(|&number| {
        let thing = &area.objects[number];
        let (turn, at) = place(&thing.places[0]);
        Some((model(thing, models)?, turn, at - block.middle))
    }).collect();
    let paints = block.paints.clone();
    let count = members.iter().map(|(model, _, _)| model.levels.len()).max().unwrap_or(0);
    let mut levels = vec![vec![Model::default(); paints.len()]; count];
    for (number, level) in levels.iter_mut().enumerate() {
        for (model, turn, at) in &members {
            // some have fewer levels of detail, and keep their last
            let from = &model.levels[number.min(model.levels.len() - 1)];
            for (part, paint) in from.iter().zip(&model.paints) {
                let to = paints.iter().position(|known| known == paint).map(|i| &mut level[i]);
                to.into_iter().for_each(|to| add(to, part, *turn, *at));
            }
        }
    }
    // part of an object can have nothing far away, and the game needs something
    levels.iter_mut().filter(|level| level.iter().all(|model| model.indices.is_empty())).for_each(|level| level[0] = nothing());
    Detailed { paints, levels }
}

/// A triangle without a surface.
fn nothing() -> Model {
    Model { positions: vec![Vec3::ZERO; 3], normals: vec![Vec3::Y; 3], uvs: vec![Vec2::ZERO; 3], influences: vec![vec![(0, 1.0)]; 3], indices: vec![0, 1, 2], ..Model::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thing(name: &str) -> Thing {
        serde_json::from_value(serde_json::json!({ "name": name, "shape": { "model": name }, "places": [{ "at": [1.0, 0.0, 1.0], "turn": [0.0, 0.0, 0.0, 1.0] }] })).unwrap()
    }

    fn painted(names: std::ops::Range<usize>) -> Detailed {
        let paints: Vec<Paint> = names.map(|name| Paint { kind: "solid".to_owned(), colour: name.to_string(), normal: None, shine: None, glow: None }).collect();
        Detailed { levels: vec![vec![nothing(); paints.len()]], paints }
    }

    /// The rooms of two houses were grey in blocks of 59 and 99 surfaces.
    #[test]
    fn no_block_has_too_many_surfaces_and_none_is_lost() {
        let models = HashMap::from([("shop".to_owned(), painted(0..12)), ("bar".to_owned(), painted(6..18)), ("house".to_owned(), painted(100..150))]);
        let area: Area = serde_json::from_value(serde_json::json!({ "name": "city", "objects": [], "ground": [] })).unwrap();
        let area = Area { objects: vec![thing("shop"), thing("bar"), thing("house")], ..area };
        let blocks = divide(&area, &models, &|_| true);
        assert!(blocks.iter().all(|block| join(block, &area, &models).paints.len() <= MOST_PAINTS));
        let (house, others): (Vec<&Block>, Vec<&Block>) = blocks.iter().partition(|block| block.members.contains(&2));
        assert_eq!(house.iter().map(|block| block.paints.len()).sum::<usize>(), 50, "all of the house is somewhere");
        assert_eq!(house.iter().filter(|block| block.is_solid).count(), 1, "its collision is there once");
        assert_eq!(others.len(), 1, "the shop and the bar have 18 surfaces together");
    }
}

fn add(to: &mut Model, part: &Model, turn: Mat3, at: Vec3) {
    let start = to.positions.len() as u32;
    to.positions.extend(part.positions.iter().map(|point| turn * *point + at));
    to.normals.extend(part.normals.iter().map(|normal| turn * *normal));
    to.uvs.extend(&part.uvs);
    to.influences.extend(part.influences.iter().cloned());
    to.indices.extend(part.indices.iter().map(|index| index + start));
}
