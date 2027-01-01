//! A sky of its own for a map: a sun, its shadows and how bright it all is.
use std::path::Path;

use super::light;
use super::plan::Sun;
use super::{id_of, is_a, ordered_ids, Files, FOLDER, POINTER_SIZE};
use crate::archive::Guid;
use crate::assemble::{Assembly, Pick};
use crate::ebx_new::{Link, NewFile, Row};
use crate::ebx_write::Draft;
use crate::scenery::{texture_files, File};
use crate::texture::Texture;
use crate::{Error, Result};

const PARTS: [&str; 6] =
    ["OutdoorLightComponentData", "SkyComponentData", "TonemapComponentData", "ShadowsComponentData", "GiComponentData", "OceanComponentData"];

/// What tells every shader which weather the map has. The level's shader table
/// only has the one it was compiled for, so without these the game finds no
/// shader for most of what stands there, and leaves it out.
const WEATHER: [&str; 3] = ["WeatheringType", "WeatheringRain", "WeatheringTypeVec"];
const SHADER_VALUE: &str = "ShaderParamsComponentData";
/// Where such a part has the name of its value.
const VALUE_NAME_AT: usize = 160;

/// Where the sky part has its pictures: from the horizon up, all around with
/// the ground, and the small clouds.
const PANORAMA_AT: usize = 400;
const AROUND_AT: usize = 408;
const CLOUDS_AT: usize = 376;
const PICTURE_GROUP: &str = "Sky_HDR";
/// How many parts an entity has for players, and the number of such a part.
/// Skies have none for the server.
const PART_COUNT_AT: usize = 114;
const PART_NUMBER_AT: usize = 106;

pub struct Sky {
    /// Of the file, and of its main object.
    pub ids: (Guid, Guid),
    /// Itself first, then its pictures.
    pub files: Vec<File>,
}

fn is_weather(file: &Draft, object: usize) -> bool {
    let name = || file.text(file.target(file.at(object).ok()? + VALUE_NAME_AT)?).ok();
    is_a(file, object, SHADER_VALUE) && name().is_some_and(|name| WEATHER.contains(&name.as_str()))
}

/// Say how many parts the sky has left, and number them again. The game makes
/// room for that many, and crashes when a part is missing.
fn number_parts(file: &mut Draft) -> Result<()> {
    let entity = (0..file.len()).find(|&object| is_a(file, object, "VisualEnvironmentEntityData")).ok_or_else(|| Error::new("the sky has no entity"))?;
    let (start, count) = file.list(file.field(entity, "Components")?)?;
    for number in 0..count {
        let part = file.target(start + POINTER_SIZE * number).ok_or_else(|| Error::new("the sky lacks a part"))?;
        file.put(part + PART_NUMBER_AT, &[number as u8])?;
    }
    file.put(file.at(entity)? + PART_COUNT_AT, &[count as u8])
}

/// `scan` is a picture of the light from all around. Without it the sky is
/// black.
pub fn make(files: &Files, path: &str, sun: &Sun, scan: Option<&Path>) -> Result<Sky> {
    let mut from = files.open(&format!("{FOLDER}/lighting/ve_mp_ridge_01_base"))?;
    let entity = (0..from.len()).find(|&object| is_a(&from, object, "VisualEnvironmentEntityData")).ok_or_else(|| Error::new("the sky has no entity"))?;
    let parts: Vec<usize> = (0..from.len()).filter(|&object| PARTS.iter().any(|kind| is_a(&from, object, kind)) || is_weather(&from, object)).collect();
    let places = parts.iter().map(|&object| from.at(object)).collect::<Result<Vec<_>>>()?;
    let components = from.field(entity, "Components")?;
    from.keep_rows(components, POINTER_SIZE, &|file, row| file.target(row).is_some_and(|target| places.contains(&target)))?;

    let ids = (id_of(path), id_of(&format!("{path}/blueprint")));
    let mut assembly = Assembly::default();
    for at in from.references() {
        assembly.replaced.extend(from.imported(at).map(|other| (other, None)));
    }
    let mut pictures = Vec::new();
    if let Some(scan) = scan {
        let (panorama, around) = light::pictures(scan)?;
        let sky = (0..from.len()).find(|&object| is_a(&from, object, PARTS[1])).ok_or_else(|| Error::new("the sky has no sky"))?;
        for (name, at, picture) in [("panorama", PANORAMA_AT, panorama), ("around", AROUND_AT, around)] {
            let old = from.imported(from.at(sky)? + at).ok_or_else(|| Error::new("the sky has no such picture"))?;
            let new = texture_files(&mut pictures, &format!("{path}_{name}"), PICTURE_GROUP, |chunk| Texture::of_light(&picture, chunk))?;
            assembly.replaced.insert(old, Some(new));
        }
        // moves small clouds over the picture, on all maps alike
        let clouds = from.imported(from.at(sky)? + CLOUDS_AT).ok_or_else(|| Error::new("the sky has no clouds"))?;
        assembly.replaced.insert(clouds, Some(clouds));
    }
    let all: Vec<usize> = [0, entity].into_iter().chain(parts).collect();
    let others = ordered_ids((1..all.len()).map(|i| format!("{path}/{i}")));
    let picks: Vec<Pick> = all.iter().zip([ids.1].into_iter().chain(others)).map(|(&object, guid)| Pick { from: &from, object, guid: Some(guid) }).collect();
    let mut out = NewFile::new(ids.0);
    assembly.add_all(&mut out, 0, &picks)?;

    let mut out = Draft::parse(&out.to_bytes()?)?;
    let light = (0..out.len()).find(|&object| is_a(&out, object, PARTS[0])).ok_or_else(|| Error::new("the sky has no sun"))?;
    let values: [(&str, &[u8]); 3] = [("CloudShadowEnable", &[0]), ("SunRotationX", &sun.direction.to_le_bytes()), ("SunRotationY", &sun.height.to_le_bytes())];
    for (field, value) in values {
        let at = out.field(light, field)?;
        out.put(at, value)?;
    }
    number_parts(&mut out)?;
    let name = out.field(0, "Name")?;
    out.put_row(name, &Row { data: vec![0; POINTER_SIZE], links: vec![(0, Link::Text(path.to_owned()))] })?;
    pictures.insert(0, File::Ebx(path.to_owned(), out.to_bytes()));
    Ok(Sky { ids, files: pictures })
}
