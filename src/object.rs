//! A solid object of its own: the blueprint that says what it is, and the
//! asset that names its collision.
//!
//! The values here are the ones that every plain, solid, unmoving object in
//! the game has. What differs between objects is in `Solid`.
use glam::Vec3;

use crate::archive::Guid;
use crate::boxes::Bounds;
use crate::ebx_new::{Class, Kind, Link, List, NewFile, Row};
use crate::Result;

const fn kind(name: &'static str, signature: u32) -> Kind {
    Kind { name, signature }
}

const fn class(name: &'static str, signature: u32, size: usize) -> Class {
    Class { kind: kind(name, signature), size, alignment: 16 }
}

const BLUEPRINT: Class = class("ObjectBlueprint", 0x255d_c6f8, 120);
const ENTITY: Class = class("StaticModelEntityData", 0x79cc_d014, 240);
const PART: Class = class("PartData", 0xdd0f_eba2, 128);
const BODY: Class = class("RigidBodyData", 0x63f9_e136, 272);
const HEALTH: Class = class("StaticModelHealthComponentData", 0x7461_3a14, 112);
const PHYSICS: Class = class("FBPhysicsComponentData", 0xbf0b_f172, 144);
const MAPPING: Class = class("SourcePartMappingComponentData", 0x8944_09ba, 112);
const PART_STATE: Class = class("PartState", 0x18fa_4cf1, 48);
const COLLISION: Class = class("PhysicsAsset", 0xecd1_56ad, 96);

const fn list(hash: u32, flags: u16, kind: Option<Kind>, alignment: usize) -> List {
    List { hash, flags, kind, inside: None, alignment }
}

const REFERENCES: u16 = 0x68;
const STRUCTS: u16 = 0x48;
const NUMBERS: u16 = 0x208;
const EVENTS: List = list(0x37a3_b7ac, STRUCTS, Some(kind("EventConnection", 0x8930_5408)), 8);
const COMPONENTS: List = list(0x9461_999c, REFERENCES, None, 8);
const PART_BOXES: List = list(0x6ba4_982e, STRUCTS, Some(kind("11c7c0c47c9a537014f1711c724ed6ef", 0x7b3a_1e3e)), 16);
const PART_INFO: List = list(0x4c2d_7b94, STRUCTS, Some(kind("PhysicsPartInfo", 0x9e4d_35b5)), 4);
const PART_STATES: List = list(0x825e_9ce8, REFERENCES, None, 8);
const BODY_PARTS: List = list(0x9fcd_6272, NUMBERS, None, 4);
const MATERIALS: List = list(0xd064_fc54, STRUCTS, Some(kind("MaterialDecl", 0x8df4_2865)), 4);

/// What the physics tells the health component, by the hash of its name.
const EVENT: u32 = 0xb240_dbba;
const CLIENT_AND_SERVER: u32 = 2;

/// What a body of the object does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BodyKind {
    /// Stops soldiers and vehicles.
    Collision,
    /// Stops bullets.
    Raycast,
}

#[derive(Clone, Debug)]
pub struct Body {
    pub kind: BodyKind,
    /// The code of what it stops, as in the collision file.
    pub stops: u32,
    pub material: u32,
    /// Whether it lists the object's one part.
    pub lists_part: bool,
}

/// All that tells one plain solid object from another.
pub struct Solid {
    pub path: String,
    pub guid: Guid,
    pub blueprint: Guid,
    pub entity: Guid,
    pub mesh: (Guid, Guid),
    /// None for what nothing touches, such as a bush.
    pub collision: Option<(Guid, Guid)>,
    pub low: Vec3,
    pub high: Vec3,
    pub bodies: Vec<Body>,
    /// Numbers that tell the entity, part, health, physics and mapping apart
    /// within the level.
    pub ids: [u32; 5],
}

