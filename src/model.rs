//! A model from another program, read from a binary glTF file.
use std::path::Path;

use glam::{Mat4, Vec2, Vec3};

use crate::skeleton::Joint;
use crate::{Error, Result};

#[derive(Debug, Clone, Default)]
pub struct Model {
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub uvs: Vec<Vec2>,
    /// The bones that move each vertex, and how much.
    pub influences: Vec<Vec<(usize, f32)>>,
    pub indices: Vec<u32>,
    pub joints: Vec<Joint>,
}

impl Model {
    pub fn load(path: &Path) -> Result<Model> {
        let bad = |e: gltf::Error| Error::new(format!("{}: {e}", path.display()));
        let gltf::Gltf { document, blob } = gltf::Gltf::open(path).map_err(bad)?;
        let data = blob.ok_or_else(|| Error::new("only binary glTF files (.glb) can be read"))?;
        let mut out = Model::default();
        if let Some(skin) = document.skins().next() {
            out.joints = joints(&skin, &data)?;
        }
        for node in document.nodes().filter(|n| n.mesh().is_some()) {
            // a skinned mesh is placed by its bones alone
            let place = if node.skin().is_some() { Mat4::IDENTITY } else { Mat4::from_cols_array_2d(&node.transform().matrix()) };
            for part in node.mesh().iter().flat_map(|m| m.primitives()) {
                out.add(&part, &data, place)?;
            }
        }
        if out.indices.is_empty() {
            return Err(Error::new(format!("{} has no triangles", path.display())));
        }
        Ok(out)
    }

    fn add(&mut self, part: &gltf::Primitive, data: &[u8], place: Mat4) -> Result<()> {
        let reader = part.reader(|_| Some(data));
        let start = self.positions.len() as u32;
        let missing = |what: &str| Error::new(format!("the model has no {what}"));
        let points = reader.read_positions().ok_or_else(|| missing("positions"))?;
        self.positions.extend(points.map(|p| place.transform_point3(p.into())));
        let count = self.positions.len() - start as usize;
        let ways = reader.read_normals().ok_or_else(|| missing("normals"))?;
        self.normals.extend(ways.map(|n| place.transform_vector3(n.into()).normalize_or(Vec3::Y)));
        let uvs = reader.read_tex_coords(0).ok_or_else(|| missing("texture coordinates"))?;
        self.uvs.extend(uvs.into_f32().map(Vec2::from));
        match (reader.read_joints(0), reader.read_weights(0)) {
            (Some(bones), Some(weights)) => {
                let rows = bones.into_u16().zip(weights.into_f32());
                self.influences.extend(rows.map(|(bones, weights)| {
                    let pairs = bones.into_iter().map(usize::from).zip(weights);
                    pairs.filter(|(_, weight)| *weight > 0.0).collect()
                }));
            }
            _ => self.influences.extend(std::iter::repeat_n(Vec::new(), count)),
        }
        let indices = reader.read_indices().ok_or_else(|| missing("triangle list"))?;
        self.indices.extend(indices.into_u32().map(|i| i + start));
        let whole = [self.normals.len(), self.uvs.len(), self.influences.len()].iter().all(|&n| n == self.positions.len());
        let known = self.influences.iter().flatten().all(|(joint, _)| *joint < self.joints.len());
        if !whole || !known || self.indices.iter().any(|&i| i as usize >= self.positions.len()) {
            return Err(Error::new("the model's parts do not match each other"));
        }
        Ok(())
    }

    /// Fix the whole model to one bone, by its number in the game.
    pub fn attach(&mut self, bone: usize) {
        self.influences.iter_mut().for_each(|row| *row = vec![(bone, 1.0)]);
    }

    /// Add another model, whose bones are numbered the same way.
    pub fn join(&mut self, other: &Model) {
        let start = self.positions.len() as u32;
        self.positions.extend(&other.positions);
        self.normals.extend(&other.normals);
        self.uvs.extend(&other.uvs);
        self.influences.extend(other.influences.iter().cloned());
        self.indices.extend(other.indices.iter().map(|i| i + start));
    }

    /// Triangles in the order that lets neighbours share vertices, and
    /// vertices in the order they are first used. Packs far smaller.
    pub fn tidy(&mut self) {
        let mut faces: Vec<[u32; 3]> = self.indices.chunks_exact(3).map(|f| [f[0], f[1], f[2]]).collect();
        let mut by_vertex = vec![Vec::new(); self.positions.len()];
        for (i, face) in faces.iter().enumerate() {
            face.iter().for_each(|&v| by_vertex[v as usize].push(i));
        }
        let mut used = vec![false; faces.len()];
        let mut order = Vec::with_capacity(faces.len());
        for first in 0..faces.len() {
            let mut waiting = std::collections::VecDeque::from([first]);
            while let Some(i) = waiting.pop_front() {
                if std::mem::replace(&mut used[i], true) {
                    continue;
                }
                order.push(faces[i]);
                let near = faces[i].iter().flat_map(|&v| &by_vertex[v as usize]);
                waiting.extend(near.filter(|&&n| !used[n]));
            }
        }
        faces = order;
        let mut new_number = vec![u32::MAX; self.positions.len()];
        let mut old_number = Vec::new();
        for v in faces.iter_mut().flatten() {
            let slot = &mut new_number[*v as usize];
            if *slot == u32::MAX {
                *slot = old_number.len() as u32;
                old_number.push(*v as usize);
            }
            *v = *slot;
        }
        self.positions = old_number.iter().map(|&i| self.positions[i]).collect();
        self.normals = old_number.iter().map(|&i| self.normals[i]).collect();
        self.uvs = old_number.iter().map(|&i| self.uvs[i]).collect();
        self.influences = old_number.iter().map(|&i| self.influences[i].clone()).collect();
        self.indices = faces.into_iter().flatten().collect();
    }
}

fn joints(skin: &gltf::Skin, data: &[u8]) -> Result<Vec<Joint>> {
    let reader = skin.reader(|_| Some(data));
    let binds = reader.read_inverse_bind_matrices().ok_or_else(|| Error::new("the model's bones have no rest pose"))?;
    let nodes: Vec<_> = skin.joints().collect();
    let number = |index: usize| nodes.iter().position(|n| n.index() == index);
    let mut parents = vec![None; nodes.len()];
    for (i, node) in nodes.iter().enumerate() {
        for child in node.children().filter_map(|c| number(c.index())) {
            parents[child] = Some(i);
        }
    }
    let named = nodes.iter().zip(binds).zip(parents);
    Ok(named
        .map(|((node, bind), parent)| Joint {
            name: node.name().unwrap_or_default().to_owned(),
            parent,
            place: Mat4::from_cols_array_2d(&bind).inverse().w_axis.truncate(),
        })
        .collect())
}
