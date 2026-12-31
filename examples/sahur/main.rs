//! Make the "sahur" mod, which turns the Russian bots into Tung Tung Tung
//! Sahur: sahur [MODEL_FOLDER]
use std::collections::BTreeSet;
use std::path::Path;

use bf2042_explorer::mesh::{bones_used, Mesh};
use bf2042_explorer::mesh_write;
use bf2042_explorer::model::Model;
use bf2042_explorer::skeleton::{self, Skeleton};
use bf2042_explorer::stack::Writer;
use bf2042_explorer::{kinds, store::Store, Error, Result};
use image::{imageops, Rgba, RgbaImage};

const SOLDIER: &str = "characters/_soldier/_soldierskeleton";
/// Which of the model's own levels each of the game's five shows. All but the
/// first are far more detailed than the soldiers they replace.
const LEVELS: [usize; 5] = [0, 0, 1, 2, 3];
/// The furthest level draws the whole body with the legs' texture, so that
/// texture holds him on the left and the bat on the right.
const FAR: usize = 4;
const BODY_SHARE: f32 = 0.75;
const BAT_BONE: &str = "Spine2";
/// Polished wood, from 0 to 255.
const SMOOTHNESS: u8 = 80;
struct Parts {
    levels: Vec<Model>,
    bat: Model,
}

fn load(folder: &Path, soldier: &Skeleton) -> Result<Parts> {
    let mut levels = Vec::new();
    for (i, own) in LEVELS.into_iter().enumerate() {
        let mut model = Model::load(&folder.join(format!("body{own}.glb")))?;
        skeleton::fit(&mut model, soldier)?;
        if i == FAR {
            model.uvs.iter_mut().for_each(|uv| uv.x *= BODY_SHARE);
        }
        model.tidy();
        levels.push(model);
    }
    let mut bat = Model::load(&folder.join("bat.glb"))?;
    bat.attach(soldier.number(BAT_BONE).ok_or_else(|| Error::new("the soldier has no back"))?);
    bat.uvs.iter_mut().for_each(|uv| uv.x = BODY_SHARE + uv.x.clamp(0.0, 1.0) * (1.0 - BODY_SHARE));
    bat.tidy();
    Ok(Parts { levels, bat })
}

fn picture(path: &Path) -> Result<RgbaImage> {
    let mut image = image::open(path).map_err(|e| Error::new(e.to_string()))?.into_rgba8();
    image.pixels_mut().for_each(|p| p.0[3] = SMOOTHNESS);
    Ok(image)
}

fn resized(image: &RgbaImage, width: u32, height: u32) -> RgbaImage {
    imageops::resize(image, width, height, imageops::FilterType::Triangle)
}

struct Work<'a> {
    store: &'a Store,
    output: Writer,
    /// Bones the real soldiers lack: level, bone, and what stands in for it.
    swaps: BTreeSet<(usize, String, String)>,
}

impl Work<'_> {
    fn raw(&self, path: &str, kind: &str) -> Result<Vec<u8>> {
        let file = self.store.find(path, kind).ok_or_else(|| Error::new(format!("no {kind} {path}")))?;
        self.store.read(&self.store.index.entries[file])
    }

    /// `parts` gives the geometry of each section at one level.
    fn mesh<'m>(&mut self, path: &str, soldier: &Skeleton, parts: &dyn Fn(usize, &str) -> Option<&'m Model>) -> Result<()> {
        let mut raw = self.raw(path, kinds::MESH)?;
        let mesh = Mesh::parse(&raw)?;
        for (i, lod) in mesh.lods.iter().enumerate() {
            let data = self.store.chunk(&lod.chunk)?.ok_or_else(|| Error::new(format!("{path} is not installed")))?;
            let used = bones_used(&lod.shapes_in(&data)?);
            let mut models: Vec<Option<Model>> = lod.sections.iter().map(|s| parts(i, &s.name).cloned()).collect();
            for model in models.iter_mut().flatten() {
                for (from, to) in skeleton::restrict(model, soldier, &used)? {
                    self.swaps.insert((i, soldier.names[from].clone(), soldier.names[to].clone()));
                }
            }
            let models: Vec<_> = models.iter().map(Option::as_ref).collect();
            let data = mesh_write::rebuild(&mut raw, lod, &models).map_err(|e| Error::new(format!("{path} level {i}: {e}")))?;
            self.output.chunk(&lod.chunk, &data)?;
        }
        self.output.file(path, kinds::MESH, &raw)
    }
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let own = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/sahur/model");
    let folder = Path::new(args.first().map_or(own, String::as_str));
    let store = Store::open(&|_| {})?;
    let mut work = Work { store: &store, output: Writer::new(&store, "sahur"), swaps: BTreeSet::new() };
    let soldier = Skeleton::parse(&work.raw(SOLDIER, kinds::EBX)?)?;
    let parts = load(folder, &soldier)?;
    for (i, level) in parts.levels.iter().enumerate() {
        println!("level {i}: {} vertices, {} triangles", level.positions.len(), level.indices.len() / 3);
    }
    let body = |level: usize, section: &str| match (level, section) {
        (FAR, "M_LowerBody") => Some(&parts.levels[FAR]),
        (_, "M_LowerBody") => Some(&parts.bat),
        (_, "M_UpperBody" | "M_Upper_Body") => Some(&parts.levels[level]),
        _ => None,
    };
    let skin = picture(&folder.join("triple_t.png"))?;
    let mut legs = RgbaImage::new(2048, 2048);
    let split = (2048.0 * BODY_SHARE) as u32;
    imageops::replace(&mut legs, &resized(&skin, split, 2048), 0, 0);
    imageops::replace(&mut legs, &resized(&picture(&folder.join("triple_t_bat.png"))?, 2048 - split, 2048), split as i64, 0);
    let plain = |colour| RgbaImage::from_pixel(4, 4, Rgba(colour));
    let (no_camo, no_detail, flat) = (plain([0, 0, 0, 255]), plain([0, 0, 0, 255]), plain([128, 128, 128, 0]));
    for n in 1..=4 {
        let root = "characters/ai/rus";
        for sex in ["m", "f"] {
            work.mesh(&format!("{root}/body/body_0{n}/ai_rus_{sex}_body_0{n}_mesh"), &soldier, &body)?;
        }
        work.mesh(&format!("{root}/head/head_0{n}/ai_rus_m_head_0{n}_mesh"), &soldier, &|_, _| None)?;
        for (part, image) in [("upper", &skin), ("lower", &legs)] {
            let name = format!("{root}/body/body_0{n}/textures/t_ai_rus_body_0{n}_{part}body");
            work.output.picture(&format!("{name}_cs"), image)?;
            work.output.picture(&format!("{name}_cm"), &no_camo)?;
            work.output.picture(&format!("{name}_id"), &no_detail)?;
            work.output.picture(&format!("{name}_nx"), &flat)?;
        }
    }
    work.mesh("characters/ai/rus/face/face_01/ai_rus_m_face_01_mesh", &soldier, &|_, _| None)?;
    for (level, from, to) in &work.swaps {
        println!("level {level}: {from} -> {to}");
    }
    Ok(())
}
