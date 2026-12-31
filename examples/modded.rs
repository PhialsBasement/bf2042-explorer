//! Save files the way the game sees them with overlays on, and check that
//! everything the overlay replaced can be read: modded OUT KIND PATH...
use bf2042_explorer::archive::{Archive, Toc, MODS};
use bf2042_explorer::{export, game, kinds, mesh::Mesh, texture::Texture, Error, Result};
use rayon::prelude::*;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [out, kind, paths @ ..] = args.as_slice() else { return Err(Error::new("usage: modded OUT KIND PATH...")) };
    std::fs::create_dir_all(out)?;
    let root = game::find()?;
    let modded = Archive::open(&root)?.with_mods();
    let changed: Vec<_> = modded.tables().into_iter().filter(|t| t.starts_with(root.join(MODS))).collect();
    let mut chunks = std::collections::HashMap::new();
    let mut places = Vec::new();
    // each replaced file's place, and the size its bundle records
    let mut recorded = Vec::new();
    let mut files = std::collections::HashMap::new();
    for path in &changed {
        let table = Toc::open(path)?;
        for (guid, place) in table.chunks()? {
            chunks.insert(guid, place);
            places.push(place);
        }
        for row in &table.bundles {
            let bundle = table.bundle(&modded, row)?;
            for chunk in &bundle.chunks {
                places.push(chunk.place);
                recorded.push((chunk.place, chunk.size));
                if chunk.start == 0 {
                    chunks.entry(chunk.guid).or_insert(chunk.place);
                }
            }
            for item in bundle.items {
                places.push(item.place);
                recorded.push((item.place, item.size));
                files.insert((kinds::name(item.resource), item.name), item.place);
            }
        }
    }
    places.sort();
    places.dedup();
    let is_ours = |cas: u32| !root.join(modded.cas_inside(cas).unwrap_or_default()).exists();
    recorded.retain(|(place, _)| is_ours(place.cas));
    let wrong = recorded.par_iter().filter(|(place, size)| modded.read(*place).map_or(true, |d| d.len() != *size as usize)).count();
    println!("{} sizes on record, {wrong} wrong", recorded.len());
    let ours: Vec<_> = places.iter().filter(|p| is_ours(p.cas)).collect();
    let bad = ours.par_iter().filter(|p| modded.read(***p).is_err()).count();
    println!("{} changed tables; {} places in the new archive, {bad} unreadable", changed.len(), ours.len());
    for path in paths {
        let place = files.get(&(kind.clone(), path.clone())).ok_or_else(|| Error::new(format!("no changed table has {kind} {path}")))?;
        let raw = modded.read(*place)?;
        let name = path.rsplit('/').next().unwrap_or(path);
        let missing = || Error::new(format!("{name} is in no changed table"));
        if kind == kinds::MESH {
            let mesh = Mesh::parse(&raw)?;
            let data = modded.read(*chunks.get(&mesh.lods[0].chunk).ok_or_else(missing)?)?;
            std::fs::write(format!("{out}/{name}.glb"), export::glb(name, &mesh.lods[0].shapes_in(&data)?)?)?;
        } else {
            let texture = Texture::parse(&raw)?;
            let data = modded.read(*chunks.get(&texture.chunk).ok_or_else(missing)?)?;
            texture.picture(&data, 0)?.save(format!("{out}/{name}.png")).map_err(|e| Error::new(e.to_string()))?;
        }
    }
    Ok(())
}
