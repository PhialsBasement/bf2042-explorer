//! Textures: a small header resource, with the pixels in a chunk.
use half::f16;
use image::{imageops, Rgb32FImage, RgbaImage};

use crate::archive::Guid;
use crate::archives::stored_start;
use crate::store::Store;
use crate::streaming::Group;
use crate::{bc6h, bc7, bytes, Error, Result};

const FORMAT_AT: usize = 12;
/// The format for light, which can be brighter than white.
const LIGHT: u32 = 64;
const MIP_LIMIT: usize = 15;
const HEADER_SIZE: usize = 116;
const FILE_SIZE: usize = 144;
/// The name of the group that sets its quality has this much room.
const GROUP_SIZE: usize = 16;
const KIND_3D: u32 = 2;
/// In BC7.
const BLOCK_BYTES: usize = 16;
/// Anything larger is a damaged header.
const SIDE_LIMIT: usize = 16384;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Layout {
    /// Compressed 4x4 blocks: bytes in one.
    Block(usize),
    /// Bytes in one pixel.
    Pixel(usize),
}

/// (the game's RenderFormat number, name, DXGI number, layout)
type Format = (u32, &'static str, u32, Layout);
use Layout::{Block, Pixel};
const FORMATS: [Format; 32] = [
    (6, "R8", 61, Pixel(1)),
    (8, "R8 sRGB", 61, Pixel(1)),
    (11, "RG8", 49, Pixel(2)),
    (18, "RGBA8", 28, Pixel(4)),
    (20, "RGBA8 sRGB", 29, Pixel(4)),
    (23, "BGRA8", 87, Pixel(4)),
    (24, "BGRA8 sRGB", 91, Pixel(4)),
    (27, "RGB10A2", 24, Pixel(4)),
    (30, "R16 float", 54, Pixel(2)),
    (31, "R16", 56, Pixel(2)),
    (35, "RG16 float", 34, Pixel(4)),
    (36, "RG16", 35, Pixel(4)),
    (40, "RGBA16 float", 10, Pixel(8)),
    (41, "RGBA16", 11, Pixel(8)),
    (45, "R32 float", 41, Pixel(4)),
    (48, "RG32 float", 16, Pixel(8)),
    (51, "RGBA32 float", 2, Pixel(16)),
    (54, "BC1", 71, Block(8)),
    (55, "BC1 sRGB", 72, Block(8)),
    (56, "BC1A", 71, Block(8)),
    (57, "BC1A sRGB", 72, Block(8)),
    (58, "BC2", 74, Block(16)),
    (59, "BC2 sRGB", 75, Block(16)),
    (60, "BC3", 77, Block(16)),
    (61, "BC3 sRGB", 78, Block(16)),
    (62, "BC4", 80, Block(8)),
    (63, "BC5", 83, Block(16)),
    (64, "BC6H", 95, Block(16)),
    (65, "BC6H signed", 96, Block(16)),
    (66, "BC7", 98, Block(16)),
    (67, "BC7 sRGB", 99, Block(16)),
    (123, "D16", 56, Pixel(2)),
];

#[derive(Debug, Clone)]
pub struct Texture {
    kind: u32,
    format: Format,
    pub width: usize,
    pub height: usize,
    pub slices: usize,
    /// Bytes in each mip of one slice, or of the whole 3D texture.
    pub mips: Vec<usize>,
    pub chunk: Guid,
}

impl Texture {
    pub fn parse(raw: &[u8]) -> Result<Texture> {
        bytes::slice(raw, 0, HEADER_SIZE)?;
        let kind = bytes::u32_le(raw, 8)?;
        let number = bytes::u32_le(raw, FORMAT_AT)?;
        let side = |at| bytes::u16_le(raw, at).map(usize::from);
        let (width, height, depth, slices) = (side(22)?, side(24)?, side(26)?, side(28)?);
        let count = raw[30] as usize;
        let sizes_ok = (1..=SIDE_LIMIT).contains(&width) && (1..=SIDE_LIMIT).contains(&height);
        if !sizes_ok || !(1..=MIP_LIMIT).contains(&count) {
            return Err(Error::new("texture header is not valid"));
        }
        let format = *FORMATS
            .iter()
            .find(|f| f.0 == number)
            .ok_or_else(|| Error::new(format!("texture format {number} is not supported")))?;
        Ok(Texture {
            kind,
            format,
            width,
            height,
            slices: if kind == KIND_3D { depth } else { slices }.max(1),
            mips: (0..count)
                .map(|i| Ok(bytes::u32_le(raw, 52 + 4 * i)? as usize))
                .collect::<Result<_>>()?,
            chunk: bytes::array(raw, 36)?,
        })
    }

    pub fn load(store: &Store, raw: &[u8]) -> Result<(Texture, Vec<u8>)> {
        let texture = Texture::parse(raw)?;
        let data = store
            .chunk(&texture.chunk)?
            .ok_or_else(|| Error::new("this texture's pixels are not installed"))?;
        Ok((texture, data))
    }

    /// The file of a new texture, all of whose pixels are in one chunk of its
    /// bundle.
    pub fn header(&self, path: &str, group: &str) -> Vec<u8> {
        self.file(path, group, 0, 0)
    }

    /// The same for one whose largest versions are only loaded up close, and
    /// where in its chunk the rest starts, in bytes. None for one that is too
    /// small for that.
    pub fn streamed_header(&self, path: &str, group: &Group) -> Result<Option<(Vec<u8>, u32)>> {
        if self.slices != 1 {
            return Err(Error::new("textures with several slices cannot be streamed yet"));
        }
        let skipped = group.skipped(&self.mips);
        let start = self.mips[..skipped].iter().sum::<usize>();
        let start = u32::try_from(start).map_err(|_| Error::new("the texture is too large"))?;
        Ok((skipped > 0).then(|| (self.file(path, group.name, skipped as u8, group.mark), start)))
    }

    fn file(&self, path: &str, group: &str, skipped: u8, mark: u32) -> Vec<u8> {
        let mut out = Vec::new();
        let start = |mip: usize| self.mips.iter().take(mip).sum::<usize>();
        // where the second and third mip start, once stored
        for mip in [1, 2] {
            let at = if self.mips.len() > mip { stored_start(start(mip)) } else { 0 };
            out.extend((at as u32).to_le_bytes());
        }
        for word in [self.kind, self.format.0, 0] {
            out.extend(word.to_le_bytes());
        }
        // the first says the same as the fifth byte of the bundle's meta
        for side in [usize::from(skipped > 0), self.width, self.height, 1, self.slices] {
            out.extend((side as u16).to_le_bytes());
        }
        out.extend([self.mips.len() as u8, skipped]);
        out.extend(mark.to_le_bytes());
        out.extend(self.chunk);
        out.extend((0..MIP_LIMIT).flat_map(|i| (self.mips.get(i).copied().unwrap_or(0) as u32).to_le_bytes()));
        out.extend((start(self.mips.len()) as u32).to_le_bytes());
        out.extend(crate::bytes::name_hash(path).to_le_bytes());
        let mut name = group.as_bytes()[..group.len().min(GROUP_SIZE - 1)].to_vec();
        name.resize(GROUP_SIZE, 0);
        out.extend(name);
        out.resize(FILE_SIZE, 0);
        out
    }

    /// A new texture with this picture: its description and its pixels.
    pub fn new(image: &RgbaImage, is_colour: bool, chunk: Guid) -> Result<(Texture, Vec<u8>)> {
        let texture = Texture::like(image, is_colour, chunk)?;
        let data = texture.encode(image)?;
        Ok((texture, data))
    }

    /// A new texture for the interface, which shows it as large as it is and has
    /// no smaller versions.
    pub fn of_interface(image: &RgbaImage, chunk: Guid) -> Result<(Texture, Vec<u8>)> {
        const BLOCK_SIDE: u32 = 4;
        let (width, height) = image.dimensions();
        if width == 0 || height == 0 || width % BLOCK_SIDE + height % BLOCK_SIDE != 0 || width.max(height) as usize > SIDE_LIMIT {
            return Err(Error::new(format!("a picture of the interface cannot be {width} by {height}")));
        }
        let format = *FORMATS.iter().find(|f| f.0 == 67).ok_or_else(|| Error::new("no such format"))?;
        let data = bc7::encode(image);
        Ok((Texture { kind: 0, format, width: width as usize, height: height as usize, slices: 1, mips: vec![data.len()], chunk }, data))
    }

    /// The description of a new texture for this picture, without its pixels.
    pub fn like(image: &RgbaImage, is_colour: bool, chunk: Guid) -> Result<Texture> {
        let number = if is_colour { 67 } else { 66 };
        let format = *FORMATS.iter().find(|f| f.0 == number).ok_or_else(|| Error::new("no such format"))?;
        if image.width().max(image.height()) as usize > SIDE_LIMIT || image.width().min(image.height()) == 0 {
            return Err(Error::new(format!("a picture cannot be {} by {}", image.width(), image.height())));
        }
        let (width, height) = (nearest_power_of_two(image.width()) as usize, nearest_power_of_two(image.height()) as usize);
        let count = width.max(height).ilog2() + 1;
        let mip = |mip: u32| (width >> mip).max(1).div_ceil(4) * (height >> mip).max(1).div_ceil(4) * BLOCK_BYTES;
        Ok(Texture { kind: 0, format, width, height, slices: 1, mips: (0..count).map(mip).collect(), chunk })
    }

    /// The pixels that show `image` in this texture, in BC7.
    pub fn encode(&self, image: &RgbaImage) -> Result<Vec<u8>> {
        let half = |side: u32| (side / 2).max(1);
        let mut data = Vec::with_capacity(self.mips.iter().sum());
        let mut now = resized(image, self.width as u32, self.height as u32);
        for (number, &size) in self.mips.iter().enumerate() {
            if number > 0 {
                now = resized(&now, half(now.width()), half(now.height()));
            }
            let mip = bc7::encode(&now);
            if mip.len() != size {
                return Err(Error::new("a mip came out the wrong size"));
            }
            data.extend(mip);
        }
        Ok(data)
    }

    /// A new texture with a picture of light, such as a sky. It has no smaller
    /// versions, as the game's skies have none.
    pub fn of_light(image: &Rgb32FImage, chunk: Guid) -> Result<(Texture, Vec<u8>)> {
        let (width, height) = (image.width() as usize, image.height() as usize);
        if !width.is_power_of_two() || !height.is_power_of_two() || width.max(height) > SIDE_LIMIT {
            return Err(Error::new(format!("a picture of light cannot be {width} by {height}")));
        }
        let format = *FORMATS.iter().find(|f| f.0 == LIGHT).ok_or_else(|| Error::new("no such format"))?;
        let data = bc6h::encode(image);
        Ok((Texture { kind: 0, format, width, height, slices: 1, mips: vec![data.len()], chunk }, data))
    }

    /// The header and data that show `image` in this texture's place, at the
    /// same size. The game reads BC3 and BC7 alike, and BC7 looks better.
    pub fn repaint(raw: &[u8], image: &RgbaImage) -> Result<(Vec<u8>, Vec<u8>)> {
        let texture = Texture::parse(raw)?;
        let format = match texture.format.0 {
            60 | 66 => 66,
            61 | 67 => 67,
            _ => return Err(Error::new(format!("{} textures cannot be repainted yet", texture.format.1))),
        };
        if texture.slices != 1 {
            return Err(Error::new("textures with several slices cannot be repainted yet"));
        }
        let data = texture.encode(image)?;
        let mut header = raw.to_vec();
        header[FORMAT_AT..FORMAT_AT + 4].copy_from_slice(&u32::to_le_bytes(format));
        Ok((header, data))
    }

    /// The game's RenderFormat number.
    pub fn format(&self) -> u32 {
        self.format.0
    }

    pub fn format_name(&self) -> &'static str {
        self.format.1
    }

    /// Bytes in the largest mip of one slice.
    fn slice_size(&self) -> usize {
        match self.format.3 {
            Block(size) => self.width.div_ceil(4) * self.height.div_ceil(4) * size,
            Pixel(size) => self.width * self.height * size,
        }
    }

    /// The largest mip of one slice.
    pub fn picture(&self, data: &[u8], slice: usize) -> Result<RgbaImage> {
        if slice >= self.slices {
            return Err(Error::new(format!("there are only {} slices", self.slices)));
        }
        let size = self.slice_size();
        let part = bytes::slice(data, slice * size, size)?;
        let pixels = match self.format.3 {
            Block(size) => self.blocks(part, size),
            Pixel(size) => part.chunks_exact(size).flat_map(|p| self.pixel(p)).collect(),
        };
        RgbaImage::from_raw(self.width as u32, self.height as u32, pixels)
            .ok_or_else(|| Error::new("texture has the wrong number of pixels"))
    }

    fn blocks(&self, data: &[u8], size: usize) -> Vec<u8> {
        let mut out = vec![0; self.width * self.height * 4];
        for (i, block) in data.chunks_exact(size).enumerate() {
            let tile = self.tile(block);
            let (left, top) = (i % self.width.div_ceil(4) * 4, i / self.width.div_ceil(4) * 4);
            // the last blocks can hang over the edge
            let wide = (self.width - left).min(4);
            for row in 0..(self.height - top).min(4) {
                let to = ((top + row) * self.width + left) * 4;
                out[to..to + wide * 4].copy_from_slice(&tile[row * 16..row * 16 + wide * 4]);
            }
        }
        out
    }

    /// One 4x4 block as RGBA.
    fn tile(&self, block: &[u8]) -> [u8; 64] {
        let mut out = [255; 64];
        match self.format.0 {
            54..=57 => bcdec_rs::bc1(block, &mut out, 16),
            58 | 59 => bcdec_rs::bc2(block, &mut out, 16),
            60 | 61 => bcdec_rs::bc3(block, &mut out, 16),
            62 => {
                let mut grey = [0; 16];
                bcdec_rs::bc4(block, &mut grey, 4, false);
                for (pixel, g) in out.chunks_exact_mut(4).zip(grey) {
                    pixel[..3].fill(g);
                }
            }
            63 => {
                let mut pairs = [0; 32];
                bcdec_rs::bc5(block, &mut pairs, 8, false);
                for (pixel, pair) in out.chunks_exact_mut(4).zip(pairs.chunks_exact(2)) {
                    pixel[..3].copy_from_slice(&[pair[0], pair[1], 0]);
                }
            }
            64 | 65 => {
                let mut light = [0f32; 48];
                bcdec_rs::bc6h_float(block, &mut light, 12, self.format.0 == 65);
                for (pixel, rgb) in out.chunks_exact_mut(4).zip(light.chunks_exact(3)) {
                    pixel[..3].copy_from_slice(&[level(rgb[0]), level(rgb[1]), level(rgb[2])]);
                }
            }
            _ => bcdec_rs::bc7(block, &mut out, 16),
        }
        out
    }

    fn pixel(&self, p: &[u8]) -> [u8; 4] {
        let half = |i: usize| level(f16::from_le_bytes([p[2 * i], p[2 * i + 1]]).to_f32());
        let full = |i: usize| level(f32::from_le_bytes([p[4 * i], p[4 * i + 1], p[4 * i + 2], p[4 * i + 3]]));
        match self.format.0 {
            6 | 8 => [p[0], p[0], p[0], 255],
            11 => [p[0], p[1], 0, 255],
            23 | 24 => [p[2], p[1], p[0], p[3]],
            27 => {
                let word = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
                let ten = |shift: u32| (word >> shift >> 2) as u8;
                [ten(0), ten(10), ten(20), (word >> 30) as u8 * 85]
            }
            30 => [half(0), half(0), half(0), 255],
            31 | 123 => [p[1], p[1], p[1], 255],
            35 => [half(0), half(1), 0, 255],
            36 => [p[1], p[3], 0, 255],
            40 => [half(0), half(1), half(2), half(3)],
            41 => [p[1], p[3], p[5], p[7]],
            45 => [full(0), full(0), full(0), 255],
            48 => [full(0), full(1), 0, 255],
            51 => [full(0), full(1), full(2), full(3)],
            _ => [p[0], p[1], p[2], p[3]],
        }
    }

    /// The whole texture as a DDS file.
    pub fn dds(&self, data: &[u8]) -> Vec<u8> {
        let solid = self.kind == KIND_3D;
        let depth = if solid { self.slices as u32 } else { 1 };
        let mut words = [0u32; 37];
        words[0] = u32::from_le_bytes(*b"DDS ");
        // caps, height, width, format, mip count, linear size, depth
        words[1..8].copy_from_slice(&[
            124,
            0xa1007 | if solid { 0x80_0000 } else { 0 },
            self.height as u32,
            self.width as u32,
            self.mips[0] as u32,
            depth,
            self.mips.len() as u32,
        ]);
        words[19..22].copy_from_slice(&[32, 4, u32::from_le_bytes(*b"DX10")]);
        words[27..29].copy_from_slice(&[0x40_1008, if solid { 0x20_0000 } else { 0 }]);
        let arrays = if solid { 1 } else { self.slices as u32 };
        words[32..37].copy_from_slice(&[self.format.2, if solid { 4 } else { 3 }, 0, arrays, 0]);
        let mut out: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        if solid || self.slices == 1 {
            out.extend_from_slice(data);
            return out;
        }
        // the game stores mip by mip, DDS wants slice by slice
        for slice in 0..self.slices {
            let mut start = 0;
            for &size in &self.mips {
                let at = start + slice * size;
                out.extend_from_slice(data.get(at..at + size).unwrap_or_default());
                start += size * self.slices;
            }
        }
        out
    }
}

/// A picture just above a power would take four times the room for nothing.
fn nearest_power_of_two(side: u32) -> u32 {
    let above = side.next_power_of_two();
    let below = (above / 2).max(1);
    if side - below < above - side { below } else { above }
}

/// Light from 0 to 1 as a byte; brighter light is clipped.
fn level(light: f32) -> u8 {
    (light.clamp(0.0, 1.0) * 255.0) as u8
}

fn resized(image: &RgbaImage, width: u32, height: u32) -> RgbaImage {
    if image.dimensions() == (width, height) {
        return image.clone();
    }
    imageops::resize(image, width, height, imageops::FilterType::Triangle)
}
