//! Write new mesh files from nothing: rigid models for scenery.
//!
//! A file is a header, its levels of detail, their sections, their names,
//! which sections are drawn when, and where in all that the pointers are.
use std::borrow::Cow;

use glam::Vec3;
use sha1::{Digest, Sha1};

use crate::archive::Guid;
use crate::boxes::Bounds;
use crate::material::Surface;
use crate::mesh::{Mesh, INDEX_16};
use crate::mesh_write;
use crate::model::Model;
use crate::{bytes, Error, Result};

/// Marks a level of detail whose data comes in the bundle. Those that are
/// streamed have 0x8040.
const IN_BUNDLE: usize = 0x8041;
const HEADER_SIZE: usize = 0xb0;
const LOD_SIZE: usize = 0xa0;
const SECTION_SIZE: usize = 0xf0;
const LOD_LIMIT: usize = 6;
/// Sections are numbered by one byte; the game's own have far fewer.
const SECTION_LIMIT: usize = 250;
const TRIANGLE_LIST: u8 = 3;
/// How the numbers of a section with no name are made up.
const NO_NAME: &str = "";

/// Each way of drawing has its own list of sections.
const WAYS: usize = 5;
const OPAQUE: usize = 0;
const SEE_THROUGH: usize = 1;
const DECALS: usize = 2;
const SHADOWS: [usize; 2] = [3, 4];

/// What a vertex holds: its use, the format, and its size. Each has a stream
/// of its own.
type Element = (u8, u8, u16);
const POINT: Element = (0x01, 0x08, 8);
const TANGENT: Element = (0x09, 0x08, 8);
const NORMAL: Element = (0x06, 0x08, 8);
const PICTURE: Element = (0x21, 0x06, 4);
const SECOND_PICTURE: Element = (0x22, 0x06, 4);
const ELEMENT_LIMIT: usize = 16;
/// How many places on a picture a section can say the scale of.
const SCALES: usize = 6;

/// How a section is drawn; the same for every mesh of the game's with its way.
struct Style {
    elements: &'static [Element],
    flags: [u8; 2],
    lists: &'static [usize],
}

const SHADOW: Style = Style { elements: &[POINT], flags: [0x80, 0x04], lists: &SHADOWS };
/// The shadow of something with holes needs its picture.
const HOLED_SHADOW: Style = Style { elements: &[POINT, PICTURE], flags: [0x80, 0x04], lists: &SHADOWS };

const fn style(surface: Surface) -> Style {
    const PLAIN: &[Element] = &[POINT, TANGENT, NORMAL, PICTURE];
    match surface {
        Surface::Solid | Surface::Cutout | Surface::Glow | Surface::GlowWithHoles => Style { elements: PLAIN, flags: [0x80, 0x0a], lists: &[OPAQUE] },
        Surface::Leaves => Style { elements: &[POINT, TANGENT, NORMAL, PICTURE, SECOND_PICTURE], flags: [0x80, 0x0a], lists: &[OPAQUE] },
        Surface::Glass => Style { elements: PLAIN, flags: [0x80, 0x0a], lists: &[SEE_THROUGH] },
        Surface::Decal => Style { elements: PLAIN, flags: [0x00, 0x0a], lists: &[DECALS] },
    }
}

/// What is seen of one look.
pub struct Part<'a> {
    pub name: &'a str,
    pub surface: Surface,
    /// Its number among the mesh's materials.
    pub material: u16,
    pub model: &'a Model,
}

/// One level of detail. It need not have all looks of the others.
pub struct Level<'a> {
    pub parts: Vec<Part<'a>>,
}

pub struct NewMesh {
    pub file: Vec<u8>,
    /// What the bundle's list says about the file.
    pub meta: [u8; 16],
    pub chunks: Vec<(Guid, Vec<u8>)>,
    pub bounds: Bounds,
}

/// A section of the file: a part that is seen, or a shadow, which has no name.
struct Section<'a> {
    name: &'a str,
    material: u16,
    style: Style,
    model: Cow<'a, Model>,
}

