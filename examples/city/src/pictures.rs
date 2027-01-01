//! The pictures on the models: found in the source's dictionaries, unpacked, and written once by content.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::Mutex;

use rayon::prelude::*;
use sha1::{Digest, Sha1};

use crate::archive::Archives;
use crate::error::{Error, Result};
use crate::source::{read_textures, Format, Texture};

/// Bytes of the content's hash that name a picture; enough for thousands without a clash.
const NAME_BYTES: usize = 8;
const HALF: u8 = 128;
/// Alpha between these is neither a hole nor solid.
const SOFT: std::ops::RangeInclusive<u8> = 24..=231;

/// A picture that a material asks for: the dictionary of its model, and its name.
pub type Ask = (String, String);

/// What is known of a picture once it is unpacked.
#[derive(Clone, Debug)]
pub struct Picture {
    /// Its file in `pictures/`.
    pub file: String,
    /// The part of it that is more see-through than not, from 0 to 1.
    pub holes: f32,
    /// The part of it that is half see-through.
    pub soft: f32,
}

#[derive(Default)]
pub struct Pictures {
    found: HashMap<Ask, Picture>,
    /// By name, for those that are nowhere.
    stand_ins: HashMap<String, Picture>,
    pub missing: BTreeMap<String, usize>,
    pub unread: Vec<String>,
}

fn dictionary(archives: &Archives, name: &str) -> Result<Vec<Texture>> {
    let mut all: Vec<Texture> = Vec::new();
    for file in archives.read_all(name)? {
        let textures = read_textures(&file).map_err(|e| Error(format!("{name}: {e}")))?;
        for texture in textures {
            if !all.iter().any(|known| known.name == texture.name) {
                all.push(texture);
            }
        }
    }
    Ok(all)
}

fn unpack(texture: &Texture) -> Vec<u8> {
    let (width, height) = (texture.width, texture.height);
    if texture.format == Format::Bgra8 {
        return texture.data.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect();
    }
    const BLOCK: usize = 4;
    const PITCH: usize = 4 * BLOCK;
    let block_bytes = if texture.format == Format::Dxt1 { 8 } else { 16 };
    let mut pixels = vec![0u8; 4 * width * height];
    let mut block = [0u8; PITCH * BLOCK];
    for (i, packed) in texture.data.chunks_exact(block_bytes).enumerate() {
        match texture.format {
            Format::Dxt1 => bcdec_rs::bc1(packed, &mut block, PITCH),
            Format::Dxt3 => bcdec_rs::bc2(packed, &mut block, PITCH),
            _ => bcdec_rs::bc3(packed, &mut block, PITCH),
        }
        let across = width.div_ceil(BLOCK);
        let (left, top) = (BLOCK * (i % across), BLOCK * (i / across));
        let columns = BLOCK.min(width - left);
        for row in 0..BLOCK.min(height.saturating_sub(top)) {
            let to = 4 * ((top + row) * width + left);
            pixels[to..to + 4 * columns].copy_from_slice(&block[PITCH * row..PITCH * row + 4 * columns]);
        }
    }
    pixels
}

fn write(path: &Path, texture: &Texture, pixels: &[u8]) -> Result<()> {
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    use image::{ExtendedColorType, ImageEncoder};
    let is_solid = pixels.chunks_exact(4).all(|p| p[3] == u8::MAX);
    let without_alpha: Vec<u8>;
    let (data, colours) = if is_solid {
        without_alpha = pixels.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
        (without_alpha.as_slice(), ExtendedColorType::Rgb8)
    } else {
        (pixels, ExtendedColorType::Rgba8)
    };
    // Written beside it first, so that a run that is stopped leaves no half picture.
    let unfinished = path.with_extension("part");
    let file = std::io::BufWriter::new(std::fs::File::create(&unfinished)?);
    let encoder = PngEncoder::new_with_quality(file, CompressionType::Fast, FilterType::Adaptive);
    encoder.write_image(data, texture.width as u32, texture.height as u32, colours).map_err(|e| Error(format!("{}: {e}", path.display())))?;
    std::fs::rename(unfinished, path)?;
    Ok(())
}

/// What stands in for a picture that is nowhere: grey, or the colour that its name says, such as `149-149-149-255`.
fn one_colour(name: &str) -> Texture {
    const SIDE: usize = 4;
    let values: Vec<u8> = name.split('-').filter_map(|v| v.parse().ok()).collect();
    let pixel = if let [red, green, blue, alpha] = values[..] { [blue, green, red, alpha] } else { [HALF, HALF, HALF, u8::MAX] };
    Texture { name: name.into(), width: SIDE, height: SIDE, format: Format::Bgra8, data: pixel.repeat(SIDE * SIDE) }
}

