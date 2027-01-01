//! Writes binary glTF: models with a node for each level of detail, and collision by surface kind.
use std::path::Path;

use serde_json::{json, Value};

use crate::error::Result;
use crate::look::Look;
use crate::shape::{Corner, Shape};
use crate::solid::Faces;

const FLOAT: u32 = 5126;
const UNSIGNED_INT: u32 = 5125;
const UNSIGNED_BYTE: u32 = 5121;
const VERTICES: u32 = 34962;
const INDICES: u32 = 34963;

#[derive(Default)]
struct File {
    data: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}

impl File {
    /// Adds a list of numbers and gives its accessor.
    fn add<const N: usize>(&mut self, rows: impl Iterator<Item = [u8; N]>, target: u32, component: u32, kind: &str) -> usize {
        let start = self.data.len();
        self.data.extend(rows.flatten());
        let size = self.data.len() - start;
        self.views.push(json!({ "buffer": 0, "byteOffset": start, "byteLength": size, "target": target }));
        self.accessors.push(json!({ "bufferView": self.views.len() - 1, "componentType": component, "count": size / N, "type": kind }));
        self.accessors.len() - 1
    }

    fn add_indices(&mut self, indices: &[u32]) -> usize {
        self.add(indices.iter().map(|i| i.to_le_bytes()), INDICES, UNSIGNED_INT, "SCALAR")
    }

    fn add_positions(&mut self, positions: impl Iterator<Item = [f32; 3]> + Clone) -> usize {
        let (mut low, mut high) = ([f32::MAX; 3], [f32::MIN; 3]);
        for at in positions.clone() {
            for axis in 0..3 {
                low[axis] = low[axis].min(at[axis]);
                high[axis] = high[axis].max(at[axis]);
            }
        }
        let accessor = self.add(positions.map(bytes::<3, 12>), VERTICES, FLOAT, "VEC3");
        self.accessors[accessor]["min"] = json!(low);
        self.accessors[accessor]["max"] = json!(high);
        accessor
    }

    fn add_corners(&mut self, corners: &[Corner], has_colours: bool) -> Value {
        let mut attributes = json!({
            "POSITION": self.add_positions(corners.iter().map(|c| c.at)),
            "NORMAL": self.add(corners.iter().map(|c| bytes::<3, 12>(c.normal)), VERTICES, FLOAT, "VEC3"),
            "TEXCOORD_0": self.add(corners.iter().map(|c| bytes::<2, 8>(c.uv)), VERTICES, FLOAT, "VEC2"),
        });
        if has_colours {
            let accessor = self.add(corners.iter().map(|c| c.colour), VERTICES, UNSIGNED_BYTE, "VEC4");
            self.accessors[accessor]["normalized"] = json!(true);
            attributes["COLOR_0"] = json!(accessor);
        }
        attributes
    }

    fn write(self, path: &Path, mut document: Value) -> Result<()> {
        document["asset"] = json!({ "version": "2.0", "generator": "city" });
        document["scene"] = json!(0);
        document["bufferViews"] = json!(self.views);
        document["accessors"] = json!(self.accessors);
        document["buffers"] = json!([{ "byteLength": self.data.len() }]);
        let mut text = document.to_string().into_bytes();
        text.resize(text.len().next_multiple_of(4), b' ');
        let mut data = self.data;
        data.resize(data.len().next_multiple_of(4), 0);
        const HEADER: usize = 12;
        const CHUNK_HEADER: usize = 8;
        let size = HEADER + CHUNK_HEADER + text.len() + CHUNK_HEADER + data.len();
        let mut out = Vec::with_capacity(size);
        out.extend(b"glTF");
        out.extend(2u32.to_le_bytes());
        out.extend((size as u32).to_le_bytes());
        for (kind, chunk) in [(b"JSON", &text), (b"BIN\0", &data)] {
            out.extend((chunk.len() as u32).to_le_bytes());
            out.extend(kind);
            out.extend(chunk);
        }
        std::fs::write(path, out)?;
        Ok(())
    }
}

fn bytes<const N: usize, const B: usize>(values: [f32; N]) -> [u8; B] {
    let mut out = [0; B];
    for (to, value) in out.chunks_exact_mut(4).zip(values) {
        to.copy_from_slice(&value.to_le_bytes());
    }
    out
}

fn material(look: &Look, number: usize) -> Value {
    let pictures = [("colour", &look.colour), ("normal", &look.normal), ("shine", &look.shine), ("glow", &look.glow)];
    let mut extras = json!({ "kind": look.kind.name() });
    for (role, file) in pictures {
        if let Some(file) = file {
            extras[role] = json!(file);
        }
    }
    json!({ "name": format!("{}_{number}", look.kind.name()), "extras": extras })
}

/// Writes a model. `levels` go from the nearest to the farthest.
pub fn write_model(path: &Path, levels: &[Shape]) -> Result<()> {
    let mut file = File::default();
    let mut looks: Vec<&Look> = Vec::new();
    let mut meshes = Vec::new();
    for level in levels {
        let mut primitives = Vec::new();
        for section in &level.sections {
            let look = looks.iter().position(|known| **known == section.look).unwrap_or_else(|| {
                looks.push(&section.look);
                looks.len() - 1
            });
            let attributes = file.add_corners(&section.corners, section.has_colours);
            primitives.push(json!({ "attributes": attributes, "indices": file.add_indices(&section.indices), "material": look }));
        }
        meshes.push(json!({ "primitives": primitives }));
    }
    let nodes: Vec<Value> = (0..levels.len()).map(|i| json!({ "name": format!("lod{i}"), "mesh": i })).collect();
    let numbers: Vec<usize> = (0..levels.len()).collect();
    let materials: Vec<Value> = looks.iter().enumerate().map(|(i, look)| material(look, i)).collect();
    file.write(path, json!({ "scenes": [{ "nodes": numbers }], "nodes": nodes, "meshes": meshes, "materials": materials }))
}

/// Writes collision, a primitive for each surface kind. `kinds` are the names of the source's.
pub fn write_solid(path: &Path, faces: &Faces, kinds: &[String]) -> Result<()> {
    let mut file = File::default();
    let (mut primitives, mut materials) = (Vec::new(), Vec::new());
    for (kind, positions, indices) in faces.by_kind() {
        let at = file.add_positions(positions.iter().copied());
        primitives.push(json!({ "attributes": { "POSITION": at }, "indices": file.add_indices(&indices), "material": materials.len() }));
        materials.push(json!({ "name": kinds[kind as usize] }));
    }
    file.write(path, json!({ "scenes": [{ "nodes": [0] }], "nodes": [{ "name": "solid", "mesh": 0 }], "meshes": [{ "primitives": primitives }], "materials": materials }))
}
