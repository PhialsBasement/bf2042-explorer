//! The open game: its index, folder tree, search and file contents.
use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;

use rayon::prelude::*;

use crate::archive::{Archive, Guid};
use crate::index::{self, Entry, Index, Source};
use crate::{game, kinds, Error, Result};

/// Weapon and character parts have thousands of folders at the top level.
const PARTS_PREFIXES: [&str; 2] = ["cd_", "md_"];
pub const PARTS_FOLDER: &str = "(bundle parts)";
/// Shorter hex words are more likely to be part of a name.
const ID_LENGTH: usize = 8;

pub struct Folder {
    pub path: String,
    pub children: Vec<usize>,
    pub files: Range<usize>,
}

impl Folder {
    pub fn name(&self) -> &str {
        self.path.rsplit_once('/').map_or(&self.path, |(_, name)| name)
    }
}

pub struct Store {
    pub archive: Archive,
    pub index: Index,
    /// Number 0 is the top.
    pub folders: Vec<Folder>,
    folder_numbers: HashMap<String, usize>,
    startup: Vec<(String, Vec<u8>)>,
    by_guid: HashMap<(u16, Guid), usize>,
}

impl Store {
    pub fn open(report: &(dyn Fn(String) + Sync)) -> Result<Store> {
        let root = game::find()?;
        Store::open_at(&root, &game::cache().join("index"), report)
    }

    pub fn open_at(root: &Path, saved: &Path, report: &(dyn Fn(String) + Sync)) -> Result<Store> {
        let archive = Archive::open(root)?;
        let key = saved.with_file_name("initfs.key");
        let old = Index::load(saved, &archive, &key);
        if old.is_none() {
            report("Looking for the startup files' key".to_owned());
            // without it only the startup files stay closed
            match index::find_key(&archive, &key) {
                Ok(true) => {}
                Ok(false) => report("No key for the startup files yet; play once with BF2042_MODS=1".to_owned()),
                Err(error) => report(format!("Startup files: {error}")),
            }
        }
        let startup = index::read_startup(&archive, &key).unwrap_or_else(|error| {
            report(format!("Startup files: {error}"));
            Vec::new()
        });
        let index = match old {
            Some(index) => index,
            None => {
                let index = Index::build(&archive, &key, &startup, report)?;
                index.save(saved)?;
                index
            }
        };
        Ok(Store::new(archive, index, startup))
    }

    fn new(archive: Archive, index: Index, startup: Vec<(String, Vec<u8>)>) -> Store {
        let by_guid = index
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, entry)| Some(((entry.kind, entry.guid?), i)))
            .collect();
        let mut store = Store {
            archive,
            index,
            folders: vec![Folder { path: String::new(), children: Vec::new(), files: 0..0 }],
            folder_numbers: HashMap::from([(String::new(), 0)]),
            startup,
            by_guid,
        };
        store.build_folders();
        store
    }

    /// Entries are sorted by folder, so each folder's files are one run.
    fn build_folders(&mut self) {
        let mut start = 0;
        while start < self.index.entries.len() {
            let path = self.index.entries[start].folder().to_owned();
            let run = self.index.entries[start..].iter().take_while(|e| e.folder() == path);
            let end = start + run.count();
            let number = self.folder(&path);
            self.folders[number].files = start..end;
            start = end;
        }
        let names: Vec<String> = self.folders.iter().map(|f| f.path.clone()).collect();
        for folder in &mut self.folders {
            folder.children.sort_by(|&a, &b| names[a].cmp(&names[b]));
        }
    }

    fn folder(&mut self, path: &str) -> usize {
        if let Some(&number) = self.folder_numbers.get(path) {
            return number;
        }
        let parent = match path.rsplit_once('/') {
            Some((parent, _)) => parent,
            None if PARTS_PREFIXES.iter().any(|p| path.starts_with(p)) => PARTS_FOLDER,
            None => "",
        };
        let parent = self.folder(parent);
        let number = self.folders.len();
        self.folders.push(Folder { path: path.to_owned(), children: Vec::new(), files: 0..0 });
        self.folders[parent].children.push(number);
        self.folder_numbers.insert(path.to_owned(), number);
        number
    }

    pub fn folder_number(&self, path: &str) -> Option<usize> {
        self.folder_numbers.get(path).copied()
    }

    /// Every file at any depth below a folder.
    pub fn files_under(&self, folder: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let mut waiting = vec![folder];
        while let Some(number) = waiting.pop() {
            out.extend(self.folders[number].files.clone());
            waiting.extend(&self.folders[number].children);
        }
        out.sort_unstable();
        out
    }

    pub fn kind(&self, entry: &Entry) -> &str {
        &self.index.kinds[entry.kind as usize]
    }

    pub fn class(&self, entry: &Entry) -> &str {
        &self.index.classes[entry.class as usize]
    }

    fn kind_number(&self, name: &str) -> Option<u16> {
        self.index.kinds.iter().position(|k| k == name).map(|i| i as u16)
    }

    /// Files whose path or type holds every word. Chunks have no names,
    /// so they only show when asked for by kind or by id.
    pub fn search(&self, text: &str, kind: Option<&str>) -> Vec<usize> {
        let text = text.to_lowercase();
        let words: Vec<&str> = text.split_whitespace().collect();
        let is_id = |w: &&str| w.len() >= ID_LENGTH && w.bytes().all(|b| b.is_ascii_hexdigit());
        let wanted = kind.map(|name| self.kind_number(name));
        let hidden = self.kind_number(kinds::CHUNK).filter(|_| !words.iter().any(is_id));
        let classes: Vec<String> = self.index.classes.iter().map(|c| c.to_lowercase()).collect();
        self.index
            .entries
            .par_iter()
            .enumerate()
            .filter(|(_, entry)| match wanted {
                Some(number) => Some(entry.kind) == number,
                None => Some(entry.kind) != hidden,
            })
            .filter(|(_, entry)| {
                let class = &classes[entry.class as usize];
                words.iter().all(|w| entry.path.contains(w) || class.contains(w))
            })
            .map(|(i, _)| i)
            .collect()
    }

    pub fn find(&self, path: &str, kind: &str) -> Option<usize> {
        let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
        let files = self.folders[self.folder_number(folder)?].files.clone();
        let kind = self.kind_number(kind)?;
        files.into_iter().find(|&i| {
            let entry = &self.index.entries[i];
            entry.kind == kind && entry.path == path
        })
    }

    pub fn by_guid(&self, guid: &Guid, kind: &str) -> Option<usize> {
        self.by_guid.get(&(self.kind_number(kind)?, *guid)).copied()
    }

    /// The path of an EBX file, from the id other files use for it.
    pub fn path_of(&self, guid: &Guid) -> Option<String> {
        self.by_guid(guid, kinds::EBX).map(|i| self.index.entries[i].path.clone())
    }

    pub fn read(&self, entry: &Entry) -> Result<Vec<u8>> {
        match &entry.source {
            Source::Packed(place) => self.archive.read(*place),
            Source::Startup(i) => self
                .startup
                .get(*i as usize)
                .map(|(_, data)| data.clone())
                .ok_or_else(|| Error::new("startup file is missing")),
        }
    }

    /// None when the chunk is not installed.
    pub fn chunk(&self, guid: &Guid) -> Result<Option<Vec<u8>>> {
        self.by_guid(guid, kinds::CHUNK)
            .map(|i| self.read(&self.index.entries[i]))
            .transpose()
    }
}
