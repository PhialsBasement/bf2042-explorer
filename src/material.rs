//! The assets that say how a new object looks: its mesh with its materials,
//! and its textures.
use image::{imageops, RgbaImage};

use crate::archive::Guid;
use crate::bytes;
use crate::ebx_new::{Class, Kind, Link, List, NewFile, Row};
use crate::{Error, Result};

const MESH: Class = Class { kind: Kind { name: "RigidMeshAsset", signature: 0xbf51_cc44 }, size: 168, alignment: 8 };
const MATERIAL: Class = Class { kind: Kind { name: "MeshMaterial", signature: 0x23dd_9e77 }, size: 176, alignment: 8 };
const TEXTURE: Class = Class { kind: Kind { name: "TextureAsset", signature: 0xf1db_cf97 }, size: 40, alignment: 8 };
const MATERIALS: List = List { hash: 0xdcb8_efe3, flags: 0x68, kind: None, inside: None, alignment: 8 };
const INSIDE: Option<Kind> = Some(Kind { name: "SurfaceShaderInstanceDataStruct", signature: 0x15ca_82f4 });

const fn given(hash: u32, kind: &'static str, signature: u32) -> List {
    List { hash, flags: 0x48, kind: Some(Kind { name: kind, signature }), inside: INSIDE, alignment: 8 }
}

/// How the lists of what a shader is given are described. The same lists have
/// other hashes in a mesh than in a level.
struct Lists {
    choices: List,
    textures: List,
    values: List,
}

const CHOICE: (&str, u32) = ("51acf31ce2dc93db348362edd321e850", 0x5088_1aa2);
const TEXTURE_ROW: (&str, u32) = ("TextureShaderParameter", 0xd308_c866);
const VALUE: (&str, u32) = ("54521da1a78066657630746b19f289c3", 0xf86c_886e);
const IN_MESH: Lists = Lists {
    choices: given(0x9da8_a12c, CHOICE.0, CHOICE.1),
    textures: given(0xf895_78f1, TEXTURE_ROW.0, TEXTURE_ROW.1),
    values: List { alignment: 16, ..given(0x5e1f_97f8, VALUE.0, VALUE.1) },
};
const IN_LEVEL: Lists = Lists {
    choices: given(0x05b5_e57e, CHOICE.0, CHOICE.1),
    textures: given(0x87ef_7f47, TEXTURE_ROW.0, TEXTURE_ROW.1),
    values: List { alignment: 16, ..given(0xcad3_1f59, VALUE.0, VALUE.1) },
};
/// Where a material keeps what it gives its shader.
const SHADER: usize = 24;

/// What sort of surface a look is, which decides how the game draws it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Surface {
    Solid,
    /// With holes, such as a fence. Seen from both sides.
    Cutout,
    /// With holes, seen from both sides, and light comes through.
    Leaves,
    /// Gives light, such as neon and lit windows.
    Glow,
    /// The same with holes, such as neon letters. A look that glows gets this by
    /// itself when its picture has holes.
    GlowWithHoles,
    /// See-through, from both sides.
    Glass,
    /// A flat picture on another surface.
    Decal,
}

/// A shader of the game's, and which compiled way of it is used.
pub struct Way {
    /// The shader's file, whose id a level's list of materials has too.
    pub shader: &'static str,
    /// What the level's shader table knows the way by.
    pub number: u32,
    /// The choice that leads to this way, and the file that offers it.
    pub choice: Option<(&'static str, &'static str)>,
}

/// The choice of giving light, which several shaders have.
const EMISSIVE: &str = "common/shaders/externalconditionals/proppreset/esb_proppresetemissive";

impl Surface {
    pub const ALL: [Surface; 7] =
        [Surface::Solid, Surface::Cutout, Surface::Leaves, Surface::Glow, Surface::GlowWithHoles, Surface::Glass, Surface::Decal];

    /// Every way is in the shader table of the map that ours are made like,
    /// for the vertices that `mesh_new` writes; a test follows each pass.
    pub const fn way(self) -> Way {
        match self {
            Surface::Solid => Way { shader: "common/shaders/_presets/proppreset/ss_proppreset", number: 0xa0b0_2c04, choice: None },
            Surface::Cutout => Way { shader: "common/shaders/_presets/proppreset/ss_proppreset_alphatest", number: 0x6845_b979, choice: None },
            Surface::Leaves => Way {
                shader: "common/shaders/_presets/vegetationpreset/ss_vegetationpreset",
                number: 0x6a5a_bd68,
                choice: Some(("CA+NTS", "common/shaders/externalconditionals/vegetationpreset/ess_vegetationpreset_inputtype")),
            },
            Surface::Glow => Way {
                shader: "common/shaders/_presets/proppreset/ss_proppreset",
                number: 0x0d81_21c9,
                choice: Some(("True", EMISSIVE)),
            },
            Surface::GlowWithHoles => Way {
                shader: "common/shaders/_presets/proppreset/ss_proppreset_alphatest",
                number: 0x527b_6ab4,
                choice: Some(("True", EMISSIVE)),
            },
            Surface::Glass => Way { shader: "common/shaders/_presets/hardwarepreset/ss_hardwareglass_01", number: 0x1ccb_7b55, choice: None },
            Surface::Decal => Way { shader: "common/artassets/decals/shaders/ss_preset_decal_128x128_ca+nms", number: 0x5b16_28a1, choice: None },
        }
    }

