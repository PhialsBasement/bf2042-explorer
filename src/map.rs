//! Make a map of its own: a table under a new name, that starts out with what
//! another map has.
//!
//! The game finds a level, its parts and its databases by path, so those are
//! moved to the new name. A name of the same length lets every path be
//! changed where it is. What the game finds by a hash of its name keeps it:
//! meshes, textures, and the files in `FOUND_BY_HASH`.
use std::collections::{HashMap, HashSet};

use sha1::{Digest, Sha1};

use crate::archive::{Guid, Item, Location};
use crate::archives::Stored;
use crate::bundle_list::Placed;
use crate::ebx_write::Draft;
use crate::{bytes, kinds, Error, Result};

/// Classes that the shader database and the variation databases list by a hash
/// of their names. A shader that isn't found there crashes the game when drawn.
const FOUND_BY_HASH: [&str; 2] = ["ShaderGraph", "ObjectVariation"];

/// The word in all of a map's paths, before and after.
#[derive(Clone, Debug)]
pub struct Rename {
    old: String,
    new: String,
    /// Names that stay as they are, wherever they are mentioned.
    kept: HashSet<String>,
}

impl Rename {
    /// `new` is spelled as it should be shown, such as `MP_Beach`.
    pub fn new(old: &str, new: &str) -> Result<Rename> {
        let is_plain = |c: char| c.is_ascii_alphanumeric() || c == '_';
        if old.len() != new.len() || !new.chars().all(is_plain) || old.eq_ignore_ascii_case(new) {
            return Err(Error::new(format!("a map made from {old} needs another name of {} letters, digits and _", old.len())));
        }
        Ok(Rename { old: old.to_ascii_lowercase(), new: new.to_owned(), kept: HashSet::new() })
    }

    /// Change every mention, in small letters where the old one was.
    pub fn apply(&self, data: &mut [u8]) -> usize {
        let old = self.old.as_bytes();
        let mut count = 0;
        let mut at = 0;
        while at + old.len() <= data.len() {
            if !data[at..at + old.len()].eq_ignore_ascii_case(old) || self.is_kept(data, at) {
                at += 1;
                continue;
            }
            let found = &mut data[at..at + old.len()];
            let is_small = found == old;
            found.copy_from_slice(self.new.as_bytes());
            if is_small {
                found.make_ascii_lowercase();
            }
            count += 1;
            at += old.len();
        }
        count
    }

    /// Whether the mention at `at` is part of a name that stays.
    fn is_kept(&self, data: &[u8], at: usize) -> bool {
        self.kept.iter().any(|name| {
            let before = name.find(&self.old).unwrap_or(0);
            let spelled = at.checked_sub(before).and_then(|start| data.get(start..start + name.len()));
            spelled.is_some_and(|spelled| spelled.eq_ignore_ascii_case(name.as_bytes()))
        })
    }

    /// Keep the names of a bundle's files that the game finds by their hash.
    pub fn keep_hashed(&mut self, items: &[Item], read: &dyn Fn(Location) -> Result<Vec<u8>>) -> Result<()> {
        let hashed = [kinds::MESH, kinds::TEXTURE].map(|kind| kinds::resource(kind).flatten());
        for item in items {
            if !self.owns(&item.name) || self.kept.contains(&item.name) {
                continue;
            }
            let is_hashed = if item.resource.is_some() { hashed.contains(&item.resource) } else { is_found_by_hash(&read(item.place)?) };
            if is_hashed {
                self.kept.insert(item.name.clone());
            }
        }
        Ok(())
    }

    pub fn text(&self, text: &str) -> String {
        let mut data = text.as_bytes().to_vec();
        self.apply(&mut data);
        // both words are plain letters, so this is still text
        String::from_utf8_lossy(&data).into_owned()
    }

    /// Whether a file is the map's own, and not shared with other maps.
    pub(crate) fn owns(&self, path: &str) -> bool {
        let folder = format!("levels/{}/", self.old);
        let shared_folder = format!("levels/mp/{}/", self.old);
        let is_effect = path.starts_with("common/");
        !is_effect && (path.contains(&folder) || path.contains(&shared_folder))
    }
}

/// Files that a new map has other than its stock map, by type and name. An EBX
/// file has no type. They go by the stock map's name, also inside.
pub type Changed = HashMap<(Option<u32>, String), Vec<u8>>;

/// A bundle of the new map.
pub struct Copied {
    pub name: String,
    pub content: Placed,
}

/// Copy a bundle to the new name. `read` gives a file, and `add` stores a
/// changed one.
pub fn copy_bundle(
    name: &str,
    mut content: Placed,
    rename: &Rename,
    changed: &Changed,
    read: &dyn Fn(Location) -> Result<Vec<u8>>,
    add: &mut dyn FnMut(&[u8]) -> Result<Stored>,
) -> Result<Copied> {
    let mut owners: HashMap<u32, u32> = HashMap::new();
    for number in 0..content.file_count() {
        let ((kind, path), place) = content.file(number)?;
        let is_renamed = rename.owns(&path) && !rename.kept.contains(&path);
        if is_renamed {
            content.rename_file(number, &rename.text(&path))?;
            owners.insert(bytes::name_hash(&path), bytes::name_hash(&rename.text(&path)));
        }
        let mentions_name = is_renamed && kind.is_none();
        let own = changed.get(&(kind, path));
        let mut data = match own {
            Some(data) => data.clone(),
            None if mentions_name => read(place)?,
            None => continue,
        };
        let is_edited = mentions_name && rename.apply(&mut data) > 0;
        if own.is_some() || is_edited {
            content.replace_file(number, add(&data)?);
        }
    }
    content.list.retag(&owners);
    Ok(Copied { name: rename.text(name), content })
}

fn is_found_by_hash(ebx: &[u8]) -> bool {
    let Ok(file) = Draft::parse(ebx) else { return false };
    file.kind(0).is_some_and(|kind| FOUND_BY_HASH.contains(&&*kind.name))
}

/// Copy EBX files that will be loaded beside the old ones. They get ids of
/// their own, also where they refer to each other.
pub fn copy_files(files: Vec<(String, Vec<u8>)>, rename: &Rename) -> Result<Vec<(String, Vec<u8>)>> {
    let mut ids: Vec<Guid> = Vec::new();
    for (_, data) in &files {
        let file = Draft::parse(data)?;
        ids.push(file.guid());
        ids.extend((0..file.len()).filter_map(|object| file.object_guid(object)));
    }
    let copy = |(name, mut data): (String, Vec<u8>)| {
        rename.apply(&mut data);
        for id in &ids {
            let sum = Sha1::digest([id.as_slice(), rename.new.as_bytes()].concat());
            let new: Guid = std::array::from_fn(|i| sum[i]);
            bytes::replace(&mut data, id, &new);
        }
        // a level's short name is its folder's, without what is in front
        let short = |name: &str| name.split_once('_').map(|(_, short)| [short.as_bytes(), &[0]].concat());
        if let (Some(old), Some(new)) = (short(&rename.old), short(&rename.new)) {
            let at = data.windows(old.len()).position(|w| w.eq_ignore_ascii_case(&old));
            if let Some(at) = at.filter(|at| *at > 0 && data[at - 1] == 0) {
                data[at..at + new.len()].copy_from_slice(&new);
            }
        }
        (rename.text(&name), data)
    };
    Ok(files.into_iter().map(copy).collect())
}
