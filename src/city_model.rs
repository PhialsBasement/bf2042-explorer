//! Models of a converted city: their levels of detail, each with a part for
//! every surface, and what stops soldiers and bullets.
use std::path::Path;

use glam::{Vec2, Vec3};
use serde::Deserialize;

use crate::material::Surface;
use crate::model::Model;
use crate::surface_kind::surface_kind;
use crate::{Error, Result};

const GLASS: &str = "glass";
const CUTOUT: &str = "cutout";
/// How many times a picture may repeat from its start.
const FARTHEST_PLACE: f32 = 1024.0;

/// A surface as its file says it: names of pictures, and what it is.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize)]
pub struct Paint {
    pub kind: String,
    pub colour: String,
    #[serde(default)]
    pub normal: Option<String>,
    #[serde(default)]
    pub shine: Option<String>,
    #[serde(default)]
    pub glow: Option<String>,
}

#[derive(Clone)]
pub struct Detailed {
    pub paints: Vec<Paint>,
    /// From near to far; each has a model for every paint, which can be empty.
    pub levels: Vec<Vec<Model>>,
}

/// Triangles that stop things, and the number of what each is made of.
#[derive(Default)]
pub struct Shell {
    pub points: Vec<Vec3>,
    pub triangles: Vec<[u32; 3]>,
    pub kinds: Vec<u32>,
}

struct Opened {
    document: gltf::Document,
    data: Vec<u8>,
}

fn open(path: &Path) -> Result<Opened> {
    let gltf::Gltf { document, blob } = gltf::Gltf::open(path).map_err(|e| Error::new(format!("{}: {e}", path.display())))?;
    let data = blob.ok_or_else(|| Error::new(format!("{} is no binary glTF file", path.display())))?;
    Ok(Opened { document, data })
}

fn points(part: &gltf::Primitive, data: &[u8]) -> Result<(Vec<Vec3>, Vec<u32>)> {
    let reader = part.reader(|_| Some(data));
    let points: Vec<Vec3> = reader.read_positions().ok_or_else(|| Error::new("a part has no points"))?.map(Vec3::from).collect();
    let indices: Vec<u32> = reader.read_indices().ok_or_else(|| Error::new("a part has no triangles"))?.into_u32().collect();
    if indices.len() % 3 != 0 || indices.iter().any(|&index| index as usize >= points.len()) {
        return Err(Error::new("a part's triangles do not fit its points"));
    }
    if !points.iter().all(|point| point.is_finite()) {
        return Err(Error::new("a part has points that are nowhere"));
    }
    Ok((points, indices))
}

impl Detailed {
    pub fn load(path: &Path) -> Result<Detailed> {
        let named = |e: Error| Error::new(format!("{}: {e}", path.display()));
        let file = open(path)?;
        let mut nodes: Vec<(usize, gltf::Node)> = file.document.nodes().filter(|node| node.mesh().is_some()).map(|node| Ok((level_of(&node)?, node))).collect::<Result<_>>().map_err(named)?;
        nodes.sort_by_key(|(level, _)| *level);
        if nodes.is_empty() || nodes.iter().enumerate().any(|(i, (level, _))| i != *level) {
            return Err(named(Error::new("the levels of detail are not lod0, lod1 and so on")));
        }
        let mut out = Detailed { paints: Vec::new(), levels: vec![Vec::new(); nodes.len()] };
        for (level, node) in &nodes {
            for part in node.mesh().iter().flat_map(|mesh| mesh.primitives()) {
                out.add(*level, &part, &file.data).map_err(named)?;
            }
        }
        let count = out.paints.len();
        out.levels.iter_mut().for_each(|models| models.resize_with(count, Model::default));
        out.mend_far_glass();
        Ok(out)
    }

    /// Far versions of trees are pictures with holes that their files call glass,
    /// and showed as pale panes. What has no glass up close has none far away.
    fn mend_far_glass(&mut self) {
        let is_seen_near = |number: usize| !self.levels[0][number].indices.is_empty();
        if self.paints.iter().enumerate().any(|(number, paint)| paint.kind == GLASS && is_seen_near(number)) {
            return;
        }
        self.paints.iter_mut().filter(|paint| paint.kind == GLASS).for_each(|paint| paint.kind = CUTOUT.to_owned());
    }

