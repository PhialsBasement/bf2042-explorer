//! The game's image archives (IMG version 3), whose tables are scrambled with a key from its program.
use std::collections::HashMap;
use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};

use aes::cipher::{generic_array::GenericArray, BlockDecrypt, KeyInit};
use aes::Aes256;
use sha1::{Digest, Sha1};

use crate::error::{fail, Error, Result};

const KEY_BYTES: usize = 32;
const KEY_SHA1: [u8; 20] =
    [0xDE, 0xA3, 0x75, 0xEF, 0x1E, 0x6E, 0xF2, 0x22, 0x3A, 0x12, 0x21, 0xC2, 0xC5, 0x75, 0xC4, 0x7B, 0xF1, 0x7E, 0xFA, 0x5E];
/// Where the key is in the program of most copies; the rest of the program is searched after it.
const USUAL_KEY_PLACE: usize = 0xbe7540;
const MAGIC: u32 = 0xA94E2A52;
const VERSION: u32 = 3;
const SECTOR: u64 = 2048;
const HEADER_BYTES: usize = 20;
const ENTRY_BYTES: usize = 16;
const LARGEST_TABLE: usize = 64 << 20;
const CIPHER_ROUNDS: usize = 16;
const BLOCK: usize = 16;

struct Entry {
    archive: usize,
    start: u64,
    size: usize,
}

/// All files of the map, by lower case name.
pub struct Archives {
    files: Vec<File>,
    /// A name that several archives have keeps all, the one that counts last.
    entries: HashMap<String, Vec<Entry>>,
}

fn word(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(data[at..at + 4].try_into().expect("four bytes"))
}

fn is_key(bytes: &[u8]) -> bool {
    Sha1::digest(bytes).as_slice() == KEY_SHA1
}

fn find_key(program: &Path) -> Result<[u8; KEY_BYTES]> {
    let data = std::fs::read(program).map_err(|e| Error(format!("{}: {e}", program.display())))?;
    let usual = data.get(USUAL_KEY_PLACE..USUAL_KEY_PLACE + KEY_BYTES).filter(|bytes| is_key(bytes));
    let found = usual.or_else(|| data.windows(KEY_BYTES).find(|bytes| is_key(bytes)));
    match found {
        Some(key) => Ok(key.try_into().expect("a key's bytes")),
        None => fail(format!("{} has no key", program.display())),
    }
}

/// The rest after the last whole block is stored as it is.
fn unscramble(cipher: &Aes256, data: &mut [u8]) {
    for block in data.chunks_exact_mut(BLOCK) {
        for _ in 0..CIPHER_ROUNDS {
            cipher.decrypt_block(GenericArray::from_mut_slice(block));
        }
    }
}

/// Files below a folder with this ending, in the order of their paths.
pub fn files_below(folder: &Path, ending: &str) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder)? {
            let path = entry?.path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            if path.extension().is_some_and(|e| e.eq_ignore_ascii_case(ending)) {
                found.push(path);
            }
        }
    }
    found.sort();
    Ok(found)
}

impl Archives {
    pub fn open(program: &Path, paths: &[PathBuf]) -> Result<Archives> {
        let cipher = Aes256::new(GenericArray::from_slice(&find_key(program)?));
        let mut archives = Archives { files: Vec::new(), entries: HashMap::new() };
        for path in paths {
            archives.add(&cipher, path).map_err(|e| Error(format!("{}: {e}", path.display())))?;
        }
        Ok(archives)
    }

    fn add(&mut self, cipher: &Aes256, path: &Path) -> Result<()> {
        let file = File::open(path)?;
        let mut head = [0; HEADER_BYTES];
        file.read_exact_at(&mut head, 0)?;
        let is_scrambled = word(&head, 0) != MAGIC;
        if is_scrambled {
            unscramble(cipher, &mut head);
        }
        let (count, table_bytes) = (word(&head, 8) as usize, word(&head, 12) as usize);
        if word(&head, 0) != MAGIC || word(&head, 4) != VERSION || table_bytes > LARGEST_TABLE || count * ENTRY_BYTES > table_bytes {
            return fail("not an archive of version 3");
        }
        let mut table = vec![0; table_bytes];
        file.read_exact_at(&mut table, HEADER_BYTES as u64)?;
        if is_scrambled {
            unscramble(cipher, &mut table);
        }
        let (rows, names) = table.split_at(count * ENTRY_BYTES);
        for (row, name) in rows.chunks_exact(ENTRY_BYTES).zip(names.split(|&b| b == 0)) {
            let sectors = u16::from_le_bytes([row[12], row[13]]) as usize;
            let unused = (u16::from_le_bytes([row[14], row[15]]) & 0x7FF) as usize;
            let entry = Entry { archive: self.files.len(), start: word(row, 8) as u64 * SECTOR, size: (sectors * SECTOR as usize).saturating_sub(unused) };
            self.entries.entry(String::from_utf8_lossy(name).to_lowercase()).or_default().push(entry);
        }
        self.files.push(file);
        Ok(())
    }

    fn read_entry(&self, entry: &Entry) -> Result<Vec<u8>> {
        let mut data = vec![0; entry.size];
        self.files[entry.archive].read_exact_at(&mut data, entry.start)?;
        Ok(data)
    }

    /// The file of this name that counts, or none.
    pub fn read(&self, name: &str) -> Result<Option<Vec<u8>>> {
        self.entries.get(name).and_then(|all| all.last()).map(|entry| self.read_entry(entry)).transpose()
    }

    /// Every file of this name, the one that counts first.
    pub fn read_all(&self, name: &str) -> Result<Vec<Vec<u8>>> {
        self.entries.get(name).into_iter().flatten().rev().map(|entry| self.read_entry(entry)).collect()
    }

    /// The names with this ending, sorted.
    pub fn names(&self, ending: &str) -> Vec<&str> {
        let mut names: Vec<&str> = self.entries.keys().filter(|name| name.ends_with(ending)).map(String::as_str).collect();
        names.sort_unstable();
        names
    }
}
