//! Decode a large share of the real game and count what fails.
use bf2042_explorer::{ebx::Ebx, index::Entry, kinds, mesh::Mesh, sound, store::Store, texture::Texture, Error, Result};
use rayon::prelude::*;
use std::{collections::BTreeMap, time::Instant};

/// Check every nth file of each kind; 1 is all of them.
const STEPS: [(&str, usize); 4] = [(kinds::EBX, 1), (kinds::MESH, 1), (kinds::TEXTURE, 6), (kinds::SOUND, 8)];

fn check(store: &Store, kind: &str, entry: &Entry) -> Result<()> {
    match kind {
        kinds::EBX => {
            let text = Ebx::parse(&store.read(entry)?)?.to_text(&|_| None);
            if text.is_empty() { return Err(Error::new("no text")); }
        }
        kinds::TEXTURE => {
            let (texture, data) = Texture::load(store, &store.read(entry)?)?;
            for slice in 0..texture.slices { texture.picture(&data, slice)?; }
        }
        kinds::SOUND => {
            let (clips, missing) = sound::load(store, &entry.path)?;
            match clips.first() {
                Some(clip) => { sound::wav(clip)?; }
                None if missing > 0 => return Err(Error::new("not installed")),
                None => {}
            }
        }
        _ => {
            let mesh = Mesh::parse(&store.read(entry)?)?;
            let shapes = mesh.lods[0].shapes(store)?;
            let size = (0..3).map(|k| mesh.high[k] - mesh.low[k]).fold(0.0, f32::max);
            let slack = 0.02 + 0.02 * size;
            let outside = shapes.iter().flat_map(|s| &s.positions).any(|p| {
                (0..3).any(|k| p[k] < mesh.low[k] - slack || p[k] > mesh.high[k] + slack)
            });
            if outside { return Err(Error::new("vertex outside the stored box")); }
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let start = Instant::now();
    let store = Store::open(&|_| {})?;
    println!("opened {} files in {:.1}s; bundles failed {}, EBX unread {}", store.index.entries.len(),
        start.elapsed().as_secs_f32(), store.index.failed_bundles, store.index.unread_ebx);
    println!("top folders {}", store.folders[0].children.len());
    for (kind, step) in STEPS {
        let start = Instant::now();
        let picked: Vec<_> = store.index.entries.iter().filter(|e| store.kind(e) == kind).step_by(step).collect();
        let results: Vec<_> = picked.par_iter().map(|e| (e, check(&store, kind, e))).collect();
        let mut bad: BTreeMap<String, (usize, &str)> = BTreeMap::new();
        for (entry, result) in &results {
            if let Err(error) = result { bad.entry(error.to_string()).or_insert((0, &entry.path)).0 += 1; }
        }
        let failed: usize = bad.values().map(|b| b.0).sum();
        println!("{kind}: {} of {} ok in {:.1}s", picked.len() - failed, picked.len(), start.elapsed().as_secs_f32());
        for (error, (count, path)) in bad { println!("   {count} x {error}   e.g. {path}"); }
    }
    let start = Instant::now();
    let found = store.search("textureasset kilo", None).len();
    println!("search found {found} in {:.3}s", start.elapsed().as_secs_f32());
    Ok(())
}
