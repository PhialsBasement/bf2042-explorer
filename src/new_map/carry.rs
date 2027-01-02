//! The files that come with a new map.
use std::collections::{HashMap, HashSet};

use rayon::prelude::*;

use super::level::{Worlds, GAMEPLAY};
use super::plan::Mode;
use super::{Files, FOLDER, LIKE, POINTER_SIZE};
use crate::archive::Guid;
use crate::assemble::files_behind;
use crate::bundle_list::Wanted;
use crate::ebx_write::Draft;
use crate::common::{self, Key};
use crate::{bytes, Error, Result};

/// What the game compiled for each world of a map, by how the names of the
/// files end that follow the world's own.
const TABLES: [&str; 9] = [
    SHADER_TABLE, "/enlighten/shaderdatabase_win32", "/materialgrid_win32", MATERIALS,
    "_win32_antstate", REGISTRY, UNLOCKS, "_worldgiconfigurationasset_win32", "_templatedescriptorregistry",
];
const SHADER_TABLE: &str = "/shaderdb";
const UPDATES: &str = "updatepassgraph";
/// Only the level has scenery.
pub const COLLISION: &str = "/staticmodelgroup.physics";
/// What the server and the players' games keep the same.
pub const REGISTRY: &str = "_networkregistry_win32";
const UNLOCKS: &str = "_unlocks_win32";
const MATERIALS: &str = "/meshvariationdb_win32";
const SHADERS: &str = "_win32_shaderstate";
const SHADER_BLOCKS: &str = "shaderblockdepot_";
/// Compiled code that only goes by a number or an id. The level's shader table
/// has all of it, and the game crashes when one is not there.
const COMPILED: [&str; 2] = ["shaders/bytecode/", "expressionshader/"];
const ANIMATIONS: &str = "animations/antanimations/";
/// Where a registry and a list of unlocks have their rows.
const ROWS_AT: usize = 32;
const MATERIALS_ROW_SIZE: usize = 32;
const MESH_AT: usize = 8;

/// The worlds of a map by the names of their bundles, the level first.
fn worlds(mode: Mode) -> [&'static str; 3] {
    [LIKE, GAMEPLAY, mode.file()]
}

/// All that the map carries: what every map loads for a match, the compiled
/// tables, and what any of that or the map's own files name. All of it is
/// loaded together by a map of the game's, so it is known to work together.
///
/// `new` is the data files that are made for this map. Beside what it carries,
/// this tells which files of the stock match are left out.
pub fn wanted<'a>(files: &Files, mode: Mode, new: impl Iterator<Item = &'a [u8]>, rules: &str) -> Result<(Wanted, HashSet<Guid>)> {
    let common = common::collect(files.store, rules)?;
    let main = common::collect_one(files.store, LIKE, rules)?;
    let streamed = common.streamed.into_iter().map(|(id, _)| id);
    let bundles = worlds(mode).map(str::to_owned).into();
    let mut out = Wanted { files: common.files.into_keys().collect(), chunks: common.chunks.into_keys().chain(streamed).collect(), bundles };
    out.files.extend(main.files.keys().filter(|(_, name)| is_table(name, mode)).cloned());

    let mut kinds: HashMap<&str, Vec<Option<u32>>> = HashMap::new();
    for (kind, name) in main.files.keys() {
        kinds.entry(name).or_default().push(*kind);
    }
    let ids = ids(files, &main)?;
    let looks = looks(files, mode)?;
    let textures = main.files.keys().filter(|(kind, _)| crate::kinds::name(*kind) == crate::kinds::TEXTURE);
    let hashes: HashMap<u32, &str> = textures.map(|(_, name)| (bytes::name_hash(name), name.as_str())).collect();
    let mut named: HashSet<&str> = new.flat_map(|data| names(data, &ids)).collect();
    let mut waiting: Vec<Key> = out.files.iter().filter(|key| names_others(key, mode)).cloned().collect();
    loop {
        let found = waiting.par_iter().map(|key| {
            let looks = looks.get(&key.1).into_iter().flatten().filter_map(|id| ids.get(id).copied());
            let data = read(files, key)?;
            let hashed = if key.0.is_some() { hashed_names(&data, &hashes) } else { HashSet::new() };
            Ok(names(&data, &ids).into_iter().chain(looks).chain(hashed).collect::<Vec<_>>())
        }).collect::<Result<Vec<_>>>()?;
        named.extend(found.into_iter().flatten());
        let new: Vec<Key> = named.drain().filter(|name| !out.files.contains(&(None, (*name).to_owned())))
            .flat_map(|name| kinds[name].iter().map(|kind| (*kind, name.to_owned())))
            .collect();
        if new.is_empty() {
            break;
        }
        waiting = new.iter().filter(|key| names_others(key, mode)).cloned().collect();
        out.files.extend(new);
    }
    // such as a sound's recording, or the finer parts of a mesh
    let chunks: HashSet<Guid> = main.chunks.keys().copied().chain(main.streamed.iter().map(|(id, _)| *id)).collect();
    let used = out.files.par_iter().map(|key| {
        let data = read(files, key)?;
        Ok(data.array_windows().filter(|id| chunks.contains(*id)).copied().collect::<Vec<Guid>>())
    });
    out.chunks.extend(used.collect::<Result<Vec<_>>>()?.into_iter().flatten());
    if let Some((_, name)) = out.files.iter().find(|key| !main.files.contains_key(*key)) {
        return Err(Error::new(format!("{name} is not loaded for a match")));
    }
    let left_out = main.files.keys().filter(|key| key.0.is_none() && !out.files.contains(*key));
    let left_out = left_out.filter_map(|(_, name)| files.store.index.entries[files.store.find(name, crate::kinds::EBX)?].guid).collect();
    Ok((out, left_out))
}

