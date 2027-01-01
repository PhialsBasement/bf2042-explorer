//! Make the "statue" mod: Tung Tung Tung Sahur, 15 metres tall, at every
//! base and objective of Exposure's Breakthrough. He is made from his own
//! model and pictures alone.
use std::path::Path;

use bf2042_explorer::{boxes::Bounds, ebx_write::Draft, kinds, model::Model, scenery::{self, Level, Look, NewObject, Place, Source, Surface}, stack::Writer, store::Store, Error, Result};
use glam::{Mat3, Vec3};
use image::RgbaImage;

const LEVEL: &str = "season01/game/levels/mp_ridge/breakthrough0";
const NAME: &str = "mods/sahur/statue_01";
/// The bases of both teams, and what they fight over.
const LAYERS: [&str; 3] = ["breakthrough0_team1", "breakthrough0_team2", "breakthrough0_global"];
const BASE: &str = "gmo_hq";
const OBJECTIVE: &str = "gmo_breakthrough_objective_capture";
// all in metres
const HEIGHT: f32 = 15.0;
const FROM_MIDDLE: f32 = 15.0;
const SUNK: f32 = 1.0;
/// Which of his levels of detail stops what.
const FOR_BULLETS: usize = 1;
const FOR_SOLDIERS: usize = 3;
/// Polished wood, from 0 to 255.
const SMOOTHNESS: u8 = 80;

fn main() -> Result<()> {
    let store = Store::open(&|_| {})?;
    let folder = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/examples/sahur/model"));
    let mut bodies = (0..4).map(|i| Model::load(&folder.join(format!("body{i}.glb")))).collect::<Result<Vec<_>>>()?;
    let mut bat = Model::load(&folder.join("bat.glb"))?;
    let size = Bounds::around(bodies[0].positions.iter().copied());
    let scale = HEIGHT / (size.high.y - size.low.y);
    let feet = Vec3::new((size.low.x + size.high.x) / 2.0, size.low.y, (size.low.z + size.high.z) / 2.0);
    for model in bodies.iter_mut().chain([&mut bat]) {
        model.positions.iter_mut().for_each(|p| *p = (*p - feet) * scale);
        // scenery does not bend, but every vertex has to follow something
        model.influences.iter_mut().for_each(|row| *row = vec![(0, 1.0)]);
        model.tidy();
    }
    let source = Source {
        for_soldiers: scenery::joined([&bodies[FOR_SOLDIERS], &bat]),
        for_bullets: scenery::joined([&bodies[FOR_BULLETS], &bat]),
        levels: bodies.into_iter().map(|body| vec![body, bat.clone()]).collect(),
        looks: vec![look("Sahur", &folder.join("triple_t.png"))?, look("Bat", &folder.join("triple_t_bat.png"))?],
    };
    let object = NewObject::new(&store, NAME, source)?;
    let places = places(&store)?;
    let mut level = Level::open(&store, LEVEL)?;
    level.add(&object, &places)?;
    let output = Writer::new(&store, "statue");
    object.save(&output, LEVEL)?;
    level.save(&output)?;
    println!("{} statues, {HEIGHT} m tall: {:?}", places.len(), scenery::summary(&object));
    Ok(())
}

fn look(name: &str, picture: &Path) -> Result<Look> {
    let mut colour: RgbaImage = image::open(picture).map_err(|e| Error::new(e.to_string()))?.into_rgba8();
    // alpha holds how smooth the surface is
    colour.pixels_mut().for_each(|p| p.0[3] = SMOOTHNESS);
    Ok(Look { name: name.to_owned(), kind: Surface::Solid, colour, normal: None, shine: None, glow: None })
}

/// One beside each base, on the side of the nearest objective and looking
/// back at the base, and one beside each objective.
fn places(store: &Store) -> Result<Vec<Place>> {
    let (mut bases, mut objectives) = (Vec::new(), Vec::new());
    for name in LAYERS {
        let path = format!("season01/game/levels/mp_ridge/{name}");
        let file = store.find(&path, kinds::EBX).ok_or_else(|| Error::new(format!("the game has no {path}")))?;
        let layer = Draft::parse(&store.read(&store.index.entries[file])?)?;
        for object in 0..layer.len() {
            let Ok(blueprint) = layer.field(object, "Blueprint") else { continue };
            let used = layer.imported(blueprint).and_then(|(file, _)| store.by_guid(&file, kinds::EBX));
            let Some(used) = used else { continue };
            let at = layer.transform(layer.field(object, "BlueprintTransform")?)?.1;
            match store.index.entries[used].name() {
                BASE => bases.push(at),
                OBJECTIVE => objectives.push(at),
                _ => {}
            }
        }
    }
    let beside = |middle: Vec3, toward: Vec3| {
        let way = Vec3::new(toward.x - middle.x, 0.0, toward.z - middle.z).normalize_or(Vec3::Z);
        // he looks along his own z axis
        let back = -way;
        Place { turn: Mat3::from_cols(Vec3::Y.cross(back), Vec3::Y, back), at: middle + way * FROM_MIDDLE - Vec3::Y * SUNK }
    };
    let mut out = Vec::new();
    for base in bases {
        let near = objectives.iter().min_by(|a, b| a.distance(base).total_cmp(&b.distance(base)));
        out.push(beside(base, *near.ok_or_else(|| Error::new("the map has no objectives"))?));
    }
    out.extend(objectives.iter().map(|&objective| beside(objective, objective + Vec3::X)));
    Ok(out)
}
