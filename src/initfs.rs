//! initfs_Win32: the encrypted files the game loads before anything else.
use std::path::Path;

use aes::cipher::{block_padding::Pkcs7, BlockDecrypt, BlockDecryptMut, KeyInit, KeyIvInit};
use rayon::prelude::*;

use crate::{archive::SIGNATURE_SIZE, bytes, tagged, Error, Result};

pub type Key = [u8; 16];

/// dinput8.dll saves the key here, in the game's folder, once it has run.
pub const KEY_FROM_GAME: &str = "bf2042_initfs.key";

const BLOCK: usize = 16;
/// Compilers place constants at least this evenly.
const KEY_ALIGNMENT: usize = 4;
/// Every file in the listing starts with this name, the first one early on.
const FIRST_NAME: &[u8] = b"$file\0";

/// The key from an earlier search.
pub fn load_key(path: &Path) -> Option<Key> {
    bytes::from_hex(&std::fs::read_to_string(path).ok()?)?.try_into().ok()
}

pub fn save_key(path: &Path, key: &Key) -> Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    Ok(std::fs::write(path, bytes::hex(key))?)
}

/// Look for the key in a program that must hold it, by trying every place.
/// Only the right one makes the first block of initfs readable.
pub fn find_key(program: &[u8], initfs: &[u8]) -> Result<Option<Key>> {
    let sealed = sealed(initfs)?;
    let first: [u8; BLOCK] = bytes::array(&sealed, 0)?;
    let places = program.len().saturating_sub(BLOCK) / KEY_ALIGNMENT + 1;
    let found = (0..places).into_par_iter().find_map_any(|place| {
        let key: Key = bytes::array(program, place * KEY_ALIGNMENT).ok()?;
        let mut block = first.into();
        aes::Aes128::new(&key.into()).decrypt_block(&mut block);
        // the key is also what the first block was mixed with
        block.iter_mut().zip(key).for_each(|(b, k)| *b ^= k);
        block.windows(FIRST_NAME.len()).any(|name| name == FIRST_NAME).then_some(key)
    });
    // a chance match cannot also decrypt the whole of it
    Ok(found.filter(|key| decrypt(&sealed, key).is_ok()))
}

/// The encrypted part of the file.
fn sealed(raw: &[u8]) -> Result<Vec<u8>> {
    let body = raw.get(SIGNATURE_SIZE..).ok_or_else(|| Error::new("initfs is too short"))?;
    let root = tagged::parse(body)?;
    let sealed = root.get("encrypted").and_then(|v| v.blob());
    sealed.map(<[u8]>::to_vec).ok_or_else(|| Error::new("initfs has no encrypted part"))
}

/// AES-128-CBC; the game uses the key as the starting block too.
fn decrypt(data: &[u8], key: &Key) -> Result<Vec<u8>> {
    cbc::Decryptor::<aes::Aes128>::new(key.into(), key.into())
        .decrypt_padded_vec_mut::<Pkcs7>(data)
        .map_err(|_| Error::new("initfs did not decrypt: wrong key?"))
}

pub fn parse(raw: &[u8], key: &Key) -> Result<Vec<(String, Vec<u8>)>> {
    let listing = tagged::parse(&decrypt(&sealed(raw)?, key)?)?;
    let file = |row: &tagged::Value| {
        let file = row.get("$file")?;
        Some((file.get("name")?.text()?.to_owned(), file.get("payload")?.blob()?.to_vec()))
    };
    Ok(listing.list().iter().filter_map(file).collect())
}
