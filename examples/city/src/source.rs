//! The C readers' results as plain Rust data. Nothing of C's memory is kept.
use std::ffi::{c_char, c_int, CStr};

use crate::error::{fail, Result};

const NAME: usize = 64;
const RESOURCE_START: u32 = 0x5000_0000;
const DETAIL_LEVELS: usize = 4;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    /// Blue, green, red, alpha, as Direct3D 9 packs it.
    pub colour: [u8; 4],
    bone: u8,
    livery_uv: [f32; 2],
}

#[repr(C)]
struct CMesh {
    vertices: *const Vertex,
    indices: *const u16,
    vertex_count: u32,
    index_count: u32,
    shader: u16,
    detail_level: u8,
    bone: u8,
    has_normals: u8,
    has_uvs: u8,
    has_colours: u8,
}

#[repr(C)]
struct CShader {
    name: u32,
    file: [c_char; NAME],
    bucket: u8,
    diffuse: [c_char; NAME],
    bump: [c_char; NAME],
    specular: [c_char; NAME],
}

#[repr(C)]
struct CModel {
    meshes: *const CMesh,
    shaders: *const CShader,
    mesh_count: u32,
    shader_count: u32,
    low: [f32; 3],
    high: [f32; 3],
    detail_distance: [f32; DETAIL_LEVELS],
    first_of_whole: u32,
    is_vehicle: u8,
}

#[repr(C)]
struct CTexture {
    name: [c_char; NAME],
    width: u16,
    height: u16,
    levels: u8,
    format: c_int,
    data: *const u8,
    size: usize,
}

#[repr(C)]
struct CTextures {
    textures: *const CTexture,
    count: u32,
}

#[repr(C)]
struct CFace {
    corner: [u32; 3],
    material: u32,
    normal: [f32; 3],
}

#[repr(C)]
struct CSolid {
    model: u32,
    corners: *const [f32; 3],
    faces: *const CFace,
    corner_count: u32,
    face_count: u32,
    low: [f32; 3],
    high: [f32; 3],
}

#[repr(C)]
struct CCollision {
    solids: *const CSolid,
    count: u32,
    skipped: u32,
}

#[repr(C)]
struct CResource {
    data: *mut u8,
    size: usize,
    system_size: usize,
    version: u32,
}

extern "C" {
    fn iv_model_read(file: *const u8, size: usize, problem: *mut *const c_char) -> *mut CModel;
    fn iv_model_free(model: *mut CModel);
    fn iv_textures_read(out: *mut CTextures, file: *const u8, size: usize, problem: *mut *const c_char) -> c_int;
    fn iv_textures_free(textures: *mut CTextures);
    fn iv_collision_read(out: *mut CCollision, file: *const u8, size: usize, problem: *mut *const c_char) -> c_int;
    fn iv_collision_free(collision: *mut CCollision);
    fn iv_resource_open(resource: *mut CResource, file: *const u8, size: usize) -> c_int;
    fn iv_resource_close(resource: *mut CResource);
    fn iv_at(resource: *const CResource, pointer: u32, length: usize) -> *const u8;
}

#[derive(Clone)]
pub struct Shader {
    /// Such as `gta_default`.
    pub file: String,
    /// When the game draws it: 0 solid, 1 see-through, 2 decal, 3 cut out, 4 and 5 lit signs.
    pub bucket: u8,
    pub colour: String,
    pub bump: String,
    pub shine: String,
}

pub struct Mesh {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u16>,
    pub shader: usize,
    pub has_normals: bool,
    pub has_colours: bool,
}

/// The nearest level of detail of a model, in the source's axes.
pub struct Model {
    pub meshes: Vec<Mesh>,
    pub shaders: Vec<Shader>,
}

