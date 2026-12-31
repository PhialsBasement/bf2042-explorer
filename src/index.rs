//! One row for every file in the game, saved so that starting is instant.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::archive::{Archive, Guid, Location, Toc};
use crate::types::Types;
use crate::{bytes, ebx::Ebx, initfs, kinds, Result};

const VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Source {
    Packed(Location),
    /// Which file of initfs this is.
    Startup(u32),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub path: String,
    pub kind: u16,
    /// The type of an EBX file's main object.
    pub class: u16,
    /// Unpacked bytes; some chunks do not record theirs.
    pub size: Option<u32>,
    pub guid: Option<Guid>,
    pub source: Source,
}

impl Entry {
    pub fn name(&self) -> &str {
        self.path.rsplit_once('/').map_or(&self.path, |(_, name)| name)
    }

    pub fn folder(&self) -> &str {
        self.path.rsplit_once('/').map_or("", |(folder, _)| folder)
    }
}

#[derive(Default, Serialize, Deserialize)]
pub struct Index {
    stamp: String,
    /// Names that entries refer to by number.
    pub kinds: Vec<String>,
    pub classes: Vec<String>,
    pub entries: Vec<Entry>,
    pub failed_bundles: u32,
    pub unread_ebx: u32,
}

/// Numbers a small set of names in the order they appear.
#[derive(Default)]
struct Numbers {
    names: Vec<String>,
    known: HashMap<String, u16>,
}

impl Numbers {
    fn of(&mut self, name: String) -> u16 {
        if let Some(&number) = self.known.get(&name) {
            return number;
        }
        let number = self.names.len() as u16;
        self.names.push(name.clone());
        self.known.insert(name, number);
        number
    }
}

type Files = HashMap<(Option<u32>, String), (u32, Location)>;
type Chunks = HashMap<Guid, (Option<u32>, Location)>;

struct Scan {
    files: Files,
    chunks: Chunks,
    failed: u32,
}

fn scan(archive: &Archive, path: &Path) -> Result<Scan> {
    let toc = Toc::open(path)?;
    let mut out = Scan { files: Files::new(), chunks: Chunks::new(), failed: 0 };
    for (guid, place) in toc.chunks()? {
        out.chunks.insert(guid, (None, place));
    }
    for row in &toc.bundles {
        let Ok(bundle) = toc.bundle(archive, row) else {
            out.failed += 1;
            continue;
        };
        for item in bundle.items {
            out.files.entry((item.resource, item.name)).or_insert((item.size, item.place));
        }
        // a bundle may hold only the tail of a chunk
        for chunk in bundle.chunks.into_iter().filter(|c| c.start == 0) {
            out.chunks.entry(chunk.guid).or_insert((Some(chunk.size), chunk.place));
        }
    }
    Ok(out)
}

fn describe(archive: &Archive, place: Location) -> Option<(Guid, Guid)> {
    let ebx = Ebx::parse(&archive.read(place).ok()?).ok()?;
    Some((ebx.guid, ebx.main_kind()?))
}

/// Changes whenever the game or the key does.
fn stamp(archive: &Archive, key: &Path) -> String {
    let facts = |path: PathBuf| {
        let found = std::fs::metadata(path).ok()?;
        Some((found.len(), found.modified().ok()?))
    };
    format!(
        "{VERSION} {:?} {:?} {:?} {:?}",
        archive.root,
        facts(archive.root.join("Data/layout.toc")),
        facts(archive.root.join("Patch/layout.toc")),
        (facts(key.to_owned()), facts(archive.root.join(initfs::KEY_FROM_GAME)))
    )
}

impl Index {
    /// The saved index if it still matches the game.
    pub fn load(file: &Path, archive: &Archive, key: &Path) -> Option<Index> {
        let index: Index = postcard::from_bytes(&std::fs::read(file).ok()?).ok()?;
        (index.stamp == stamp(archive, key)).then_some(index)
    }

    /// Written beside the old one first, so a crash never leaves half.
    pub fn save(&self, file: &Path) -> Result<()> {
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let draft = file.with_extension("new");
        let data = postcard::to_stdvec(self).map_err(|e| crate::Error::new(e.to_string()))?;
        std::fs::write(&draft, data)?;
        std::fs::rename(draft, file)?;
        Ok(())
    }