fn floats(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// Turned no way, at the middle.
fn no_transform() -> Vec<u8> {
    floats(&[1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0])
}

impl Solid {
    pub fn blueprint(&self) -> Result<Vec<u8>> {
        let mut file = NewFile::new(self.guid);
        let blueprint = file.add(BLUEPRINT, Some(self.blueprint));
        let entity = file.add(ENTITY, Some(self.entity));
        let part = file.add(PART, None);
        let solid = self.collision.map(|collision| {
            self.bodies.iter().for_each(|body| add_body(&mut file, body));
            let [health, physics, mapping] = [HEALTH, PHYSICS, MAPPING].map(|class| file.add(class, None));
            (collision, health, physics, mapping)
        });
        let state = file.add(PART_STATE, None);

        file.link(blueprint, 24, Link::Text(self.path.clone()));
        for at in [40, 48, 72] {
            file.link(blueprint, at, Link::Empty);
        }
        file.link(blueprint, 104, Link::Object(entity));

        let mut numbered = vec![entity, part];
        let mut components = vec![part];
        match solid {
            Some((collision, health, physics, mapping)) => {
                numbered.extend([health, physics, mapping]);
                components.extend([health, mapping, physics]);
                add_solid(&mut file, blueprint, collision, [health, physics, mapping]);
            }
            None => file.link(blueprint, 64, Link::Empty),
        }
        for (object, id) in numbered.into_iter().zip(self.ids) {
            file.put(object, 24, &id.to_le_bytes());
            file.put(object, 32, &no_transform());
        }
        let references = |objects: &[usize]| {
            objects.iter().map(|&o| Row { data: vec![0; 8], links: vec![(0, Link::Object(o))] }).collect::<Vec<_>>()
        };
        file.link(entity, 96, Link::Rows(COMPONENTS, references(&components)));
        let bounds = [self.low.extend(0.0).to_array(), self.high.extend(0.0).to_array()].concat();
        file.link(entity, 104, Link::Rows(PART_BOXES, vec![Row { data: floats(&bounds), links: Vec::new() }]));
        // how many components take part on each side, and it is on
        let count = components.len() as u8;
        file.put(entity, 112, &[0, 0, count, count]);
        file.put(entity, 128, &[1, 1]);
        for at in [144, 152, 168, 176, 200] {
            file.link(entity, at, Link::Empty);
        }
        file.link(entity, 192, Link::Rows(PART_INFO, vec![Row { data: vec![0; 16], links: Vec::new() }]));
        file.link(entity, 208, Link::Import(self.mesh.0, self.mesh.1));
        file.put(entity, 221, &[1]);

        file.link(part, 96, Link::Empty);
        file.link(part, 112, Link::Rows(PART_STATES, references(&[state])));
        file.link(state, 32, Link::Empty);
        file.to_bytes()
    }
}

/// Link the parts that make an object solid.
fn add_solid(file: &mut NewFile, blueprint: usize, collision: (Guid, Guid), [health, physics, mapping]: [usize; 3]) {
    let mut event = Row { data: vec![0; 32], links: vec![(0, Link::Object(physics)), (8, Link::Object(health))] };
    event.data[16..20].copy_from_slice(&1u32.to_le_bytes());
    event.data[20..24].copy_from_slice(&EVENT.to_le_bytes());
    event.data[24..28].copy_from_slice(&EVENT.to_le_bytes());
    file.link(blueprint, 64, Link::Rows(EVENTS, vec![event]));
    // the order of the components on either side, then that they are used
    for (object, order) in [(health, [0, 1, 1]), (mapping, [0, 2, 2]), (physics, [0, 3, 3])] {
        file.link(object, 96, Link::Empty);
        file.put(object, 104, &order);
    }
    file.link(physics, 112, Link::Import(collision.0, collision.1));
    file.link(physics, 120, Link::Empty);
    file.put(physics, 128, &CLIENT_AND_SERVER.to_le_bytes());
}

fn add_body(file: &mut NewFile, body: &Body) {
    let object = file.add(BODY, None);
    let unset = -1f32;
    file.put(object, 40, &CLIENT_AND_SERVER.to_le_bytes());
    file.put(object, 44, &u32::MAX.to_le_bytes());
    let kind: u32 = if body.kind == BodyKind::Collision { 0 } else { 3 };
    file.put(object, 48, &kind.to_le_bytes());
    let fixed = 1u32;
    file.put(object, 52, &fixed.to_le_bytes());
    file.put(object, 56, &body.stops.to_le_bytes());
    file.link(object, 72, Link::Empty);
    file.put(object, 80, &no_transform());
    // how easily it turns, though it never does
    file.put(object, 156, &floats(&[1.0, 1.0, 1.0, 1.0]));
    file.put(object, 176, &floats(&[1.0, 1.0, 1.0]));
    if body.lists_part {
        file.link(object, 208, Link::Rows(BODY_PARTS, vec![Row { data: vec![0; 4], links: Vec::new() }]));
    } else {
        file.link(object, 208, Link::Empty);
    }
    file.put(object, 224, &floats(&[unset]));
    file.put(object, 228, &body.material.to_le_bytes());
    file.put(object, 236, &floats(&[unset]));
    file.put(object, 244, &floats(&[unset, unset, unset, unset]));
    file.put(object, 264, &[1, 1, 1]);
}

/// The asset that names an object's collision file.
pub struct Collision {
    pub path: String,
    pub guid: Guid,
    pub asset: Guid,
    /// The collision file's id.
    pub resource: u64,
    /// What each part is made of.
    pub materials: Vec<u32>,
}

impl Collision {
    pub fn asset(&self) -> Result<Vec<u8>> {
        let mut file = NewFile::new(self.guid);
        let asset = file.add(COLLISION, Some(self.asset));
        file.link(asset, 24, Link::Text(self.path.clone()));
        for at in [32, 40, 64, 72] {
            file.link(asset, at, Link::Empty);
        }
        let rows = self.materials.iter().map(|m| Row { data: m.to_le_bytes().to_vec(), links: Vec::new() }).collect();
        file.link(asset, 48, Link::Rows(MATERIALS, rows));
        file.link(asset, 56, Link::Resource(self.resource));
        file.put(asset, 80, &CLIENT_AND_SERVER.to_le_bytes());
        // what it stops where a shape does not say
        for (at, code) in [(84, 0xbd95_7d4au32), (88, 0xe668_6c9c), (92, 0x859f_4b83)] {
            file.put(asset, at, &code.to_le_bytes());
        }
        file.to_bytes()
    }
}

/// The box an object's parts are listed with.
impl From<&Solid> for Bounds {
    fn from(solid: &Solid) -> Bounds {
        Bounds { low: solid.low, high: solid.high }
    }
}
