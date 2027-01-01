//! New scenery: objects made from a model and its pictures, and their places
//! in a level.
//!
//! An object is a mesh, textures, collision and a blueprint, each a file of
//! its own. All are written from nothing; the game only lends its shader,
//! which has to be compiled for the level.
use std::collections::{HashMap, HashSet};

use glam::{Mat3, Vec3};
use image::RgbaImage;
use sha1::{Digest, Sha1};

use crate::archive::Guid;
use crate::boxes::Bounds;
use crate::bundle_list::Resource;
use crate::ebx_new::{Kind, Link, List, Row};
use crate::ebx_write::Draft;
pub use crate::material::{Look, Surface};
use crate::material::{self, Material, MeshAsset, Shading};
use crate::mesh_new;
use crate::model::Model;
use crate::object::{Body, BodyKind, Collision, Solid as Object};
use crate::physics::{self, Physics, Solid, STOPS_BULLETS, STOPS_SOLDIERS};
use crate::stack::Writer;
use crate::store::Store;
use crate::surface_kind::PLAIN;
use crate::texture::Texture;
use crate::{bytes, kinds, Error, Result};

const PHYSICS: &str = "physics";
const MESH_KIND: u32 = 0x49b1_56d4;
const TEXTURE_KIND: u32 = 0x6bde_20ba;
const PHYSICS_KIND: u32 = 0x4175_9364;
/// A resource's id has this bit; without it the game takes it for an address.
const RESOURCE_MARK: u64 = 1;
/// Says that all of a texture's pixels are in the bundle. The fifth byte is 1
/// for those that are streamed.
const TEXTURE_META: [u8; 16] = [12, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
const TEXTURE_GROUP: &str = "Default";

const GROUP: &str = "StaticModelGroupEntityData";
const MEMBER_SIZE: usize = 192;
/// What a member is, then its first and last part and its place in the list,
/// and how many parts of the collision each copy has.
const MEMBER_ENTITY: usize = 64;
const MEMBER_FIRST_PART: usize = 152;
const MEMBER_NUMBER: usize = 160;
const MEMBER_PARTS: usize = 164;
const PART_BOX_SIZE: usize = 32;
const VARIATION_SIZE: usize = 32;
const VARIATION_MESH: usize = 8;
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
/// The server writes the number of an object and of its copy in 11 bits each.
const MOST_MEMBERS: usize = 2046;
const MOST_PLACES: usize = 2048;
const MATERIALS: List = list(0x60d7_b54b, 0x48, kind("MeshVariationDatabaseMaterial", 0xae3b_a32e));

/// What an object is made from.
pub struct Source {
    /// From near to far; each has a model for every look, which can be empty.
    pub levels: Vec<Vec<Model>>,
    pub looks: Vec<Look>,
    /// Soldiers are stopped by filled pieces cut from this, which should be
    /// simple and closed; bullets by the surface itself.
    pub for_soldiers: Model,
    pub for_bullets: Model,
}

/// A look whose pictures are saved, and what it gives its shader.
#[derive(Clone)]
pub struct Dressed {
    pub name: String,
    pub surface: Surface,
    pub shading: Shading,
}

/// What an object is put together from.
pub struct Parts {
    /// From near to far; each has a model for every look, which can be empty.
    pub levels: Vec<Vec<Model>>,
    pub looks: Vec<Dressed>,
    /// None when nothing touches it.
    pub solids: Vec<Solid>,
    /// How far away it is drawn in which detail. None for what the game has for
    /// things of its size.
    pub distances: Option<(Guid, Guid)>,
    /// What the solids take up, when that is more than what is seen.
    pub solid_bounds: Option<Bounds>,
}

/// An object that is ready to be saved and placed.
pub struct NewObject {
    files: Vec<File>,
    /// The entity in its blueprint, which is what a level refers to.
    entity: (Guid, Guid),
    mesh: (Guid, Guid),
    materials: Vec<Material>,
    bounds: Bounds,
    /// What stops soldiers and bullets, around its own middle.
    solids: Vec<Solid>,
}

/// A file that is ready to be saved.
pub(crate) enum File {
    Ebx(String, Vec<u8>),
    Resource(String, Resource, Vec<u8>),
    /// With the path of the file it belongs to.
    Chunk(String, Guid, Vec<u8>),
    /// With the data of its levels of detail, the nearest first.
    Mesh(String, Resource, Vec<u8>, Vec<(Guid, Vec<u8>)>),
}

/// Ids that are always the same for a name, so that building twice gives the
/// same files.
pub(crate) fn id_of(name: &str) -> Guid {
    let sum = Sha1::digest(name);
    let mut id: Guid = std::array::from_fn(|i| sum[i]);
    // the game's chunk ids all have this bit
    id[15] |= 1;
    id
}

pub(crate) fn resource_id(name: &str) -> u64 {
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
        let mut files = Vec::new();
        let dress = |look: &Look| {
            let shading = shading(store, &mut files, &format!("{path}_{}", look.name.to_lowercase()), look)?;
            Ok(Dressed { name: look.name.clone(), surface: look.surface(), shading })
        };
        let looks = source.looks.iter().map(dress).collect::<Result<Vec<_>>>()?;
        let hulls = physics::hulls(&source.for_soldiers.positions, source.for_soldiers.indices.as_chunks().0)?;
        let mut solids = hulls.iter().map(|hull| Solid::convex(hull, STOPS_SOLDIERS, PLAIN)).collect::<Result<Vec<_>>>()?;
        let triangles: &[[u32; 3]] = source.for_bullets.indices.as_chunks().0;
        solids.extend(Solid::divide(&source.for_bullets.positions, triangles, &vec![PLAIN; triangles.len()], STOPS_BULLETS)?);
        let mut object = NewObject::assemble(store, path, Parts { levels: source.levels, looks, solids, distances: None, solid_bounds: None })?;
        object.files.extend(files);
        Ok(object)
    }

    pub fn assemble(store: &Store, path: &str, parts: Parts) -> Result<NewObject> {
        if parts.looks.is_empty() || parts.levels.iter().any(|level| level.len() != parts.looks.len()) {
            return Err(Error::new("every level of detail needs a model for each look"));
        }
        let mesh_path = format!("{path}_mesh");
        let level = |models: &'_ Vec<Model>| models.iter().enumerate().filter(|(_, model)| !model.indices.is_empty()).map(|(i, _)| i).collect::<Vec<_>>();
        let levels: Vec<mesh_new::Level> = parts.levels.iter().map(|models| {
            let part = |i: usize| mesh_new::Part { name: &parts.looks[i].name, surface: parts.looks[i].surface, material: i as u16, model: &models[i] };
            mesh_new::Level { parts: level(models).into_iter().map(part).collect() }
        }).collect();
        let ids: Vec<Guid> = (0..levels.len()).map(|i| id_of(&format!("{mesh_path}/{i}"))).collect();
        let built = mesh_new::build(&mesh_path, &levels, &ids)?;
        let material = |(i, look): (usize, &Dressed)| Material { guid: id_of(&format!("{path}/material {i}")), way: look.surface.way().number, shading: look.shading.clone() };
        let mesh = (id_of(&mesh_path), id_of(&format!("{mesh_path}/asset")));
        let resource = Resource { kind: MESH_KIND, id: resource_id(&mesh_path), meta: built.meta };
        let asset = MeshAsset {
            path: mesh_path.clone(),
            guid: mesh.0,
            asset: mesh.1,
            resource: resource.id,
            lod_group: match parts.distances {
                Some(distances) => distances,
                None => reference(store, material::lod_group((built.bounds.high - built.bounds.low).length()))?,
            },
            materials: parts.looks.iter().enumerate().map(material).collect(),
        };
        let mut files = vec![File::Ebx(mesh_path.clone(), asset.asset()?), File::Mesh(mesh_path, resource, built.file, built.chunks)];
        let bounds = parts.solid_bounds.map_or(built.bounds, |solid| solid.with(&built.bounds));
        let collision = if parts.solids.is_empty() { None } else { Some(add_collision(&mut files, path, &parts.solids)?) };
        let stuff = parts.solids.first().map_or(PLAIN, Solid::material);
        let object = Object {
            path: path.to_owned(),
            guid: id_of(path),
            blueprint: id_of(&format!("{path}/blueprint")),
            entity: id_of(&format!("{path}/entity")),
            mesh,
            collision,
            low: bounds.low,
            high: bounds.high,
            bodies: [(BodyKind::Collision, STOPS_SOLDIERS[0]), (BodyKind::Raycast, STOPS_BULLETS[2])]
                .into_iter()
                .enumerate()
                .map(|(i, (kind, stops))| Body { kind, stops, material: stuff, lists_part: i == 0 })
                .collect(),
            ids: entity_ids(path),
        };
        files.push(File::Ebx(path.to_owned(), object.blueprint()?));
        Ok(NewObject { files, entity: (object.guid, object.entity), mesh, materials: asset.materials, bounds, solids: parts.solids })
    }

    pub fn is_solid(&self) -> bool {
        !self.solids.is_empty()
    }

    /// Its data files, which name others that have to be there too.
    pub fn data(&self) -> impl Iterator<Item = &[u8]> {
        self.files.iter().filter_map(File::data)
    }

    pub fn bounds(&self) -> Bounds {
        self.bounds
    }

    /// Save its files as new ones of a bundle that the level loads.
    pub fn save(&self, output: &Writer, bundle: &str) -> Result<()> {
        self.files.iter().try_for_each(|file| file.save(output, bundle))
    }
}