    /// Whether the game leaves parts out where its picture is see-through.
    pub fn has_holes(self) -> bool {
        matches!(self, Surface::Cutout | Surface::Leaves | Surface::GlowWithHoles)
    }

    /// Whether it casts a shadow as a whole.
    pub fn is_filled(self) -> bool {
        matches!(self, Surface::Solid | Surface::Glow)
    }

    /// The name that the converter's files have for it.
    pub fn named(name: &str) -> Result<Surface> {
        Ok(match name {
            "solid" => Surface::Solid,
            "cutout" => Surface::Cutout,
            "leaves" => Surface::Leaves,
            "glow" => Surface::Glow,
            "glass" => Surface::Glass,
            "decal" => Surface::Decal,
            _ => return Err(Error::new(format!("there is no surface of kind {name}"))),
        })
    }
}

/// A number, or several, that a material sets. The others stay as the shader
/// has them.
#[derive(Clone, Debug, PartialEq)]
pub struct Value {
    pub name: String,
    pub value: [f32; 4],
    /// The game's number for what it is, such as a colour.
    pub kind: u32,
}

/// What a material gives its shader.
#[derive(Clone)]
pub struct Shading {
    pub shader: (Guid, Guid),
    pub choices: Vec<(String, (Guid, Guid))>,
    pub textures: Vec<(String, (Guid, Guid))>,
    pub values: Vec<Value>,
}

pub struct Material {
    pub guid: Guid,
    /// The number of its shader's way.
    pub way: u32,
    pub shading: Shading,
}

/// The game's settings for how far away things are drawn, by how large they can
/// be, in metres from corner to corner. Their levels of detail change at:
/// tiny 3, 8, 15, 20, 25 m; small 5, 12, 25, 40, 60; medium 8, 16, 30, 50, 75;
/// large 15, 30, 50, 85, 140; architecture 25, 40, 90, 150, 250.
const LOD_GROUPS: [(f32, &str); 4] = [
    (0.75, "common/lodgroups/props_tiny"),
    (3.4, "common/lodgroups/props_small"),
    (11.0, "common/lodgroups/props_medium"),
    (19.0, "common/lodgroups/props_large"),
];
const LARGEST_LOD_GROUP: &str = "common/lodgroups/architecture_large";

/// The setting that the game's own things of this size have.
pub fn lod_group(size: f32) -> &'static str {
    LOD_GROUPS.iter().find(|(most, _)| size <= *most).map_or(LARGEST_LOD_GROUP, |(_, group)| *group)
}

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
    Row { data: vec![0; VARIATION.size], links: shading.links(SHADER, &IN_LEVEL) }
}

impl Shading {
    /// The files that it refers to.
    pub fn files(&self) -> impl Iterator<Item = Guid> + '_ {
        [self.shader.0].into_iter().chain(self.choices.iter().chain(&self.textures).map(|(_, file)| file.0))
    }

    /// Everything it refers to, for a place this far into an object.
    fn links(&self, at: usize, lists: &Lists) -> Vec<(usize, Link)> {
        let named = |rows: &[(String, (Guid, Guid))]| {
            let row = |(name, file): &(String, (Guid, Guid))| Row {
                data: vec![0; 16],
                links: vec![(0, Link::Text(name.clone())), (8, Link::Import(file.0, file.1))],
            };
            rows.iter().map(row).collect::<Vec<_>>()
        };
        vec![
            (at, rows_or_empty(lists.choices, named(&self.choices))),
            (at + 8, Link::Import(self.shader.0, self.shader.1)),
            (at + 16, rows_or_empty(lists.textures, named(&self.textures))),
            (at + 24, rows_or_empty(lists.values, self.values.iter().map(Value::row).collect())),
            (at + 32, Link::Text(String::new())),
            (at + 40, Link::Empty),
            (at + 48, Link::Empty),
        ]
    }
}

fn rows_or_empty(list: List, rows: Vec<Row>) -> Link {
    if rows.is_empty() { Link::Empty } else { Link::Rows(list, rows) }
}

