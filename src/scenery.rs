//! New scenery: objects made from a model and its pictures, and their places
//! in a level.
//!
//! An object is a mesh, textures, collision and a blueprint, each a file of
//! its own. All are written from nothing; the game only lends its shader,
//! which has to be compiled for the level.
use std::collections::HashMap;

use glam::{Mat3, Vec3};
use image::RgbaImage;
use sha1::{Digest, Sha1};

use crate::archive::Guid;
use crate::boxes::Bounds;
use crate::bundle_list::Resource;
use crate::ebx_new::{Kind, Link, List, Row};
use crate::ebx_write::Draft;
use crate::material::{self, Material, MeshAsset, Shading};
use crate::mesh_new;
use crate::model::Model;
use crate::object::{Body, BodyKind, Collision, Solid as Object};
use crate::physics::{self, Hull, Physics, Solid, STOPS_BULLETS, STOPS_SOLDIERS};
use crate::stack::Writer;
use crate::store::Store;
use crate::texture::Texture;
use crate::{bytes, kinds, Error, Result};

const PHYSICS: &str = "physics";
const MESH_KIND: u32 = 0x49b1_56d4;
const TEXTURE_KIND: u32 = 0x6bde_20ba;
const PHYSICS_KIND: u32 = 0x4175_9364;
/// A resource's id has this bit; without it the game takes it for an address.
const RESOURCE_MARK: u64 = 1;
/// Says that all of a texture's pixels are in the bundle.
const TEXTURE_META: [u8; 16] = [12, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
const TEXTURE_GROUP: &str = "Default";
/// What a part is made of when nothing more is said.
const PLAIN: u32 = 0x80;

/// The game's shader for props, and which way of it is used: a colour and a
/// normal texture, nothing else. Hundreds of objects on each map do.
const SHADER: &str = "common/shaders/_presets/proppreset/ss_proppreset";
const SHADER_WAY: ([u8; 16], u32) =
    ([0x2e, 0xd3, 0x85, 0x73, 0xf2, 0xa7, 0x2f, 0x45, 0x8f, 0xc4, 0x2b, 0x91, 0x27, 0xb2, 0x3c, 0xbc], 0xa0b0_2c04);
const COLOUR: &str = "_BaseColor";
const NORMAL: &str = "_Normal";
/// The game's setting for how far away large things are drawn.
const LOD_GROUP: &str = "common/lodgroups/props_large";

const GROUP: &str = "StaticModelGroupEntityData";
const MEMBER_SIZE: usize = 192;
/// Its place in the list, and how many parts of the collision each copy has.
const MEMBER_NUMBER: usize = 160;
const MEMBER_PARTS: usize = 164;
const PART_BOX_SIZE: usize = 32;
const VARIATION_SIZE: usize = 32;
/// Where the asset beside a level's collision lists its parts' materials.
const PART_MATERIALS: usize = 48;

const fn kind(name: &'static str, signature: u32) -> Option<Kind> {
    Some(Kind { name, signature })
}

const fn list(hash: u32, flags: u16, kind: Option<Kind>) -> List {
    List { hash, flags, kind, inside: None, alignment: 16 }
}

// a member's lists that plain scenery fills in, by where they are in it
const SUB_VARIATIONS: (usize, List) = (48, list(0xc5b2_6c24, 0x208, None));
const PLACES: (usize, List) = (80, list(0x2a67_b742, 0x48, kind("101dce064e9a64fc2a9fa9d482576ffa", 0x5e6d_8c37)));
const PART_INFO: (usize, List) = (96, list(0x97c7_eeb6, 0x48, kind("PhysicsPartInfo", 0x9e4d_35b5)));
const SHOWN: (usize, List) = (128, list(0x0e67_fa1f, 0x148, None));
const EMPTY: [usize; 10] = [0, 8, 24, 32, 40, 72, 88, 104, 112, 120];
const LAST_EMPTY: usize = 136;
const PART_INFO_SIZE: usize = 16;
const MATERIALS: List = list(0x60d7_b54b, 0x48, kind("MeshVariationDatabaseMaterial", 0xae3b_a32e));

/// How one part of a model looks.
pub struct Look {
    pub name: String,
    pub colour: RgbaImage,
    /// None where the surface has no more detail than the model.
    pub normal: Option<RgbaImage>,
}

/// What an object is made from.
pub struct Source {
    /// From near to far; each has a model for every look.
    pub levels: Vec<Vec<Model>>,
    pub looks: Vec<Look>,
    /// Soldiers are stopped by filled pieces cut from this, which should be
    /// simple and closed; bullets by the surface itself.
    pub for_soldiers: Model,
    pub for_bullets: Model,
}

/// An object that is ready to be saved and placed.
pub struct NewObject {
    files: Vec<File>,
    /// The entity in its blueprint, which is what a level refers to.
    entity: (Guid, Guid),
    mesh: (Guid, Guid),
    materials: Vec<Material>,
    bounds: Bounds,
    for_soldiers: Vec<Hull>,
    for_bullets: Model,
}

enum File {
    Ebx(String, Vec<u8>),
    Resource(String, Resource, Vec<u8>),
    /// With the path of the file it belongs to.
    Chunk(String, Guid, Vec<u8>),
}

/// Ids that are always the same for a name, so that building twice gives the
/// same files.
fn id_of(name: &str) -> Guid {
    let sum = Sha1::digest(name);
    let mut id: Guid = std::array::from_fn(|i| sum[i]);
    // the game's chunk ids all have this bit
    id[15] |= 1;
    id
}

fn resource_id(name: &str) -> u64 {
    let id = id_of(&format!("{name}/resource"));
    u64::from_le_bytes(std::array::from_fn(|i| id[i])) | RESOURCE_MARK
}

/// The id of a file of the game's, and of its main object.
fn reference(store: &Store, path: &str) -> Result<(Guid, Guid)> {
    let file = Draft::parse(&read(store, path, kinds::EBX)?)?;
    Ok((file.guid(), file.object_guid(0).ok_or_else(|| Error::new(format!("{path} has no main object")))?))
}

fn read(store: &Store, path: &str, kind: &str) -> Result<Vec<u8>> {
    let file = store.find(path, kind).ok_or_else(|| Error::new(format!("the game has no {kind} {path}")))?;
    store.read(&store.index.entries[file])
}

impl NewObject {
    /// `path` is what the object will be called, in lower case.
    pub fn new(store: &Store, path: &str, source: Source) -> Result<NewObject> {
        if source.looks.is_empty() || source.levels.iter().any(|level| level.len() != source.looks.len()) {
            return Err(Error::new("every level of detail needs a model for each look"));
        }
        let mut files = Vec::new();
        let shader = reference(store, SHADER)?;
        let mut materials = Vec::new();
        for (i, look) in source.looks.iter().enumerate() {
            let flat = RgbaImage::from_pixel(4, 4, image::Rgba([128, 128, 0, 255]));
            let name = format!("{path}_{}", look.name.to_lowercase());
            let colour = texture(&mut files, &format!("{name}_cs"), &look.colour, true)?;
            let normal = texture(&mut files, &format!("{name}_nm"), look.normal.as_ref().unwrap_or(&flat), false)?;
            let textures = vec![(COLOUR.to_owned(), colour), (NORMAL.to_owned(), normal)];
            materials.push(Material { guid: id_of(&format!("{path}/material {i}")), shading: Shading { shader, textures } });
        }

        let mesh_path = format!("{path}_mesh");
        let levels: Vec<mesh_new::Level> = source
            .levels
            .iter()
            .map(|models| mesh_new::Level { sections: source.looks.iter().map(|l| l.name.as_str()).zip(models).collect() })
            .collect();
        let ids: Vec<Guid> = (0..levels.len()).map(|i| id_of(&format!("{mesh_path}/{i}"))).collect();
        let built = mesh_new::build(&mesh_path, &levels, &ids)?;
        let mesh = (id_of(&mesh_path), id_of(&format!("{mesh_path}/asset")));
        let resource = Resource { kind: MESH_KIND, id: resource_id(&mesh_path), meta: built.meta };
        let asset = MeshAsset {
            path: mesh_path.clone(),
            guid: mesh.0,
            asset: mesh.1,
            resource: resource.id,
            lod_group: reference(store, LOD_GROUP)?,
            materials,
        };
        files.push(File::Ebx(mesh_path.clone(), asset.asset()?));
        files.extend(built.chunks.into_iter().map(|(id, data)| File::Chunk(mesh_path.clone(), id, data)));
        files.push(File::Resource(mesh_path, resource, built.file));

        let collision_path = format!("{path}.physics");
        let for_soldiers = physics::hulls(&source.for_soldiers.positions, source.for_soldiers.indices.as_chunks().0)?;
        let mut solids = filled(&for_soldiers, &Place::HERE)?;
        solids.extend(divide(&source.for_bullets, STOPS_BULLETS, &Place::HERE)?);
        let resource = Resource { kind: PHYSICS_KIND, id: resource_id(&collision_path), meta: [0; 16] };
        let collision = Collision {
            path: collision_path.clone(),
            guid: id_of(&collision_path),
            asset: id_of(&format!("{collision_path}/asset")),
            resource: resource.id,
            materials: vec![PLAIN],
        };
        files.push(File::Ebx(collision_path.clone(), collision.asset()?));
        files.push(File::Resource(collision_path, resource, Physics::object(&solids, PLAIN).to_bytes()?));

        let object = Object {
            path: path.to_owned(),
            guid: id_of(path),
            blueprint: id_of(&format!("{path}/blueprint")),
            entity: id_of(&format!("{path}/entity")),
            mesh,
            collision: (collision.guid, collision.asset),
            low: built.bounds.low,
            high: built.bounds.high,
            bodies: [(BodyKind::Collision, STOPS_SOLDIERS[0]), (BodyKind::Raycast, STOPS_BULLETS[2])]
                .into_iter()
                .enumerate()
                .map(|(i, (kind, stops))| Body { kind, stops, material: PLAIN, lists_part: i == 0 })
                .collect(),
            ids: entity_ids(path),
        };
        files.push(File::Ebx(path.to_owned(), object.blueprint()?));
        Ok(NewObject {
            files,
            entity: (object.guid, object.entity),
            mesh,
            materials: asset.materials,
            bounds: built.bounds,
            for_soldiers,
            for_bullets: source.for_bullets,
        })
    }

    /// Save its files as new ones of a bundle that the level loads.
    pub fn save(&self, output: &Writer, bundle: &str) -> Result<()> {
        self.files.iter().try_for_each(|file| match file {
            File::Ebx(path, data) => output.new_ebx(bundle, path, data),
            File::Resource(path, resource, data) => output.new_resource(bundle, path, *resource, data),
            File::Chunk(owner, guid, data) => output.new_chunk(bundle, owner, guid, data),
        })
    }
}

/// Numbers that tell an object's parts apart. Their high bits say what sort
/// each is, as in the game's objects.
fn entity_ids(path: &str) -> [u32; 5] {
    const SORTS: [u32; 5] = [0x1e00_0000, 0, 0x0600_0000, 0x0100_0000, 0x0100_0000];
    std::array::from_fn(|i| {
        let id = id_of(&format!("{path}/part {i}"));
        SORTS[i] | u32::from_le_bytes([id[0], id[1], id[2], 0])
    })
}

fn texture(files: &mut Vec<File>, path: &str, image: &RgbaImage, is_colour: bool) -> Result<(Guid, Guid)> {
    let chunk = id_of(&format!("{path}/pixels"));
    let (texture, data) = Texture::new(image, is_colour, chunk)?;
    let resource = Resource { kind: TEXTURE_KIND, id: resource_id(path), meta: TEXTURE_META };
    let asset = (id_of(path), id_of(&format!("{path}/asset")));
    files.push(File::Ebx(path.to_owned(), material::texture_asset(path, asset.0, asset.1, resource.id)?));
    files.push(File::Resource(path.to_owned(), resource, texture.header(path, TEXTURE_GROUP)));
    files.push(File::Chunk(path.to_owned(), chunk, data));
    Ok(asset)
}

fn filled(hulls: &[Hull], place: &Place) -> Result<Vec<Solid>> {
    let put = |hull: &Hull| Hull { points: hull.points.iter().map(|p| place.turn * *p + place.at).collect(), faces: hull.faces.clone() };
    hulls.iter().map(|hull| Solid::convex(&put(hull), STOPS_SOLDIERS)).collect()
}

fn divide(model: &Model, surface: [u32; 3], place: &Place) -> Result<Vec<Solid>> {
    let points: Vec<Vec3> = model.positions.iter().map(|p| place.turn * *p + place.at).collect();
    Solid::divide(&points, model.indices.as_chunks().0, surface)
}

/// Where an object stands, and which way.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    pub turn: Mat3,
    pub at: Vec3,
}