    pub fn build(
        archive: &Archive,
        key: &Path,
        startup: &[(String, Vec<u8>)],
        report: &(dyn Fn(String) + Sync),
    ) -> Result<Index> {
        let tables = archive.tables();
        let done = Mutex::new(0);
        let scans = tables
            .par_iter()
            .map(|path| {
                let found = scan(archive, path);
                let mut done = done.lock().unwrap_or_else(|e| e.into_inner());
                *done += 1;
                report(format!("Reading archives: {done} of {}", tables.len()));
                found
            })
            .collect::<Result<Vec<_>>>()?;
        let mut all = Scan { files: Files::new(), chunks: Chunks::new(), failed: 0 };
        for scan in scans {
            all.failed += scan.failed;
            for (key, value) in scan.files {
                all.files.entry(key).or_insert(value);
            }
            for (guid, value) in scan.chunks {
                all.chunks.entry(guid).or_insert(value);
            }
        }
        report("Reading types".to_owned());
        let mut index = assemble(archive, all, startup);
        index.stamp = stamp(archive, key);
        Ok(index)
    }
}

fn assemble(archive: &Archive, all: Scan, startup: &[(String, Vec<u8>)]) -> Index {
    let (mut kind_names, mut class_names) = (Numbers::default(), Numbers::default());
    let no_class = class_names.of(String::new());
    let mut files: Vec<_> = all.files.into_iter().collect();
    // reading in disk order keeps the drive from jumping about
    files.sort_by_key(|(_, (_, place))| *place);
    let facts: Vec<_> = files
        .par_iter()
        .map(|((resource, _), (_, place))| match resource {
            None => describe(archive, *place),
            Some(_) => None,
        })
        .collect();
    let mut index = Index { failed_bundles: all.failed, ..Index::default() };
    for (((resource, path), (size, place)), fact) in files.into_iter().zip(facts) {
        if resource.is_none() && fact.is_none() {
            index.unread_ebx += 1;
        }
        let class = fact.map(|(_, kind)| {
            let known = Types::get().by_guid(&kind);
            known.map_or_else(|| bytes::hex(&kind), |t| t.name.clone())
        });
        index.entries.push(Entry {
            path,
            kind: kind_names.of(kinds::name(resource)),
            class: class.map_or(no_class, |name| class_names.of(name)),
            size: Some(size),
            guid: fact.map(|(guid, _)| guid),
            source: Source::Packed(place),
        });
    }
    let kind = kind_names.of(kinds::CHUNK.to_owned());
    index.entries.extend(all.chunks.into_iter().map(|(guid, (size, place))| {
        let name = bytes::hex(&guid);
        let path = format!("chunks/{}/{name}", &name[..2]);
        Entry { path, kind, class: no_class, size, guid: Some(guid), source: Source::Packed(place) }
    }));
    let kind = kind_names.of(kinds::STARTUP.to_owned());
    index.entries.extend(startup.iter().enumerate().map(|(i, (name, data))| Entry {
        path: format!("initfs/{}", name.to_lowercase()),
        kind,
        class: no_class,
        size: Some(data.len() as u32),
        guid: None,
        source: Source::Startup(i as u32),
    }));
    index.entries.par_sort_by(|a, b| {
        (a.folder(), a.name(), a.kind).cmp(&(b.folder(), b.name(), b.kind))
    });
    index.kinds = kind_names.names;
    index.classes = class_names.names;
    index
}

/// The startup files, once their key is known.
pub fn read_startup(archive: &Archive, key: &Path) -> Result<Vec<(String, Vec<u8>)>> {
    match initfs::load_key(key) {
        Some(key) => initfs::parse(&initfs_of(archive)?, &key),
        None => Ok(Vec::new()),
    }
}

fn initfs_of(archive: &Archive) -> Result<Vec<u8>> {
    Ok(std::fs::read(archive.root.join("Data/initfs_Win32"))?)
}

/// Make sure the saved key fits this copy of the game, or look for one that
/// does: in the file dinput8.dll leaves, then in the game's programs. The
/// one EA ships is itself encrypted, so there it is only found in the first.
pub fn find_key(archive: &Archive, saved: &Path) -> Result<bool> {
    let initfs = initfs_of(archive)?;
    if initfs::load_key(saved).is_some_and(|key| initfs::parse(&initfs, &key).is_ok()) {
        return Ok(true);
    }
    if let Some(key) = initfs::load_key(&archive.root.join(initfs::KEY_FROM_GAME)) {
        if initfs::parse(&initfs, &key).is_ok() {
            initfs::save_key(saved, &key)?;
            return Ok(true);
        }
    }
    for path in std::fs::read_dir(&archive.root)?.flatten().map(|row| row.path()) {
        let name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        if !name.starts_with("bf2042") || !name.ends_with(".exe") {
            continue;
        }
        if let Some(key) = initfs::find_key(&std::fs::read(&path)?, &initfs)? {
            initfs::save_key(saved, &key)?;
            return Ok(true);
        }
    }
    Ok(false)
}
