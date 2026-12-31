//! The assets that say how a new object looks: its mesh with its materials,
//! and its textures.
use crate::archive::Guid;
use crate::bytes;
use crate::ebx_new::{Class, Kind, Link, List, NewFile, Row};
use crate::Result;

const MESH: Class = Class { kind: Kind { name: "RigidMeshAsset", signature: 0xbf51_cc44 }, size: 168, alignment: 8 };
const MATERIAL: Class = Class { kind: Kind { name: "MeshMaterial", signature: 0x23dd_9e77 }, size: 176, alignment: 8 };
const TEXTURE: Class = Class { kind: Kind { name: "TextureAsset", signature: 0xf1db_cf97 }, size: 40, alignment: 8 };
const MATERIALS: List = List { hash: 0xdcb8_efe3, flags: 0x68, kind: None, inside: None, alignment: 8 };
/// The textures a material gives its shader, by name.
const TEXTURES: List = List {
    hash: 0xf895_78f1,
    flags: 0x48,
    kind: Some(Kind { name: "TextureShaderParameter", signature: 0xd308_c866 }),
    inside: Some(Kind { name: "SurfaceShaderInstanceDataStruct", signature: 0x15ca_82f4 }),
    alignment: 8,
};
/// Where a material keeps what it gives its shader.
const SHADER: usize = 24;

/// What a material gives its shader.
#[derive(Clone)]
pub struct Shading {
    pub shader: (Guid, Guid),
    pub textures: Vec<(String, (Guid, Guid))>,
}

pub struct Material {
    pub guid: Guid,
    pub shading: Shading,
}

/// Which file of settings says how far away the mesh is drawn.
pub struct MeshAsset {
    pub path: String,
    pub guid: Guid,
    pub asset: Guid,
    pub resource: u64,
    pub lod_group: (Guid, Guid),
    pub materials: Vec<Material>,
}

fn floats(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// What a level's list of materials keeps about one of an object's.
pub(crate) const VARIATION: Class =
    Class { kind: Kind { name: "MeshMaterialVariation", signature: 0xb482_e8a3 }, size: 96, alignment: 8 };

pub(crate) fn variation(shading: &Shading) -> Row {
    Row { data: vec![0; VARIATION.size], links: shading.links(SHADER) }
}

impl Shading {
    /// Everything it refers to, for a place this far into an object.
    fn links(&self, at: usize) -> Vec<(usize, Link)> {
        let rows = self.textures.iter().map(|(name, texture)| Row {
            data: vec![0; 16],
            links: vec![(0, Link::Text(name.clone())), (8, Link::Import(texture.0, texture.1))],
        });
        vec![
            (at, Link::Empty),
            (at + 8, Link::Import(self.shader.0, self.shader.1)),
            (at + 16, Link::Rows(TEXTURES, rows.collect())),
            (at + 24, Link::Empty),
            (at + 32, Link::Text(String::new())),
            (at + 40, Link::Empty),
            (at + 48, Link::Empty),
        ]
    }
}

impl MeshAsset {
    pub fn asset(&self) -> Result<Vec<u8>> {
        let mut file = NewFile::new(self.guid);
        let mesh = file.add(MESH, Some(self.asset));
        file.link(mesh, 24, Link::Text(self.path.clone()));
        let references = (0..self.materials.len()).map(|i| Row { data: vec![0; 8], links: vec![(0, Link::Object(i + 1))] });
        file.link(mesh, 32, Link::Rows(MATERIALS, references.collect()));
        file.link(mesh, 56, Link::Import(self.lod_group.0, self.lod_group.1));
        file.link(mesh, 64, Link::Resource(self.resource));
        file.put(mesh, 112, &[0xff; 8]);
        file.put(mesh, 120, &floats(&[0.2, 1.0]));
        file.put(mesh, 128, &2u32.to_le_bytes());
        file.put(mesh, 132, &floats(&[0.3, 1.0]));
        file.put(mesh, 140, &bytes::name_hash(&self.path).to_le_bytes());
        file.put(mesh, 148, &floats(&[85.0]));
        file.put(mesh, 152, &[0, 1, 1, 0, 0, 0, 0, 1]);
        for material in &self.materials {
            let object = file.add(MATERIAL, Some(material.guid));
            material.shading.links(SHADER).into_iter().for_each(|(at, link)| file.link(object, at, link));
            // how it would be divided and moved up close, which is off
            file.put(object, 112, &floats(&[1.0, 12.0, 0.5]));
            file.put(object, 136, &floats(&[1.0, 0.0, 0.75, 20.0, 1.0]));
            file.put(object, 156, &1u32.to_le_bytes());
            file.put(object, 160, &floats(&[0.5, 1.0]));
            file.put(object, 168, &[1]);
        }
        file.to_bytes()
    }
}

/// The asset that names a texture's file.
pub fn texture_asset(path: &str, guid: Guid, asset: Guid, resource: u64) -> Result<Vec<u8>> {
    let mut file = NewFile::new(guid);
    let object = file.add(TEXTURE, Some(asset));
    file.link(object, 24, Link::Text(path.to_owned()));
    file.link(object, 32, Link::Resource(resource));
    file.to_bytes()
}