impl File {
    /// What is in it, if it is a data file.
    pub fn data(&self) -> Option<&[u8]> {
        match self {
            File::Ebx(_, data) => Some(data),
            _ => None,
        }
    }

    pub fn save(&self, output: &Writer, bundle: &str) -> Result<()> {
        match self {
            File::Ebx(path, data) => output.new_ebx(bundle, path, data),
            File::Resource(path, resource, data) => output.new_resource(bundle, path, *resource, data),
            File::Chunk(owner, guid, data) => output.new_chunk(bundle, owner, guid, data),
            File::Mesh(path, resource, data, levels) => output.new_mesh(bundle, path, *resource, data.clone(), levels),
        }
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

/// Add an object's own collision file and what names it. Returns the ids to
/// refer to that by.
fn add_collision(files: &mut Vec<File>, path: &str, solids: &[Solid]) -> Result<(Guid, Guid)> {
    let path = format!("{path}.physics");
    let resource = Resource { kind: PHYSICS_KIND, id: resource_id(&path), meta: [0; 16] };
    let collision = Collision {
        path: path.clone(),
        guid: id_of(&path),
        asset: id_of(&format!("{path}/asset")),
        resource: resource.id,
        materials: vec![solids[0].material()],
    };
    files.push(File::Ebx(path.clone(), collision.asset()?));
    files.push(File::Resource(path, resource, Physics::object(solids)?.to_bytes()?));
    Ok((collision.guid, collision.asset))
}

/// What a look gives its shader. Adds the files of its textures, whose names
/// start with `name`.
fn shading(store: &Store, files: &mut Vec<File>, name: &str, look: &Look) -> Result<Shading> {
    let textures = look.paint().into_iter().map(|painted| {
        let asset = texture(files, &format!("{name}_{}", painted.ending), &painted.image, painted.is_colour)?;
        Ok((painted.parameter.to_owned(), asset))
    });
    shading_of(store, look.surface(), textures.collect::<Result<_>>()?, look.values())
}

/// What a surface gives its shader, when its pictures are saved.
pub(crate) fn shading_of(store: &Store, surface: Surface, textures: Vec<(String, (Guid, Guid))>, values: Vec<material::Value>) -> Result<Shading> {
    let way = surface.way();
    let choices = way.choice.iter().map(|(choice, file)| Ok(((*choice).to_owned(), reference(store, file)?))).collect::<Result<_>>()?;
    Ok(Shading { shader: reference(store, way.shader)?, choices, textures, values })
}

fn texture(files: &mut Vec<File>, path: &str, image: &RgbaImage, is_colour: bool) -> Result<(Guid, Guid)> {
    texture_files(files, path, TEXTURE_GROUP, |chunk| Texture::new(image, is_colour, chunk))
}

/// The ids of a new texture: of its file, and of the asset in it.
pub(crate) fn texture_ids(path: &str) -> (Guid, Guid) {
    (id_of(path), id_of(&format!("{path}/asset")))
}

/// Add the files of a new texture. `group` is the game's name for how it is
/// treated. Returns the ids to refer to it by.
pub(crate) fn texture_files(files: &mut Vec<File>, path: &str, group: &str, make: impl FnOnce(Guid) -> Result<(Texture, Vec<u8>)>) -> Result<(Guid, Guid)> {
    let chunk = id_of(&format!("{path}/pixels"));
    let (texture, data) = make(chunk)?;
    let resource = Resource { kind: TEXTURE_KIND, id: resource_id(path), meta: TEXTURE_META };
    let asset = texture_ids(path);
    files.push(File::Ebx(path.to_owned(), material::texture_asset(path, asset.0, asset.1, resource.id)?));
    files.push(File::Resource(path.to_owned(), resource, texture.header(path, group)));
    files.push(File::Chunk(path.to_owned(), chunk, data));
    Ok(asset)
}

/// Where an object stands, and which way.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    pub turn: Mat3,
    pub at: Vec3,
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

fn turns(places: &[Place]) -> Vec<(Mat3, Vec3)> {
    places.iter().map(|place| (place.turn, place.at)).collect()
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
        self.add_unplanted(object, places)?;
        self.physics.plant()
    }

    /// The collision's tree has to be planted after the last object.
    fn add_unplanted(&mut self, object: &NewObject, places: &[Place]) -> Result<()> {
        if places.is_empty() {
            return Err(Error::new("the object stands nowhere"));
        }
        if places.len() > MOST_PLACES || self.scenery.list(self.scenery.field(self.group, "MemberDatas")?)?.1 >= MOST_MEMBERS {
            return Err(Error::new(format!("a part of a map has at most {MOST_MEMBERS} objects, each at {MOST_PLACES} places")));
        }
        self.add_materials(object)?;
        if !object.is_solid() {
            return self.add_member(object, places, None);
        }
        let first_part = self.physics.add_copies(&object.solids, &turns(places))?;
        self.add_parts(object, places.len(), first_part)?;
        self.add_member(object, places, Some(first_part))
    }

    /// Make an object the level's only scenery.
    pub fn replace(&mut self, object: &NewObject, places: &[Place]) -> Result<()> {
        let members = self.scenery.field(self.group, "MemberDatas")?;
        let boxes = self.scenery.field(self.group, "PartBoundingBoxes")?;
        let materials = self.parts.at(0)? + PART_MATERIALS;
        let stock_parts = self.scenery.list(boxes)?.1;
        self.add(object, places)?;

        let is_ours = |level: &Draft, at: usize| level.imported(at + MEMBER_ENTITY) == Some(object.entity);
        self.scenery.keep_rows(members, MEMBER_SIZE, &is_ours)?;
        let member = self.scenery.list(members)?.0;
        let last_part = places.len() as u32 - 1;
        self.scenery.put(member + MEMBER_FIRST_PART, bytemuck::bytes_of(&[0, last_part, 0]))?;
        let first_box = self.scenery.list(boxes)?.0 + stock_parts * PART_BOX_SIZE;
        self.scenery.keep_rows(boxes, PART_BOX_SIZE, &|_, at| at >= first_box)?;
        let first_material = self.parts.list(materials)?.0 + stock_parts * size_of::<u32>();
        self.parts.keep_rows(materials, size_of::<u32>(), &|_, at| at >= first_material)?;
        self.physics = Physics::level();
        self.physics.add_copies(&object.solids, &turns(places))?;
        self.physics.plant()
    }

    /// Make these objects the level's only scenery.
    pub fn replace_all(&mut self, objects: &[(NewObject, Vec<Place>)]) -> Result<()> {
        // the first takes the place of what was there, which is solid
        let first = objects.iter().position(|(object, _)| object.is_solid()).ok_or_else(|| Error::new("a level needs a solid object"))?;
        self.replace(&objects[first].0, &objects[first].1)?;
        let others = objects.iter().enumerate().filter(|(number, _)| *number != first).map(|(_, object)| object);
        others.into_iter().try_for_each(|(object, places)| self.add_unplanted(object, places))?;
        self.physics.plant()
    }

    /// Leave out the materials of all else, and every reference to files that
    /// only those need. For a world that has nothing but these objects.
    pub fn forget_others(&mut self, objects: &[(NewObject, Vec<Place>)]) -> Result<()> {
        let meshes: HashSet<Guid> = objects.iter().map(|(object, _)| object.mesh.0).collect();
        let shadings = objects.iter().flat_map(|(object, _)| &object.materials).map(|material| &material.shading);
        let mut used: HashSet<Guid> = shadings.flat_map(Shading::files).collect();
        used.extend(&meshes);
        let entries = self.materials.field(0, "Entries")?;
        self.materials.keep_rows(entries, VARIATION_SIZE, &|file, row| file.imported(row + VARIATION_MESH).is_some_and(|(mesh, _)| meshes.contains(&mesh)))?;
        self.materials.forget_files(&|file| used.contains(file))
    }

    /// The number of the object that holds the scenery.
    pub fn group(&self) -> usize {
        self.group
    }

    /// The materials of all that the level can show.
    pub fn materials(&mut self) -> &mut Draft {
        &mut self.materials
    }

    /// The level's own file, to change what else is in it.
    pub fn file(&mut self) -> &mut Draft {
        &mut self.scenery
    }

    /// A mesh is only drawn when the level lists its materials.
    fn add_materials(&mut self, object: &NewObject) -> Result<()> {
        let id_for = |material: &Material| id_of(&format!("{}/{} in the level", self.path, bytes::hex(&material.guid)));
        for material in &object.materials {
            self.materials.insert(&material::VARIATION, id_for(material), &material::variation(&material.shading))?;
        }
        let mut rows = Vec::new();
        for material in &object.materials {
            let variation = self.materials.number_of(&id_for(material)).ok_or_else(|| Error::new("a material was lost"))?;
            let mut data = vec![0; 40];
            data[16..32].copy_from_slice(&material.shading.shader.0);
            data[32..36].copy_from_slice(&material.way.to_le_bytes());
            rows.push(Row { data, links: vec![(0, Link::Import(object.mesh.0, material.guid)), (8, Link::Object(variation))] });
        }
        let entries = self.materials.field(0, "Entries")?;
        let at = self.materials.grow(entries, 1, VARIATION_SIZE)?;
        let links = vec![(0, Link::Rows(MATERIALS, rows)), (8, Link::Import(object.mesh.0, object.mesh.1))];
        self.materials.put_row(at, &Row { data: vec![0; VARIATION_SIZE], links })
    }

    /// The level has a box and a material for every part of its collision.
    fn add_parts(&mut self, object: &NewObject, count: usize, first_part: u32) -> Result<()> {
        let bounds = object.bounds;
        let stuff = object.solids.first().map_or(PLAIN, Solid::material);
        let boxes = self.scenery.field(self.group, "PartBoundingBoxes")?;
        let materials = self.parts.at(0)? + PART_MATERIALS;
        if self.scenery.list(boxes)?.1 != first_part as usize || self.parts.list(materials)?.1 != first_part as usize {
            return Err(Error::new("the level's parts do not match its collision"));
        }
        let row = self.scenery.grow(boxes, count, PART_BOX_SIZE)?;
        let corners = [bounds.low.extend(0.0).to_array(), bounds.high.extend(0.0).to_array()];
        (0..count).try_for_each(|i| self.scenery.put(row + i * PART_BOX_SIZE, bytemuck::bytes_of(&corners)))?;
        let row = self.parts.grow(materials, count, 4)?;
        (0..count).try_for_each(|i| self.parts.put(row + 4 * i, &stuff.to_le_bytes()))
    }

    fn add_member(&mut self, object: &NewObject, places: &[Place], first_part: Option<u32>) -> Result<()> {
        let count = places.len();
        let transforms = places.iter().map(|place| {
            let rows = [place.turn.x_axis, place.turn.y_axis, place.turn.z_axis, place.at].map(|v| v.extend(0.0).to_array());
            Row { data: bytemuck::bytes_of(&rows).to_vec(), links: Vec::new() }
        });
        let mut links: Vec<(usize, Link)> = EMPTY.iter().chain([&LAST_EMPTY]).map(|&at| (at, Link::Empty)).collect();
        links.push((SUB_VARIATIONS.0, Link::Rows(SUB_VARIATIONS.1, plain_rows(count, &[0; 4]))));
        links.push((56, Link::Import(object.mesh.0, object.mesh.1)));
        links.push((MEMBER_ENTITY, Link::Import(object.entity.0, object.entity.1)));
        links.push((PLACES.0, Link::Rows(PLACES.1, transforms.collect())));
        links.push((PART_INFO.0, Link::Rows(PART_INFO.1, plain_rows(1, &[0; PART_INFO_SIZE]))));
        links.push((SHOWN.0, Link::Rows(SHOWN.1, plain_rows(count, &[1]))));

        let members = self.scenery.field(self.group, "MemberDatas")?;
        let (start, known) = self.scenery.list(members)?;
        let word = |level: &Draft, at: usize| bytes::u32_le(level.read(at, 4)?, 0);
        // The server stops at the first object without parts and never sees
        // what is behind it, so solid ones have to come first.
        let mut number = if first_part.is_some() { 0 } else { known };
        while number < known && word(&self.scenery, start + number * MEMBER_SIZE + MEMBER_PARTS)? > 0 {
            number += 1;
        }
        let mut data = vec![0; MEMBER_SIZE];
        let (first, last, each) = first_part.map_or((u32::MAX, u32::MAX, 0), |first| (first, first + count as u32 - 1, 1));
        // no health, its parts, its number, how many parts each, how many, one part inside each
        let words = [u32::MAX, u32::MAX, first, last, number as u32, each, count as u32, 0, 1];
        data[144..180].copy_from_slice(bytemuck::cast_slice(&words));
        let at = self.scenery.grow_at(members, number, 1, MEMBER_SIZE)?;
        for behind in number + 1..=known {
            self.scenery.put(start + behind * MEMBER_SIZE + MEMBER_NUMBER, &(behind as u32).to_le_bytes())?;
        }
        self.scenery.put_row(at, &Row { data, links })
    }

    /// Its four files: the world, its materials, and its collision with the
    /// asset beside it.
    pub fn files(&self) -> Result<([&Draft; 3], Vec<u8>)> {
        Ok(([&self.scenery, &self.materials, &self.parts], self.physics.to_bytes()?))
    }

    pub fn physics(&self) -> &Physics {
        &self.physics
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
            File::Mesh(_, _, _, levels) => {
                *out.entry("chunks").or_default() += levels.len();
                "files"
            }
        };
        *out.entry(sort).or_default() += 1;
    }
    out
}