/// A file with places to fill in later, and a list of where pointers are.
#[derive(Default)]
struct Draft {
    data: Vec<u8>,
    pointers: Vec<u32>,
}

impl Draft {
    fn put(&mut self, at: usize, value: &[u8]) {
        self.data[at..at + value.len()].copy_from_slice(value);
    }

    fn word(&mut self, at: usize, value: usize) {
        self.put(at, &(value as u32).to_le_bytes());
    }

    fn point(&mut self, at: usize, to: usize) {
        self.put(at, &(to as u64).to_le_bytes());
        self.pointers.push(at as u32);
    }

    fn text(&mut self, text: &str) -> usize {
        self.data.extend(text.as_bytes());
        self.data.push(0);
        self.data.len() - text.len() - 1
    }

    fn align(&mut self, alignment: usize) {
        self.data.resize(self.data.len().next_multiple_of(alignment), 0);
    }
}

/// The mesh called `path`. `ids` gives each level's chunk.
pub fn build(path: &str, levels: &[Level], ids: &[Guid]) -> Result<NewMesh> {
    if levels.is_empty() || levels.len() > LOD_LIMIT || ids.len() != levels.len() {
        return Err(Error::new("a mesh has one to six levels of detail"));
    }
    let levels = levels.iter().map(sections).collect::<Result<Vec<_>>>()?;
    let points = levels.iter().flatten().flat_map(|section| section.model.positions.iter().copied());
    let bounds = Bounds::around(points);
    let mut file = layout(path, &levels, ids, bounds);
    let parsed = Mesh::parse(&file.data)?;
    let mut chunks = Vec::new();
    for ((lod, level), id) in parsed.lods.iter().zip(&levels).zip(ids) {
        let models: Vec<Option<&Model>> = level.iter().map(|section| Some(section.model.as_ref())).collect();
        chunks.push((*id, mesh_write::rebuild(&mut file.data, lod, &models)?));
    }
    let pointers_at = file.data.len();
    file.data.extend(file.pointers.iter().flat_map(|p| p.to_le_bytes()));
    let mut meta = [0; 16];
    meta[..4].copy_from_slice(&(pointers_at as u32).to_le_bytes());
    meta[8..12].copy_from_slice(&((4 * file.pointers.len()) as u32).to_le_bytes());
    meta[12..14].copy_from_slice(&(HEADER_SIZE as u16).to_le_bytes());
    meta[14..].copy_from_slice(&(SECTION_SIZE as u16).to_le_bytes());
    Ok(NewMesh { file: file.data, meta, chunks, bounds })
}

/// The sections of a level: what is seen, one shadow for all that is solid, and
/// one for each part with holes. Glass and decals have none.
fn sections<'a>(level: &Level<'a>) -> Result<Vec<Section<'a>>> {
    if level.parts.is_empty() || level.parts.iter().any(|part| part.model.indices.is_empty()) {
        return Err(Error::new("a level of detail has nothing in it, or an empty part"));
    }
    level.parts.iter().try_for_each(|part| check(part.model).map_err(|e| Error::new(format!("{}: {e}", part.name))))?;
    let seen = level.parts.iter().map(|part| Section {
        name: part.name,
        material: part.material,
        style: style(part.surface),
        model: Cow::Borrowed(part.model),
    });
    let mut out: Vec<Section> = seen.collect();
    let solid: Vec<&Part> = level.parts.iter().filter(|part| part.surface.is_filled()).collect();
    if let Some(material) = solid.iter().map(|part| part.material).min() {
        let model = Cow::Owned(together(solid.iter().map(|part| part.model)));
        out.push(Section { name: NO_NAME, material, style: SHADOW, model });
    }
    let holed = level.parts.iter().filter(|part| part.surface.has_holes());
    out.extend(holed.map(|part| Section { name: NO_NAME, material: part.material, style: HOLED_SHADOW, model: Cow::Borrowed(part.model) }));
    if out.len() > SECTION_LIMIT {
        return Err(Error::new(format!("a level of detail has {} sections, and {SECTION_LIMIT} is the most", out.len())));
    }
    Ok(out)
}

