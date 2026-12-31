//! Save files in formats other programs open.
use std::fmt::Write;
use std::path::{Path, PathBuf};

use crate::ebx::Ebx;
use crate::index::Entry;
use crate::mesh::{Mesh, Shape};
use crate::store::Store;
use crate::texture::Texture;
use crate::{kinds, sound, Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// PNG, WAV, GLB or text, whichever suits the file.
    Converted,
    Raw,
}

/// Save one file below `folder`, keeping its path in the game.
pub fn save(store: &Store, entry: &Entry, folder: &Path, form: Form) -> Result<Vec<PathBuf>> {
    let base = target(folder, &entry.path)?;
    let files = match form {
        Form::Raw => vec![(raw_extension(store, entry), store.read(entry)?)],
        Form::Converted => convert(store, entry)?,
    };
    if let Some(parent) = base.parent() {
        std::fs::create_dir_all(parent)?;
    }
    files
        .into_iter()
        .map(|(extension, data)| {
            let path = PathBuf::from(format!("{}{extension}", base.display()));
            std::fs::write(&path, data)?;
            Ok(path)
        })
        .collect()
}

/// Paths come from the game's data, so they must not leave the folder.
fn target(folder: &Path, path: &str) -> Result<PathBuf> {
    let mut out = folder.to_owned();
    for part in path.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err(Error::new(format!("{path} is not a safe file name")));
        }
        out.push(part.replace(['\\', ':', '*', '?', '"', '<', '>', '|'], "_"));
    }
    Ok(out)
}

fn raw_extension(store: &Store, entry: &Entry) -> String {
    match store.kind(entry) {
        kinds::STARTUP => String::new(),
        kind => format!(".{}", kinds::extension(kind)),
    }
}

fn convert(store: &Store, entry: &Entry) -> Result<Vec<(String, Vec<u8>)>> {
    match store.kind(entry) {
        kinds::EBX => Ok(vec![(".txt".to_owned(), ebx_text(store, entry)?.into_bytes())]),
        kinds::TEXTURE => textures(store, entry),
        kinds::SOUND => sounds(store, entry),
        kinds::MESH => {
            let mesh = Mesh::parse(&store.read(entry)?)?;
            let shapes = first_installed(store, &mesh)?;
            Ok(vec![(".glb".to_owned(), glb(&mesh.name, &shapes)?)])
        }
        _ => Ok(vec![(raw_extension(store, entry), store.read(entry)?)]),
    }
}

/// The most detailed level that is there.
pub fn first_installed(store: &Store, mesh: &Mesh) -> Result<Vec<Shape>> {
    let mut last = Error::new("mesh has no levels of detail");
    for lod in &mesh.lods {
        match lod.shapes(store) {
            Ok(shapes) => return Ok(shapes),
            Err(error) => last = error,
        }
    }
    Err(last)
}

pub fn ebx_text(store: &Store, entry: &Entry) -> Result<String> {
    Ok(Ebx::parse(&store.read(entry)?)?.to_text(&|guid| store.path_of(guid)))
}

fn textures(store: &Store, entry: &Entry) -> Result<Vec<(String, Vec<u8>)>> {
    let (texture, data) = Texture::load(store, &store.read(entry)?)?;
    let mut out = vec![(".dds".to_owned(), texture.dds(&data))];
    for slice in 0..texture.slices {
        let name = if texture.slices == 1 { ".png".to_owned() } else { format!(".{slice}.png") };
        out.push((name, png(&texture.picture(&data, slice)?)?));
    }
    Ok(out)
}

fn png(picture: &image::RgbaImage) -> Result<Vec<u8>> {
    let mut out = std::io::Cursor::new(Vec::new());
    picture
        .write_to(&mut out, image::ImageFormat::Png)
        .map_err(|e| Error::new(format!("PNG: {e}")))?;
    Ok(out.into_inner())
}

fn sounds(store: &Store, entry: &Entry) -> Result<Vec<(String, Vec<u8>)>> {
    let (clips, _) = sound::load(store, &entry.path)?;
    if clips.is_empty() {
        return Err(Error::new("none of this sound's clips are installed"));
    }
    clips.iter().map(|clip| Ok((format!(".{}.wav", clip.label), sound::wav(clip)?))).collect()
}