impl Model {
    /// Some materials of a file are on no mesh.
    pub fn used_shaders(&self) -> impl Iterator<Item = &Shader> {
        let is_used = |number: &usize| self.meshes.iter().any(|mesh| mesh.shader == *number);
        (0..self.shaders.len()).filter(move |number| is_used(number)).map(|number| &self.shaders[number])
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Format {
    Dxt1,
    Dxt3,
    Dxt5,
    Bgra8,
}

pub struct Texture {
    pub name: String,
    pub width: usize,
    pub height: usize,
    pub format: Format,
    /// The largest level only.
    pub data: Vec<u8>,
}

#[derive(Clone, Default)]
pub struct Solid {
    /// Hash of the model's name, 0 for a piece of the map.
    pub model: u32,
    pub corners: Vec<[f32; 3]>,
    /// Three corners and the line of materials.dat.
    pub faces: Vec<([u32; 3], u8)>,
}

unsafe fn text(from: *const c_char) -> String {
    CStr::from_ptr(from).to_string_lossy().into_owned()
}

unsafe fn list<T: Copy>(from: *const T, count: u32) -> Vec<T> {
    if count == 0 || from.is_null() {
        return Vec::new();
    }
    std::slice::from_raw_parts(from, count as usize).to_vec()
}

unsafe fn rows<'a, T>(from: *const T, count: u32) -> &'a [T] {
    if count == 0 || from.is_null() {
        return &[];
    }
    std::slice::from_raw_parts(from, count as usize)
}

pub fn read_model(file: &[u8]) -> Result<Model> {
    let mut problem = std::ptr::null();
    // SAFETY: the reader checks the file's bounds, and all is copied before it is freed.
    unsafe {
        let model = iv_model_read(file.as_ptr(), file.len(), &mut problem);
        if model.is_null() {
            return fail(text(problem));
        }
        let found = rows((*model).meshes, (*model).mesh_count);
        let nearest = found.iter().filter(|m| m.index_count > 0).map(|m| m.detail_level).min().unwrap_or(0);
        let meshes = found.iter().filter(|m| m.detail_level == nearest && m.index_count > 0);
        let meshes = meshes.map(|m| Mesh {
            vertices: list(m.vertices, m.vertex_count),
            indices: list(m.indices, m.index_count),
            shader: m.shader as usize,
            has_normals: m.has_normals != 0,
            has_colours: m.has_colours != 0,
        });
        let meshes = meshes.collect();
        let shaders = rows((*model).shaders, (*model).shader_count).iter();
        let shaders = shaders.map(|s| Shader {
            file: text(s.file.as_ptr()),
            bucket: s.bucket,
            colour: text(s.diffuse.as_ptr()),
            bump: text(s.bump.as_ptr()),
            shine: text(s.specular.as_ptr()),
        });
        let shaders = shaders.collect();
        iv_model_free(model);
        Ok(Model { meshes, shaders })
    }
}

fn largest_level(texture: &CTexture, format: Format) -> usize {
    let (width, height) = (texture.width as usize, texture.height as usize);
    let blocks = width.div_ceil(4) * height.div_ceil(4);
    match format {
        Format::Bgra8 => 4 * width * height,
        Format::Dxt1 => 8 * blocks,
        Format::Dxt3 | Format::Dxt5 => 16 * blocks,
    }
}

/// The textures of a dictionary, or those inside a model's file.
pub fn read_textures(file: &[u8]) -> Result<Vec<Texture>> {
    let mut problem = std::ptr::null();
    // SAFETY: as in `read_model`.
    unsafe {
        let mut found = CTextures { textures: std::ptr::null(), count: 0 };
        if iv_textures_read(&mut found, file.as_ptr(), file.len(), &mut problem) == 0 {
            return fail(text(problem));
        }
        let textures = rows(found.textures, found.count).iter().map(|t| {
            let format = [Format::Dxt1, Format::Dxt3, Format::Dxt5, Format::Bgra8][t.format as usize];
            let size = largest_level(t, format).min(t.size);
            Texture { name: text(t.name.as_ptr()), width: t.width as usize, height: t.height as usize, format, data: list(t.data, size as u32) }
        });
        let textures = textures.collect();
        iv_textures_free(&mut found);
        Ok(textures)
    }
}

/// The meshes of a collision file, and how many parts of it are no mesh.
pub fn read_solids(file: &[u8]) -> Result<(Vec<Solid>, u32)> {
    let mut problem = std::ptr::null();
    // SAFETY: as in `read_model`.
    unsafe {
        let mut found = CCollision { solids: std::ptr::null(), count: 0, skipped: 0 };
        if iv_collision_read(&mut found, file.as_ptr(), file.len(), &mut problem) == 0 {
            return fail(text(problem));
        }
        let solids = rows(found.solids, found.count).iter().map(|s| Solid {
            model: s.model,
            corners: list(s.corners, s.corner_count),
            faces: rows(s.faces, s.face_count).iter().map(|f| (f.corner, f.material as u8)).collect(),
        });
        let solids = solids.collect();
        let skipped = found.skipped;
        iv_collision_free(&mut found);
        Ok((solids, skipped))
    }
}

/// An unpacked file of any kind, for the parts that the C readers leave out.
pub struct Resource(CResource);

impl Resource {
    pub fn open(file: &[u8]) -> Result<Resource> {
        let mut resource = CResource { data: std::ptr::null_mut(), size: 0, system_size: 0, version: 0 };
        // SAFETY: the reader checks the file's bounds; `Drop` frees what it makes.
        if unsafe { iv_resource_open(&mut resource, file.as_ptr(), file.len()) } == 0 {
            return fail("not a resource");
        }
        Ok(Resource(resource))
    }

    /// Bytes that a pointer in the file means.
    pub fn at(&self, pointer: u32, length: usize) -> Option<&[u8]> {
        // SAFETY: `iv_at` gives null unless `length` bytes from there are in the resource, which lives as long as `self`.
        unsafe {
            let found = iv_at(&self.0, pointer, length);
            (!found.is_null()).then(|| std::slice::from_raw_parts(found, length))
        }
    }

    /// The first bytes of the file's main object.
    pub fn root(&self, length: usize) -> Option<&[u8]> {
        self.at(RESOURCE_START, length)
    }
}

impl Drop for Resource {
    fn drop(&mut self) {
        // SAFETY: opened by `iv_resource_open` and closed once.
        unsafe { iv_resource_close(&mut self.0) }
    }
}