/// Points are written as 16-bit floats, which reach no further.
const FARTHEST: f32 = 65504.0;

fn check(model: &Model) -> Result<()> {
    let count = model.positions.len();
    if [model.normals.len(), model.uvs.len(), model.influences.len()] != [count; 3] {
        return Err(Error::new("a model's points do not all have a normal, a place on the picture and a bone"));
    }
    if !model.indices.len().is_multiple_of(3) || model.indices.iter().any(|&i| i as usize >= count) {
        return Err(Error::new("a model has a face without its points"));
    }
    let is_near = |value: &f32| value.abs() <= FARTHEST;
    let points = model.positions.iter().chain(&model.normals).flat_map(|v| v.to_array());
    if !points.chain(model.uvs.iter().flat_map(|uv| uv.to_array())).all(|value| is_near(&value)) {
        return Err(Error::new("a model has points or places on its picture that are too far off"));
    }
    Ok(())
}

/// How often a picture repeats in a metre, which tells the game how sharp a
/// copy of it to load: the middle one of all faces.
fn picture_scale(model: &Model) -> f32 {
    let scale = |face: &[u32; 3]| {
        let [a, b, c] = face.map(|i| i as usize);
        let world = (model.positions[b] - model.positions[a]).cross(model.positions[c] - model.positions[a]).length();
        let flat = (model.uvs[b] - model.uvs[a]).perp_dot(model.uvs[c] - model.uvs[a]).abs();
        (flat / world).sqrt()
    };
    let mut scales: Vec<f32> = model.indices.as_chunks().0.iter().map(scale).filter(|scale| scale.is_finite() && *scale > 0.0).collect();
    scales.sort_by(f32::total_cmp);
    scales.get(scales.len() / 2).copied().unwrap_or(1.0)
}

/// Several models as one.
pub(crate) fn together<'a>(models: impl Iterator<Item = &'a Model>) -> Model {
    let mut out = Model::default();
    for model in models {
        let start = out.positions.len() as u32;
        out.positions.extend(&model.positions);
        out.normals.extend(&model.normals);
        out.uvs.extend(&model.uvs);
        out.influences.extend(model.influences.iter().cloned());
        out.indices.extend(model.indices.iter().map(|i| i + start));
    }
    out
}

fn put_bounds(file: &mut Draft, at: usize, low: Vec3, high: Vec3) {
    file.put(at, bytemuck::bytes_of(&[low.extend(0.0).to_array(), high.extend(0.0).to_array()]));
}