impl Place {
    const HERE: Place = Place { turn: Mat3::IDENTITY, at: Vec3::ZERO };
}

/// A level that is being changed: its scenery, materials and collision.
pub struct Level {
    path: String,
    scenery: Draft,
    group: usize,
    materials: Draft,
    physics: Physics,
    /// The asset beside the collision, which lists what each part is made of.
    parts: Draft,
}

fn plain_rows(count: usize, value: &[u8]) -> Vec<Row> {
    (0..count).map(|_| Row { data: value.to_vec(), links: Vec::new() }).collect()
}

impl Level {
    /// `path` names a part of a level, such as one game mode's.
    pub fn open(store: &Store, path: &str) -> Result<Level> {
        let scenery = Draft::parse(&read(store, path, kinds::EBX)?)?;
        let group = (0..scenery.len()).find(|&i| scenery.kind(i).is_some_and(|k| k.name == GROUP));
        let collision = format!("{path}/staticmodelgroup.physics");
        Ok(Level {
            path: path.to_owned(),
            group: group.ok_or_else(|| Error::new(format!("{path} has no scenery")))?,
            scenery,
            materials: Draft::parse(&read(store, &format!("{path}/meshvariationdb_win32"), kinds::EBX)?)?,
            physics: Physics::parse(&read(store, &collision, PHYSICS)?)?,
            parts: Draft::parse(&read(store, &collision, kinds::EBX)?)?,
        })
    }