/// Gathers a GLB's binary part, and describes each run of it.
#[derive(Default)]
struct Buffer {
    data: Vec<u8>,
    views: String,
    accessors: String,
    count: usize,
}

impl Buffer {
    fn add<T: bytemuck::Pod>(&mut self, rows: &[T], component: u32, shape: &str, extra: &str) -> usize {
        let start = self.data.len();
        let raw: &[u8] = bytemuck::cast_slice(rows);
        self.data.extend_from_slice(raw);
        // every run starts on a four byte boundary
        self.data.resize(self.data.len().next_multiple_of(4), 0);
        let comma = if self.count == 0 { "" } else { "," };
        let parts = if shape == "SCALAR" { rows.len() * std::mem::size_of::<T>() / 4 } else { rows.len() };
        let _ = write!(self.views, r#"{comma}{{"buffer":0,"byteOffset":{start},"byteLength":{}}}"#, raw.len());
        let _ = write!(
            self.accessors,
            r#"{comma}{{"bufferView":{},"componentType":{component},"count":{parts},"type":"{shape}"{extra}}}"#,
            self.count
        );
        self.count += 1;
        self.count - 1
    }
}

const FLOAT: u32 = 5126;
const UNSIGNED_INT: u32 = 5125;

fn bounds(rows: &[[f32; 3]]) -> ([f32; 3], [f32; 3]) {
    let mut low = [f32::MAX; 3];
    let mut high = [f32::MIN; 3];
    for row in rows {
        for k in 0..3 {
            low[k] = low[k].min(row[k]);
            high[k] = high[k].max(row[k]);
        }
    }
    (low, high)
}

/// A binary glTF, which Blender opens directly.
pub fn glb(name: &str, shapes: &[Shape]) -> Result<Vec<u8>> {
    if shapes.is_empty() {
        return Err(Error::new("mesh has nothing to draw"));
    }
    let mut buffer = Buffer::default();
    let (mut parts, mut materials) = (Vec::new(), Vec::new());
    for (i, shape) in shapes.iter().enumerate() {
        let (low, high) = bounds(&shape.positions);
        let extra = format!(r#","min":{low:?},"max":{high:?}"#);
        let mut names = vec![format!(
            r#""POSITION":{}"#,
            buffer.add(&shape.positions, FLOAT, "VEC3", &extra)
        )];
        names.push(format!(r#""NORMAL":{}"#, buffer.add(&shape.normals, FLOAT, "VEC3", "")));
        if !shape.uvs.is_empty() {
            names.push(format!(r#""TEXCOORD_0":{}"#, buffer.add(&shape.uvs, FLOAT, "VEC2", "")));
        }
        let indices = buffer.add(&shape.indices, UNSIGNED_INT, "SCALAR", "");
        parts.push(format!(r#"{{"attributes":{{{}}},"indices":{indices},"material":{i}}}"#, names.join(",")));
        materials.push(format!(r#"{{"name":{:?}}}"#, shape.name));
    }
    let mut json = format!(
        concat!(
            r#"{{"asset":{{"version":"2.0","generator":"bf2042-explorer"}},"scene":0,"#,
            r#""scenes":[{{"nodes":[0]}}],"nodes":[{{"mesh":0,"name":{0:?}}}],"#,
            r#""meshes":[{{"name":{0:?},"primitives":[{1}]}}],"materials":[{2}],"#,
            r#""buffers":[{{"byteLength":{3}}}],"bufferViews":[{4}],"accessors":[{5}]}}"#
        ),
        name,
        parts.join(","),
        materials.join(","),
        buffer.data.len(),
        buffer.views,
        buffer.accessors
    )
    .into_bytes();
    json.resize(json.len().next_multiple_of(4), b' ');
    let mut out = Vec::new();
    let total = 12 + 8 + json.len() + 8 + buffer.data.len();
    out.extend(b"glTF");
    for word in [2, total as u32, json.len() as u32] {
        out.extend(word.to_le_bytes());
    }
    out.extend(b"JSON");
    out.extend(json);
    out.extend((buffer.data.len() as u32).to_le_bytes());
    out.extend(b"BIN\0");
    out.extend(buffer.data);
    Ok(out)
}