/// Whether what a file names has to be there. The lists only keep what is
/// carried anyway, and the map has worlds of its own.
fn names_others((kind, name): &Key, mode: Mode) -> bool {
    if kind.is_some() {
        return is_compiled(name) || name.ends_with(SHADER_TABLE);
    }
    let is_own = worlds(mode).iter().any(|world| *name == format!("{FOLDER}/{world}"));
    !is_own && ![REGISTRY, UNLOCKS, MATERIALS].iter().any(|end| name.ends_with(end))
}

fn read(files: &Files, (kind, name): &Key) -> Result<Vec<u8>> {
    let file = files.store.find(name, &crate::kinds::name(*kind)).ok_or_else(|| Error::new(format!("the game has no {name}")))?;
    files.store.read(&files.store.index.entries[file])
}

/// The loaded files by the ids that others name them by: that of the file, or
/// that of its first object, as for types and textures.
fn ids<'a>(files: &Files, main: &'a common::Common) -> Result<HashMap<Guid, &'a str>> {
    let data: Vec<&Key> = main.files.keys().filter(|(kind, _)| kind.is_none()).collect();
    let of = |key: &&'a Key| {
        let file = Draft::parse(&read(files, key)?)?;
        Ok([Some(file.guid()), file.object_guid(0)].map(|id| id.map(|id| (id, key.1.as_str()))))
    };
    let all = data.par_iter().map(of).collect::<Result<Vec<_>>>()?;
    Ok(all.into_iter().flatten().flatten().collect())
}

/// The files that each mesh's materials need, by the mesh's path.
fn looks(files: &Files, mode: Mode) -> Result<HashMap<String, HashSet<Guid>>> {
    let mut out: HashMap<String, HashSet<Guid>> = HashMap::new();
    for world in worlds(mode) {
        let materials = files.open(&format!("{FOLDER}/{world}{MATERIALS}"))?;
        let (start, count) = materials.list(materials.field(0, "Entries")?)?;
        for row in (0..count).map(|row| start + MATERIALS_ROW_SIZE * row) {
            let Some(mesh) = materials.imported(row + MESH_AT).and_then(|(mesh, _)| files.path(&mesh)) else { continue };
            out.entry(mesh.to_owned()).or_default().extend(files_behind(&materials, row, MATERIALS_ROW_SIZE)?);
        }
    }
    Ok(out)
}

/// The files that some data names. Ids can be anywhere in it.
fn names<'a>(data: &[u8], ids: &HashMap<Guid, &'a str>) -> HashSet<&'a str> {
    data.array_windows().filter_map(|id: &Guid| ids.get(id).copied()).collect()
}

/// The textures that compiled shaders name by the hash of their path, as they
/// are the same for all who use the shader. Hashes can start at any
/// byte.
fn hashed_names<'a>(data: &[u8], hashes: &HashMap<u32, &'a str>) -> HashSet<&'a str> {
    data.array_windows().filter_map(|hash| hashes.get(&u32::from_le_bytes(*hash)).copied()).collect()
}

