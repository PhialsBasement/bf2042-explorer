//! Take every data file of the game apart, put it together again, and see
//! that it says the same. Takes about two minutes.
use std::collections::BTreeMap;

use bf2042_explorer::{assemble::{says, Assembly, Pick}, ebx_new::NewFile, ebx_write::Draft, kinds, store::Store, Result};
use rayon::prelude::*;

const SAME: &str = "same";
const SHOWN: usize = 20;

fn check(raw: &[u8]) -> Result<String> {
    let from = Draft::parse(raw)?;
    let picks: Vec<Pick> = (0..from.len()).map(|object| Pick { from: &from, object, guid: from.object_guid(object) }).collect();
    let mut file = NewFile::new(from.guid());
    Assembly::default().add_all(&mut file, 0, &picks)?;
    let new = Draft::parse(&file.to_bytes()?)?;
    if new.len() != from.len() || new.type_count() != from.type_count() || new.types().count() != from.types().count() {
        return Ok("other objects or types".to_owned());
    }
    for object in 0..from.len() {
        if says(&new, object)? != says(&from, object)? {
            return Ok(format!("a {} says something else", from.kind(object).map_or("?", |kind| &kind.name)));
        }
    }
    Ok(SAME.to_owned())
}

fn main() -> Result<()> {
    let store = Store::open(&|_| {})?;
    let files: Vec<_> = store.index.entries.iter().filter(|entry| store.kind(entry) == kinds::EBX).collect();
    let results: Vec<(String, &str)> = files.par_iter().map(|entry| {
        let result = store.read(entry).and_then(|raw| check(&raw));
        (result.unwrap_or_else(|error| format!("error: {error}")), entry.path.as_str())
    }).collect();
    let mut counts: BTreeMap<String, (usize, &str)> = BTreeMap::new();
    for (result, path) in results {
        counts.entry(result).or_insert((0, path)).0 += 1;
    }
    let mut counts: Vec<_> = counts.into_iter().collect();
    counts.sort_by_key(|(_, (count, _))| std::cmp::Reverse(*count));
    for (result, (count, path)) in counts.iter().take(SHOWN) {
        println!("{count:7} {result}, such as {path}");
    }
    Ok(())
}