/// Equal pictures are in several dictionaries: the first to claim a name in `written` writes it.
fn take(texture: &Texture, folder: Option<&Path>, written: &Mutex<HashSet<String>>) -> Result<Picture> {
    let pixels = unpack(texture);
    let mut content = Sha1::new();
    content.update((texture.width as u32).to_le_bytes());
    content.update(&pixels);
    let name: String = content.finalize()[..NAME_BYTES].iter().map(|b| format!("{b:02x}")).collect();
    let file = format!("{name}.png");
    let count = (pixels.len() / 4) as f32;
    let part = |is_so: &dyn Fn(u8) -> bool| pixels.chunks_exact(4).filter(|p| is_so(p[3])).count() as f32 / count;
    let picture = Picture { holes: part(&|a| a < HALF), soft: part(&|a| SOFT.contains(&a)), file };
    if let Some(folder) = folder {
        let path = folder.join(&picture.file);
        let is_first = written.lock().expect("no thread panics").insert(picture.file.clone());
        if is_first && !path.exists() {
            write(&path, texture, &pixels)?;
        }
    }
    Ok(picture)
}

impl Pictures {
    /// Finds all that is asked for, in the dictionaries and then inside `models`. With a folder, writes those that it lacks.
    pub fn read(archives: &Archives, models: &[String], asked: &HashSet<Ask>, folder: Option<&Path>) -> Result<Pictures> {
        let mut files = archives.names(".wtd");
        let dictionaries = files.len();
        files.extend(models.iter().map(String::as_str));
        let names_in = |(number, file): (usize, &&str)| match dictionary(archives, file) {
            // Most models have no pictures of their own, which the reader calls an error.
            Err(_) if number >= dictionaries => Ok(Vec::new()),
            found => found.map(|all| all.into_iter().map(|t| t.name).collect()),
        };
        let listed: Vec<Result<Vec<String>>> = files.par_iter().enumerate().map(names_in).collect();
        let mut pictures = Pictures::default();
        // For each name the dictionaries that have it, in order.
        let mut owners: HashMap<String, Vec<&str>> = HashMap::new();
        for (file, names) in files.iter().zip(listed) {
            match names {
                Ok(names) => names.into_iter().for_each(|name| owners.entry(name).or_default().push(*file)),
                Err(error) => pictures.unread.push(error.to_string()),
            }
        }
        // A model's own dictionary counts, or else the first that has the name.
        let mut wanted: HashMap<&str, HashMap<&str, Vec<&Ask>>> = HashMap::new();
        for ask in asked {
            let Some(having) = owners.get(&ask.1) else {
                *pictures.missing.entry(ask.1.clone()).or_default() += 1;
                continue;
            };
            let own = format!("{}.wtd", ask.0);
            let file = having.iter().find(|file| **file == own).unwrap_or(&having[0]);
            wanted.entry(file).or_default().entry(&ask.1).or_default().push(ask);
        }
        let written = Mutex::default();
        let taken: Vec<Vec<(Ask, Picture)>> = wanted
            .into_par_iter()
            .map(|(file, names)| {
                let mut taken = Vec::new();
                for texture in dictionary(archives, file)? {
                    let Some(asks) = names.get(texture.name.as_str()) else { continue };
                    let picture = take(&texture, folder, &written)?;
                    taken.extend(asks.iter().map(|ask| ((*ask).clone(), picture.clone())));
                }
                Ok(taken)
            })
            .collect::<Result<_>>()?;
        pictures.found = taken.into_iter().flatten().collect();
        for ask in asked.iter().filter(|ask| pictures.missing.contains_key(&ask.1)) {
            pictures.stand_ins.insert(ask.1.clone(), take(&one_colour(&ask.1), folder, &written)?);
        }
        pictures.stand_ins.insert(String::new(), take(&one_colour(""), folder, &written)?);
        Ok(pictures)
    }

    pub fn find(&self, dictionary: &str, name: &str) -> Option<&Picture> {
        self.found.get(&(dictionary.to_string(), name.to_string()))
    }

    /// The colour picture of a material: one of a single colour when the source has none.
    pub fn colour(&self, dictionary: &str, name: &str) -> Option<&Picture> {
        self.find(dictionary, name).or_else(|| self.stand_ins.get(name))
    }

    /// How many different pictures there are.
    pub fn files(&self) -> HashSet<&str> {
        self.found.values().map(|p| p.file.as_str()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_that_is_nowhere_has_the_colour_of_its_name() {
        assert_eq!(unpack(&one_colour("10-20-30-255"))[..4], [10, 20, 30, 255]);
        assert_eq!(unpack(&one_colour("script_rt"))[..4], [HALF, HALF, HALF, 255]);
    }
}