fn is_compiled(name: &str) -> bool {
    name.starts_with(SHADER_BLOCKS) || COMPILED.iter().any(|folder| name.starts_with(folder))
}

fn is_table(name: &str, mode: Mode) -> bool {
    if is_compiled(name) {
        return true;
    }
    let own = name.strip_prefix(ANIMATIONS).unwrap_or(name);
    let Some(inside) = own.strip_prefix(&format!("{FOLDER}/")) else { return false };
    worlds(mode).iter().any(|world| {
        let Some(end) = inside.strip_prefix(world) else { return false };
        let is_level = *world == LIKE;
        end.is_empty() || TABLES.contains(&end) || (is_level && (end == COLLISION || end.starts_with(SHADERS) || end.ends_with(UPDATES)))
    })
}

/// Drop the materials of meshes that are left out. What the game has loaded
/// before any map, such as most shaders, stays.
pub fn trim_materials(materials: &mut Draft, left_out: &HashSet<Guid>) -> Result<()> {
    let is_there = |file: &Guid| !left_out.contains(file);
    let entries = materials.field(0, "Entries")?;
    materials.keep_rows(entries, MATERIALS_ROW_SIZE, &|file, row| file.imported(row + MESH_AT).is_some_and(|(mesh, _)| is_there(&mesh)))?;
    materials.forget_files(&is_there)
}

/// The lists of each world, with rows for what this map has. The level's
/// materials are not among them, as its scenery adds to those.
pub fn lists(files: &Files, mode: Mode, own: &Worlds, left_out: &HashSet<Guid>) -> Result<Vec<(String, Vec<u8>)>> {
    let mut out = Vec::new();
    for world in worlds(mode) {
        for end in [REGISTRY, UNLOCKS] {
            let path = format!("{FOLDER}/{world}{end}");
            if files.store.find(&path, crate::kinds::EBX).is_some() {
                let added: &[_] = match end {
                    REGISTRY if world == LIKE => &own.areas,
                    REGISTRY if world == mode.file() => &own.front,
                    UNLOCKS if world == LIKE => &own.unlocks,
                    _ => &[],
                };
                let list = trim(files, &path, own, left_out, added)?;
                out.push((path, list));
            }
        }
        if world != LIKE {
            let path = format!("{FOLDER}/{world}{MATERIALS}");
            let mut materials = files.open(&path)?;
            trim_materials(&mut materials, left_out)?;
            out.push((path, materials.to_bytes()));
        }
    }
    Ok(out)
}

/// Keep the rows for objects that are there, where they are now, and add those
/// for new ones.
fn trim(files: &Files, path: &str, own: &Worlds, left_out: &HashSet<Guid>, added: &[(Guid, Guid)]) -> Result<Vec<u8>> {
    let mut file = files.open(path)?;
    let field = file.at(0)? + ROWS_AT;
    let ids = own.all.iter().map(|world| Ok(Draft::parse(&world.file)?.guid())).collect::<Result<HashSet<_>>>()?;
    let is_there = |object: &(Guid, Guid)| own.moved.contains_key(object) || !(left_out.contains(&object.0) || ids.contains(&object.0));
    file.keep_rows(field, POINTER_SIZE, &|file, row| file.imported(row).is_some_and(|object| is_there(&object)))?;
    let (start, count) = file.list(field)?;
    for row in (0..count).map(|row| start + POINTER_SIZE * row) {
        if let Some((id, object)) = file.imported(row).and_then(|object| own.moved.get(&object)) {
            file.import(row, *id, *object)?;
        }
    }
    file.forget_files(&|id| !left_out.contains(id))?;
    for (id, object) in added {
        let row = file.grow(field, 1, POINTER_SIZE)?;
        file.import(row, *id, *object)?;
    }
    Ok(file.to_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hash_is_found_wherever_it_starts() {
        let path = "common/textures/wall";
        let hashes = HashMap::from([(bytes::name_hash(path), path)]);
        for bytes_before in 0..4 {
            let data = [vec![0xee; bytes_before], bytes::name_hash(path).to_le_bytes().to_vec(), vec![0xee; 5]].concat();
            assert_eq!(hashed_names(&data, &hashes), HashSet::from([path]), "{bytes_before} bytes before it");
        }
    }
}