fn layout(path: &str, levels: &[Vec<Section>], ids: &[Guid], bounds: Bounds) -> Draft {
    let mut file = Draft::default();
    let lods_at = HEADER_SIZE;
    let sections_at = lods_at + LOD_SIZE * levels.len();
    let counts: Vec<usize> = levels.iter().map(Vec::len).collect();
    let total: usize = counts.iter().sum();
    file.data.resize(sections_at + SECTION_SIZE * total, 0);

    // names come first, as everything points at them
    let mut names = Vec::new();
    for (i, level) in levels.iter().enumerate() {
        let sections: Vec<usize> = level.iter().map(|section| file.text(section.name)).collect();
        let whole = file.text(&format!("Mesh:{path}_lod{i}"));
        names.push((sections, whole));
    }
    let name = file.text(path);
    file.align(16);
    let lists: Vec<[(usize, usize); WAYS]> = levels.iter().map(|level| lists(&mut file, level)).collect();
    file.align(16);

    let mut first = 0;
    for (i, level) in levels.iter().enumerate() {
        let lod = lods_at + LOD_SIZE * i;
        let own = sections_at + SECTION_SIZE * first;
        file.put(lod + 4, &u16::MAX.to_le_bytes());
        file.word(lod + 8, level.len());
        file.point(lod + 0xc, own);
        let (sections, whole) = &names[i];
        for (k, one) in level.iter().enumerate() {
            section(&mut file, own + SECTION_SIZE * k, sections[k], one, path, bounds);
        }
        for (way, (start, many)) in lists[i].into_iter().enumerate() {
            file.word(lod + 0x14 + 12 * way, many);
            file.point(lod + 0x18 + 12 * way, start);
        }
        file.word(lod + 0x50, IN_BUNDLE);
        file.put(lod + 0x54, &INDEX_16.to_le_bytes());
        file.put(lod + 0x68, &ids[i]);
        file.put(lod + 0x78, &u32::MAX.to_le_bytes());
        file.point(lod + 0x7c, *whole);
        file.point(lod + 0x84, whole + "Mesh:".len());
        let short = path.rfind('/').map_or(0, |slash| slash + 1);
        file.point(lod + 0x8c, whole + "Mesh:".len() + short);
        file.put(lod + 0x94, &bytes::name_hash(&format!("{path}_lod{i}")).to_le_bytes());
        first += level.len();
    }

    put_bounds(&mut file, 0, bounds.low, bounds.high);
    for i in 0..levels.len() {
        file.point(0x20 + 8 * i, lods_at + LOD_SIZE * i);
    }
    file.point(0x58, name);
    file.point(0x60, name + path.rfind('/').map_or(0, |slash| slash + 1));
    file.put(0x68, &bytes::name_hash(path).to_le_bytes());
    file.data[0x6d] = 5;
    file.put(0x94, &[0x01, 0xff, 0xff, 0x90, 0x1f, 0x7f, 0x00, 0x00]);
    file.put(0x9c, &(levels.len() as u16).to_le_bytes());
    file.put(0x9e, &(total as u16).to_le_bytes());
    let mut before = 0;
    for (i, count) in counts.iter().enumerate() {
        file.put(0xa0 + 2 * i, &(before as u16).to_le_bytes());
        before += count;
    }
    file
}

/// Write which sections each way of drawing has; where each list starts, and
/// how many it has.
fn lists(file: &mut Draft, level: &[Section]) -> [(usize, usize); WAYS] {
    std::array::from_fn(|way| {
        let start = file.data.len();
        file.data.extend((0..level.len()).filter(|&i| level[i].style.lists.contains(&way)).map(|i| i as u8));
        (start, file.data.len() - start)
    })
}

fn section(file: &mut Draft, at: usize, text: usize, section: &Section, path: &str, bounds: Bounds) {
    let elements = section.style.elements;
    file.point(at + 8, text);
    file.put(at + 0x1a, &section.style.flags);
    file.put(at + 0x1c, &section.material.to_le_bytes());
    file.data[at + 0x1e] = elements.iter().map(|e| e.2 as u8).sum();
    file.data[at + 0x1f] = TRIANGLE_LIST;
    let pictures = elements.iter().filter(|e| [PICTURE, SECOND_PICTURE].contains(e)).count();
    let scale = if pictures > 0 { picture_scale(&section.model) } else { 1.0 };
    let scales: [f32; SCALES] = std::array::from_fn(|i| if i < pictures { scale } else { 1.0 });
    file.put(at + 0x3c, bytemuck::bytes_of(&scales));
    for i in 0..ELEMENT_LIMIT {
        let element = elements.get(i).map_or([0, 0, 0xff, 0], |e| [e.0, e.1, 0, i as u8]);
        file.put(at + 0x54 + 4 * i, &element);
        file.put(at + 0x94 + 2 * i, &elements.get(i).map_or(0, |e| e.2).to_le_bytes());
    }
    file.put(at + 0xb4, &[elements.len() as u8, elements.len() as u8]);
    // tells this mesh's materials from all others
    let id = Sha1::digest(format!("{path}/{}", section.name));
    file.put(at + 0xb8, &id[..8]);
    file.put(at + 0xc0, &bytes::name_hash(section.name).to_le_bytes());
    put_bounds(file, at + 0xd0, bounds.low, bounds.high);
}