    /// Put an object in the level, once for each place.
    pub fn add(&mut self, object: &NewObject, places: &[Place]) -> Result<()> {
        if places.is_empty() {
            return Err(Error::new("the object stands nowhere"));
        }
        self.add_materials(object)?;
        let mut solids = Vec::new();
        for place in places {
            let mut part = filled(&object.for_soldiers, place)?;
            part.extend(divide(&object.for_bullets, STOPS_BULLETS, place)?);
            solids.push(part);
        }
        let first_part = self.physics.add(&solids, PLAIN)?;
        self.add_parts(object.bounds, places.len(), first_part)?;
        self.add_member(object, places, first_part)
    }

    /// A mesh is only drawn when the level lists its materials.
    fn add_materials(&mut self, object: &NewObject) -> Result<()> {
        let mut rows = Vec::new();
        for material in &object.materials {
            let id = id_of(&format!("{}/{} in the level", self.path, crate::bytes::hex(&material.guid)));
            let variation = self.materials.insert(&material::VARIATION, id, &material::variation(&material.shading))?;
            let mut data = vec![0; 40];
            data[16..32].copy_from_slice(&SHADER_WAY.0);
            data[32..36].copy_from_slice(&SHADER_WAY.1.to_le_bytes());
            rows.push(Row { data, links: vec![(0, Link::Import(object.mesh.0, material.guid)), (8, Link::Object(variation))] });
        }
        let entries = self.materials.field(0, "Entries")?;
        let at = self.materials.grow(entries, 1, VARIATION_SIZE)?;
        let links = vec![(0, Link::Rows(MATERIALS, rows)), (8, Link::Import(object.mesh.0, object.mesh.1))];
        self.materials.put_row(at, &Row { data: vec![0; VARIATION_SIZE], links })
    }