    fn add(&mut self, level: usize, part: &gltf::Primitive, data: &[u8]) -> Result<()> {
        let extras = part.material().extras().clone().ok_or_else(|| Error::new("a surface does not say what it is"))?;
        let paint: Paint = serde_json::from_str(extras.get()).map_err(|e| Error::new(format!("a surface: {e}")))?;
        Surface::named(&paint.kind)?;
        let number = self.paints.iter().position(|known| *known == paint).unwrap_or_else(|| {
            self.paints.push(paint);
            self.paints.len() - 1
        });
        let models = &mut self.levels[level];
        if models.len() <= number {
            models.resize_with(number + 1, Model::default);
        }
        let model = &mut models[number];
        let (points, indices) = points(part, data)?;
        let reader = part.reader(|_| Some(data));
        let normals: Vec<Vec3> = reader.read_normals().ok_or_else(|| Error::new("a part has no normals"))?.map(Vec3::from).collect();
        let uvs: Vec<Vec2> = reader.read_tex_coords(0).ok_or_else(|| Error::new("a part has no picture places"))?.into_f32().map(|place| near(place.into())).collect();
        if normals.len() != points.len() || uvs.len() != points.len() {
            return Err(Error::new("a part's lists are not as long as each other"));
        }
        let start = model.positions.len() as u32;
        model.indices.extend(indices.iter().map(|index| index + start));
        // scenery does not bend, but every point has to follow something
        model.influences.extend(vec![vec![(0, 1.0)]; points.len()]);
        model.positions.extend(points);
        model.normals.extend(normals);
        model.uvs.extend(uvs);
        Ok(())
    }
}

/// A place on a picture that the game can hold. A few models have some that are
/// far off or no numbers. Pictures repeat, so a whole step back is the same.
fn near(place: Vec2) -> Vec2 {
    if !place.is_finite() {
        return Vec2::ZERO;
    }
    if place.abs().max_element() <= FARTHEST_PLACE { place } else { place - place.floor() }
}

fn level_of(node: &gltf::Node) -> Result<usize> {
    let number = node.name().and_then(|name| name.strip_prefix("lod")).and_then(|number| number.parse().ok());
    number.ok_or_else(|| Error::new(format!("{:?} is no level of detail", node.name().unwrap_or_default())))
}

impl Shell {
    pub fn load(path: &Path) -> Result<Shell> {
        let file = open(path)?;
        let mut out = Shell::default();
        for part in file.document.meshes().flat_map(|mesh| mesh.primitives()) {
            out.add(&part, &file.data).map_err(|e| Error::new(format!("{}: {e}", path.display())))?;
        }
        Ok(out)
    }

    fn add(&mut self, part: &gltf::Primitive, data: &[u8]) -> Result<()> {
        let material = part.material();
        let kind = surface_kind(material.name().unwrap_or("default"))?;
        let (points, indices) = points(part, data)?;
        let start = self.points.len() as u32;
        self.points.extend(points);
        self.triangles.extend(indices.as_chunks().0.iter().map(|corners: &[u32; 3]| corners.map(|corner| corner + start)));
        self.kinds.resize(self.triangles.len(), kind);
        Ok(())
    }

    /// Add another one, with its points moved.
    pub fn join(&mut self, other: &Shell, moved: impl Fn(Vec3) -> Vec3) {
        let start = self.points.len() as u32;
        self.points.extend(other.points.iter().map(|&point| moved(point)));
        self.triangles.extend(other.triangles.iter().map(|corners| corners.map(|corner| corner + start)));
        self.kinds.extend(&other.kinds);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_has_no_glass_up_close_has_none_far_away() {
        let paint = |kind: &str| Paint { kind: kind.to_owned(), colour: kind.to_owned(), normal: None, shine: None, glow: None };
        let seen = || Model { indices: vec![0, 0, 0], ..Model::default() };
        let mut palm = Detailed { paints: vec![paint("cutout"), paint("glass")], levels: vec![vec![seen(), Model::default()], vec![Model::default(), seen()]] };
        palm.mend_far_glass();
        assert_eq!(palm.paints[1].kind, "cutout");
        let mut shop = Detailed { paints: vec![paint("glass")], levels: vec![vec![seen()], vec![seen()]] };
        shop.mend_far_glass();
        assert_eq!(shop.paints[0].kind, "glass", "a window stays one");
    }

    #[test]
    fn places_on_a_picture_that_are_far_off_come_back() {
        assert_eq!(near(Vec2::new(3.5, -2.0)), Vec2::new(3.5, -2.0), "near ones stay");
        assert_eq!(near(Vec2::new(70_000.25, 0.5)), Vec2::new(0.25, 0.5));
        assert_eq!(near(Vec2::new(f32::NAN, 1.0)), Vec2::ZERO);
    }
}
