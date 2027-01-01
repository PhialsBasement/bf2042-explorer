//! What every multiplayer map of the game carries: the game itself, as each
//! map has a copy of all that its players use.
use std::collections::{HashMap, HashSet};

use rayon::prelude::*;

use crate::archive::{Bundle, ChunkItem, Guid, Location, Toc};
use crate::bundle_list::{BundleList, Resource};
use crate::store::Store;
use crate::{Error, Result};

/// A file's type and name. An EBX file has no type.
pub type Key = (Option<u32>, String);

/// The bundle beside a map's main one that holds what all its modes share.
const SHARED: &str = "gameplay";
/// Bundles that a normal match never loads. They have files that the released
/// game cannot read, such as its makers' tests.
const NEVER: [&str; 5] = ["autotest", "modbuilder", "tools", "marketing", "zonestreamer"];

pub struct Shared {
    pub place: Location,
    pub size: u32,
    pub resource: Option<Resource>,
}

#[derive(Default)]
pub struct Common {
    pub files: HashMap<Key, Shared>,
    pub chunks: HashMap<Guid, ChunkItem>,
    /// Where to find chunks that no bundle has.
    pub streamed: Vec<(Guid, Location)>,
    pub maps: usize,
}

/// Read all maps, and keep what every one of them loads for a match by some
/// rules. `rules` is the path of the file that has them.
pub fn collect(store: &Store, rules: &str) -> Result<Common> {
    let is_map = |path: &std::path::PathBuf| path.file_stem().is_some_and(|name| name.to_string_lossy().starts_with("mp_"));
    let tables: Vec<_> = store.archive.tables().into_iter().filter(is_map).collect();
    let maps = tables.par_iter().map(|path| one(store, path, rules)).collect::<Result<Vec<_>>>()?;
    let mut maps = maps.into_iter().flatten();
    let mut common = maps.next().ok_or_else(|| Error::new(format!("no map is played by {rules}")))?;
    for map in maps {
        common.files.retain(|key, _| map.files.contains_key(key));
        common.chunks.retain(|guid, _| map.chunks.contains_key(guid));
        let streamed: HashSet<Guid> = map.streamed.iter().map(|(guid, _)| *guid).collect();
        common.streamed.retain(|(guid, _)| streamed.contains(guid));
        common.maps += 1;
    }
    Ok(common)
}

/// What one map loads for a match, by the name of its table.
pub fn collect_one(store: &Store, map: &str, rules: &str) -> Result<Common> {
    let path = store.archive.tables().into_iter().find(|path| path.file_stem().is_some_and(|name| name.eq_ignore_ascii_case(map)));
    let path = path.ok_or_else(|| Error::new(format!("the game has no map {map}")))?;
    one(store, &path, rules)?.ok_or_else(|| Error::new(format!("{map} is not played by {rules}")))
}

/// Whether a match by these rules loads a bundle of a map.
fn is_loaded(map: &str, bundle: &str, content: &Bundle, rules: &str) -> bool {
    let name = bundle.rsplit('/').next().unwrap_or(bundle);
    if NEVER.iter().any(|start| name.starts_with(start)) {
        return false;
    }
    name.eq_ignore_ascii_case(map) || name == SHARED || content.items.iter().any(|item| item.name == rules)
}

fn one(store: &Store, path: &std::path::Path, rules: &str) -> Result<Option<Common>> {
    let table = Toc::open(path)?;
    let map = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let mut out = Common { streamed: table.chunks()?, maps: 1, ..Common::default() };
    for row in &table.bundles {
        let bundle = table.bundle(&store.archive, row)?;
        if !is_loaded(&map, &row.name, &bundle, rules) {
            continue;
        }
        let (list, _, _) = table.bundle_parts(&store.archive, row)?;
        let list = BundleList::parse(&list)?;
        let resources = list.resources().copied().collect::<Vec<_>>();
        let first = bundle.items.iter().take_while(|item| item.resource.is_none()).count();
        for (number, item) in bundle.items.into_iter().enumerate() {
            let resource = number.checked_sub(first).and_then(|number| resources.get(number).copied());
            out.files.entry((item.resource, item.name)).or_insert(Shared { place: item.place, size: item.size, resource });
        }
        for chunk in bundle.chunks {
            out.chunks.entry(chunk.guid).or_insert(chunk);
        }
    }
    Ok(out.files.contains_key(&(None, rules.to_owned())).then_some(out))
}