impl Value {
    fn row(&self) -> Row {
        let mut data = floats(&self.value);
        data.extend([0; 8]);
        data.extend(u64::from(self.kind).to_le_bytes());
        Row { data, links: vec![(16, Link::Text(self.name.clone()))] }
    }
}

impl MeshAsset {
    pub fn asset(&self) -> Result<Vec<u8>> {
        let mut file = NewFile::new(self.guid);
        let mesh = file.add(MESH, Some(self.asset));
        file.link(mesh, 24, Link::Text(self.path.clone()));
        let mut by_id: Vec<&Material> = self.materials.iter().collect();
        by_id.sort_by_key(|material| material.guid);
        let number = |material: &Material| 1 + by_id.partition_point(|other| other.guid < material.guid);
        let references = self.materials.iter().map(|material| Row { data: vec![0; 8], links: vec![(0, Link::Object(number(material)))] });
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
        for material in by_id {
            let object = file.add(MATERIAL, Some(material.guid));
            material.shading.links(SHADER, &IN_MESH).into_iter().for_each(|(at, link)| file.link(object, at, link));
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

/// How one part of a model looks. Pictures are as other games have them: holes
/// and see-through parts are in the colour's alpha.
pub struct Look {
    pub name: String,
    pub kind: Surface,
    pub colour: RgbaImage,
    /// Bumps, green pointing down the picture; none for a flat surface.
    pub normal: Option<RgbaImage>,
    /// How much it shines, in grey.
    pub shine: Option<RgbaImage>,
    /// The light it gives; the colour itself when there is none.
    pub glow: Option<RgbaImage>,
}

/// A picture as the shader reads it.
pub struct Painted {
    /// What the shader calls it.
    pub parameter: &'static str,
    /// What the texture's name ends in.
    pub ending: &'static str,
    pub image: RgbaImage,
    pub is_colour: bool,
}

// how smooth a surface is, from 0 to 255, near the middle of the game's own
const PLAIN_SMOOTHNESS: u8 = 64;
const LEAF_SMOOTHNESS: u8 = 70;
const GLASS_SMOOTHNESS: u8 = 157;
/// The brightest shine gives this. More would be a mirror.
const MOST_SMOOTHNESS: u8 = 165;
/// How much light comes through a leaf, as in the game's own.
const LEAF_LIGHT: u8 = 82;
const NO_METAL: u8 = 0;
const FULL: u8 = 255;
/// A bump that points straight out.
const FLAT: u8 = 128;
/// A picture of one colour needs no more; blocks are of this size.
const FLAT_SIZE: u32 = 4;
/// The middle of what the game's own lamps and signs give.
const GLOW_STRENGTH: f32 = 384.0;
const COLOUR_VALUE: u32 = 6;

/// The shader leaves out what is more see-through than this.
const HOLE: u8 = 64;
/// A picture has holes when this share of it is one, but not all of it.
const HOLES: std::ops::Range<f32> = 0.01..0.99;

impl Look {
    /// How it is drawn, which for light also depends on its picture.
    pub fn surface(&self) -> Surface {
        if self.kind != Surface::Glow {
            return self.kind;
        }
        let holes = self.colour.pixels().filter(|pixel| pixel.0[ALPHA] < HOLE).count();
        let share = holes as f32 / pixels(self.colour.dimensions()).max(1) as f32;
        if HOLES.contains(&share) { Surface::GlowWithHoles } else { Surface::Glow }
    }

    /// The textures that its shader reads.
    pub fn paint(&self) -> Vec<Painted> {
        let size = self.colour.dimensions();
        let colour = |parameter, ending, image| Painted { parameter, ending, image, is_colour: true };
        let bumps = |parameter, ending, image| Painted { parameter, ending, image, is_colour: false };
        let opacity = channel(&self.colour, ALPHA);
        let plain = self.smoothness(size, PLAIN_SMOOTHNESS);
        let light = || colour("_Emissive", "ca", opaque(self.glow.as_ref().unwrap_or(&self.colour)));
        match self.surface() {
            Surface::Solid => vec![
                colour("_BaseColor", "cs", with_alpha(&self.colour, &plain)),
                bumps("_Normal", "nm", self.bumps(self.bump_size(), |_| [NO_METAL, FULL])),
            ],
            Surface::Cutout => vec![
                colour("_BaseColor", "cs", with_alpha(&self.colour, &plain)),
                bumps("_Normal", "nma", self.bumps(size, |i| [NO_METAL, opacity[i]])),
            ],
            Surface::Leaves => {
                let smooth = self.smoothness(size, LEAF_SMOOTHNESS);
                vec![
                    colour("_BaseColor", "ca", self.colour.clone()),
                    bumps("_Normal", "nts", self.bumps(size, |i| [LEAF_LIGHT, smooth[i]])),
                ]
            }
            Surface::Glow => vec![
                colour("_BaseColor", "cs", with_alpha(&self.colour, &plain)),
                bumps("_Normal", "nm", self.bumps(self.bump_size(), |_| [NO_METAL, FULL])),
                light(),
            ],
            Surface::GlowWithHoles => vec![
                colour("_BaseColor", "cs", with_alpha(&self.colour, &plain)),
                bumps("_Normal", "nma", self.bumps(size, |i| [NO_METAL, opacity[i]])),
                light(),
            ],
            Surface::Glass => {
                let smooth = self.smoothness(size, GLASS_SMOOTHNESS);
                vec![bumps("GlassTexture", "nsa", self.bumps(size, |i| [smooth[i], opacity[i]]))]
            }
            Surface::Decal => vec![
                colour("BaseColor", "ca", self.colour.clone()),
                bumps("Normal", "nms", self.bumps(size, |i| [NO_METAL, plain[i]])),
            ],
        }
    }

    /// The numbers that its shader needs beside them.
    pub fn values(&self) -> Vec<Value> {
        let colour = |name: &str, [r, g, b]: [f32; 3]| vec![Value { name: name.to_owned(), value: [r, g, b, 1.0], kind: COLOUR_VALUE }];
        match self.surface() {
            Surface::Glow | Surface::GlowWithHoles => colour("EmissiveColor", [GLOW_STRENGTH; 3]),
            // glass has one colour, as its shader takes no picture for it
            Surface::Glass => colour("BaseColor", middle_colour(&self.colour)),
            _ => Vec::new(),
        }
    }

    fn smoothness(&self, size: (u32, u32), without: u8) -> Vec<u8> {
        let Some(shine) = &self.shine else { return vec![without; pixels(size)] };
        let most = u32::from(MOST_SMOOTHNESS.max(without));
        let rough = u32::from(without) / 2;
        let smooth = |grey: u8| (rough + u32::from(grey) * (most - rough) / u32::from(FULL)) as u8;
        channel(&sized(shine, size), GREEN).into_iter().map(smooth).collect()
    }

    fn bump_size(&self) -> (u32, u32) {
        self.normal.as_ref().map_or((FLAT_SIZE, FLAT_SIZE), |normal| normal.dimensions())
    }

    /// Bumps in the first two channels, and what the shader wants in the rest.
    fn bumps(&self, size: (u32, u32), rest: impl Fn(usize) -> [u8; 2]) -> RgbaImage {
        let mut out = match &self.normal {
            Some(normal) => sized(normal, size),
            None => RgbaImage::from_pixel(size.0, size.1, image::Rgba([FLAT; 4])),
        };
        let has_bumps = self.normal.is_some();
        for (i, pixel) in out.pixels_mut().enumerate() {
            let [x, y, ..] = pixel.0;
            let [third, fourth] = rest(i);
            // the game's green points up the picture
            pixel.0 = [x, if has_bumps { FULL - y } else { y }, third, fourth];
        }
        out
    }
}

const GREEN: usize = 1;
const ALPHA: usize = 3;

fn pixels((width, height): (u32, u32)) -> usize {
    width as usize * height as usize
}

fn channel(image: &RgbaImage, number: usize) -> Vec<u8> {
    image.pixels().map(|pixel| pixel.0[number]).collect()
}

fn sized(image: &RgbaImage, (width, height): (u32, u32)) -> RgbaImage {
    if image.dimensions() == (width, height) {
        return image.clone();
    }
    imageops::resize(image, width, height, imageops::FilterType::Triangle)
}

fn with_alpha(image: &RgbaImage, alpha: &[u8]) -> RgbaImage {
    let mut out = image.clone();
    out.pixels_mut().zip(alpha).for_each(|(pixel, alpha)| pixel.0[ALPHA] = *alpha);
    out
}

fn opaque(image: &RgbaImage) -> RgbaImage {
    with_alpha(image, &vec![FULL; pixels(image.dimensions())])
}

/// The mean of what can be seen of a picture, as its colours are written.
pub(crate) fn mean_colour(image: &RgbaImage) -> [u8; 3] {
    middle_colour(image).map(|light| (light.powf(1.0 / 2.2) * f32::from(FULL)).round() as u8)
}

/// The mean of what can be seen of a picture, as light.
fn middle_colour(image: &RgbaImage) -> [f32; 3] {
    let light = |byte: u8| (f32::from(byte) / f32::from(FULL)).powf(2.2);
    let (mut sums, mut seen) = ([0.0; 3], 0.0);
    for pixel in image.pixels() {
        let weight = f32::from(pixel.0[ALPHA]);
        (0..3).for_each(|i| sums[i] += light(pixel.0[i]) * weight);
        seen += weight;
    }
    sums.map(|sum| if seen > 0.0 { sum / seen } else { 0.0 })
}