    /// The level has a box and a material for every part of its collision.
    fn add_parts(&mut self, bounds: Bounds, count: usize, first_part: u32) -> Result<()> {
        let boxes = self.scenery.field(self.group, "PartBoundingBoxes")?;
        let materials = self.parts.at(0)? + PART_MATERIALS;
        if self.scenery.list(boxes)?.1 != first_part as usize || self.parts.list(materials)?.1 != first_part as usize {
            return Err(Error::new("the level's parts do not match its collision"));
        }
        let row = self.scenery.grow(boxes, count, PART_BOX_SIZE)?;
        let corners = [bounds.low.extend(0.0).to_array(), bounds.high.extend(0.0).to_array()];
        (0..count).try_for_each(|i| self.scenery.put(row + i * PART_BOX_SIZE, bytemuck::bytes_of(&corners)))?;
        let row = self.parts.grow(materials, count, 4)?;
        (0..count).try_for_each(|i| self.parts.put(row + 4 * i, &PLAIN.to_le_bytes()))
    }

    fn add_member(&mut self, object: &NewObject, places: &[Place], first_part: u32) -> Result<()> {
        let count = places.len();
        let transforms = places.iter().map(|place| {
            let rows = [place.turn.x_axis, place.turn.y_axis, place.turn.z_axis, place.at].map(|v| v.extend(0.0).to_array());
            Row { data: bytemuck::bytes_of(&rows).to_vec(), links: Vec::new() }
        });
        let mut links: Vec<(usize, Link)> = EMPTY.iter().chain([&LAST_EMPTY]).map(|&at| (at, Link::Empty)).collect();
        links.push((SUB_VARIATIONS.0, Link::Rows(SUB_VARIATIONS.1, plain_rows(count, &[0; 4]))));
        links.push((56, Link::Import(object.mesh.0, object.mesh.1)));
        links.push((64, Link::Import(object.entity.0, object.entity.1)));
        links.push((PLACES.0, Link::Rows(PLACES.1, transforms.collect())));
        links.push((PART_INFO.0, Link::Rows(PART_INFO.1, plain_rows(1, &[0; PART_INFO_SIZE]))));
        links.push((SHOWN.0, Link::Rows(SHOWN.1, plain_rows(count, &[1]))));

        let members = self.scenery.field(self.group, "MemberDatas")?;
        let (start, known) = self.scenery.list(members)?;
        let word = |level: &Draft, at: usize| bytes::u32_le(level.read(at, 4)?, 0);
        // The server stops at the first object without parts and never sees
        // what is behind it, so solid ones have to come first.
        let mut number = 0;
        while number < known && word(&self.scenery, start + number * MEMBER_SIZE + MEMBER_PARTS)? > 0 {
            number += 1;
        }
        let mut data = vec![0; MEMBER_SIZE];
        let last_part = first_part + count as u32 - 1;
        // no health, its parts, its number, one part each, how many, one body
        let words = [u32::MAX, u32::MAX, first_part, last_part, number as u32, 1, count as u32, 0, 1];
        data[144..180].copy_from_slice(bytemuck::cast_slice(&words));
        let at = self.scenery.grow_at(members, number, 1, MEMBER_SIZE)?;
        for behind in number + 1..=known {
            self.scenery.put(start + behind * MEMBER_SIZE + MEMBER_NUMBER, &(behind as u32).to_le_bytes())?;
        }
        self.scenery.put_row(at, &Row { data, links })
    }

    pub fn save(&self, output: &Writer) -> Result<()> {
        let collision = format!("{}/staticmodelgroup.physics", self.path);
        output.file(&self.path, kinds::EBX, &self.scenery.to_bytes())?;
        output.file(&format!("{}/meshvariationdb_win32", self.path), kinds::EBX, &self.materials.to_bytes())?;
        output.file(&collision, kinds::EBX, &self.parts.to_bytes())?;
        output.file(&collision, PHYSICS, &self.physics.to_bytes()?)
    }
}

/// Several models as one, such as for a solid shape.
pub fn joined<'a>(models: impl IntoIterator<Item = &'a Model>) -> Model {
    mesh_new::together(models.into_iter())
}

/// What an object's files are called, by how many of each there are.
pub fn summary(object: &NewObject) -> HashMap<&'static str, usize> {
    let mut out = HashMap::new();
    for file in &object.files {
        let sort = match file {
            File::Ebx(..) => "assets",
            File::Resource(..) => "files",
            File::Chunk(..) => "chunks",
        };
        *out.entry(sort).or_default() += 1;
    }
    out
}
