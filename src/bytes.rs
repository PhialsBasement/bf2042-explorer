//! Bounds-checked reads: a damaged file gives an error, never a panic.
use crate::{Error, Result};

pub fn slice(data: &[u8], at: usize, size: usize) -> Result<&[u8]> {
    at.checked_add(size)
        .and_then(|end| data.get(at..end))
        .ok_or_else(|| Error::new(format!("{size} bytes at {at:#x} run past the end")))
}

pub fn array<const N: usize>(data: &[u8], at: usize) -> Result<[u8; N]> {
    let mut out = [0; N];
    out.copy_from_slice(slice(data, at, N)?);
    Ok(out)
}

macro_rules! readers {
    ($($name:ident $kind:ty, $from:ident;)*) => {$(
        pub fn $name(data: &[u8], at: usize) -> Result<$kind> {
            Ok(<$kind>::$from(array(data, at)?))
        }
    )*};
}

readers! {
    u16_le u16, from_le_bytes;
    u32_le u32, from_le_bytes;
    i32_le i32, from_le_bytes;
    u64_le u64, from_le_bytes;
    f32_le f32, from_le_bytes;
    u16_be u16, from_be_bytes;
    u32_be u32, from_be_bytes;
    i32_be i32, from_be_bytes;
    u64_be u64, from_be_bytes;
}

/// Text up to its zero byte.
pub fn text(data: &[u8], at: usize) -> Result<String> {
    let rest = data
        .get(at..)
        .ok_or_else(|| Error::new(format!("no text at {at:#x}")))?;
    let end = rest
        .iter()
        .position(|&b| b == 0)
        .ok_or_else(|| Error::new("text has no end"))?;
    Ok(rest[..end].iter().map(|&b| b as char).collect())
}

/// The bytes of a text that was read with `text`, where each byte is a letter.
pub fn from_text(text: &str) -> Vec<u8> {
    if text.chars().all(|letter| (letter as u32) < 0x100) {
        return text.chars().map(|letter| letter as u8).collect();
    }
    text.as_bytes().to_vec()
}

pub fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn from_hex(text: &str) -> Option<Vec<u8>> {
    let text = text.trim();
    if text.len() % 2 != 0 || !text.is_ascii() {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}

/// Replace bytes with as many others, wherever they are; returns how often.
pub fn replace(data: &mut [u8], old: &[u8], new: &[u8]) -> usize {
    assert_eq!(old.len(), new.len(), "the size must stay the same");
    let found: Vec<usize> = data.windows(old.len()).enumerate().filter(|(_, w)| *w == old).map(|(i, _)| i).collect();
    found.iter().for_each(|&i| data[i..i + new.len()].copy_from_slice(new));
    found.len()
}

/// The hash the game knows an asset's name by.
pub fn name_hash(name: &str) -> u32 {
    exact_hash(&name.to_lowercase())
}

/// The hash of a name in which small and capital letters are not the same.
pub fn exact_hash(name: &str) -> u32 {
    name.bytes().fold(5381, |hash: u32, b| hash.wrapping_mul(33) ^ b as u32)
}
