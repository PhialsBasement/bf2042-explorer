//! The names of meshes and textures. The game finds them, and their chunks, by a
//! hash of 32 bits, so no two may have the same.
use std::collections::HashMap;

use crate::bytes::name_hash;
use crate::store::Store;
use crate::{kinds, Error, Result};

pub struct Names {
    known: HashMap<u32, String>,
}

fn is_hashed(kind: &str) -> bool {
    [kinds::MESH, kinds::TEXTURE].contains(&kind)
}

impl Names {
    /// Those that the game has.
    pub fn of(store: &Store) -> Names {
        let hashed = store.index.entries.iter().filter(|entry| is_hashed(store.kind(entry)));
        Names { known: hashed.map(|entry| (name_hash(&entry.path), entry.path.clone())).collect() }
    }

    /// Whether nothing has this name, or one that the game takes for it.
    pub fn is_free(&self, name: &str) -> bool {
        !self.known.contains_key(&name_hash(name))
    }

    /// Use a name for a new file of a type. It may be used again, as two worlds
    /// can have the same file.
    pub fn claim(&mut self, kind: u32, name: &str) -> Result<()> {
        if !is_hashed(&kinds::name(Some(kind))) {
            return Ok(());
        }
        let known = self.known.entry(name_hash(name)).or_insert_with(|| name.to_lowercase());
        if *known == name.to_lowercase() {
            return Ok(());
        }
        Err(Error::new(format!("the game cannot tell {name} from {known}; give it another name")))
    }
}
