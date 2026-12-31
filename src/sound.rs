//! Sounds: a list of chunks, each holding one or more audio streams.
use std::process::Command;

use crate::archive::Guid;
use crate::ebx::Ebx;
use crate::store::Store;
use crate::{bytes, game, kinds, Error, Result};

const PROGRAM: &str = if cfg!(windows) { "bin/vgmstream-cli.exe" } else { "bin/vgmstream-cli" };
// audio block kinds
const HEAD: u8 = 0x48;
const DATA: u8 = 0x44;
const END: u8 = 0x45;
/// SoundDataAsset.Chunks: an id and a size per row.
const CHUNKS_FIELD: usize = 32;
const CHUNK_ROW: usize = 20;

#[derive(Debug, Clone)]
pub struct Clip {
    pub label: String,
    pub codec: &'static str,
    pub channels: u32,
    pub seconds: f32,
    pub data: Vec<u8>,
}

fn codec(number: u8) -> Option<&'static str> {
    match number {
        2 => Some("PCM"),
        4 => Some("XAS"),
        6 => Some("EALayer3"),
        _ => None,
    }
}

fn block_size(data: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_be_bytes([0, *data.get(at + 1)?, *data.get(at + 2)?, *data.get(at + 3)?]) as usize)
}

/// Every whole stream in a chunk; some have a seek table in front.
pub fn split(chunk: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut at = 0;
    while at + 12 <= chunk.len() {
        match starts_stream(chunk, at).then(|| stream_end(chunk, at)).flatten() {
            Some(end) => {
                out.push(&chunk[at..end]);
                at = end;
            }
            None => at += 4,
        }
    }
    out
}

fn starts_stream(chunk: &[u8], at: usize) -> bool {
    chunk[at] == HEAD
        && block_size(chunk, at).is_some_and(|size| (12..=32).contains(&size))
        && codec(chunk[at + 4] & 15).is_some()
}

fn stream_end(chunk: &[u8], mut at: usize) -> Option<usize> {
    loop {
        let kind = *chunk.get(at)?;
        let size = block_size(chunk, at)?;
        if !matches!(kind, HEAD | DATA | END) || size < 4 || at + size > chunk.len() {
            return None;
        }
        at += size;
        if kind == END {
            return Some(at);
        }
    }
}

fn describe(label: String, stream: &[u8]) -> Result<Clip> {
    let bits = bytes::u64_be(stream, 4)?;
    let rate = (bits >> 32 & 0x3_ffff) as f32;
    let samples = (bits & 0x1fff_ffff) as f32;
    Ok(Clip {
        label,
        codec: codec((bits >> 56 & 15) as u8).unwrap_or("unknown"),
        channels: (bits >> 50 & 63) as u32 + 1,
        seconds: if rate > 0.0 { samples / rate } else { 0.0 },
        data: stream.to_vec(),
    })
}

pub fn chunk_ids(ebx: &Ebx) -> Result<Vec<Guid>> {
    ebx.rows(0, CHUNKS_FIELD, CHUNK_ROW)?
        .into_iter()
        .map(|row| bytes::array(row, 0))
        .collect()
}

/// The clips, and how many chunks are not installed.
pub fn load(store: &Store, path: &str) -> Result<(Vec<Clip>, usize)> {
    let asset = store
        .find(path, kinds::EBX)
        .ok_or_else(|| Error::new("this sound has no data file"))?;
    let ebx = Ebx::parse(&store.read(&store.index.entries[asset])?)?;
    let (mut clips, mut missing) = (Vec::new(), 0);
    for (n, guid) in chunk_ids(&ebx)?.iter().enumerate() {
        let Some(chunk) = store.chunk(guid)? else {
            missing += 1;
            continue;
        };
        let streams = split(&chunk);
        for (part, stream) in streams.iter().enumerate() {
            let label = match streams.len() {
                1 => format!("{}", n + 1),
                _ => format!("{}.{}", n + 1, part + 1),
            };
            clips.push(describe(label, stream)?);
        }
    }
    Ok((clips, missing))
}

pub fn wav(clip: &Clip) -> Result<Vec<u8>> {
    let program = game::beside_program(PROGRAM);
    if !program.exists() {
        return Err(Error::new(format!("vgmstream is missing: {}", program.display())));
    }
    let folder = tempfile::tempdir()?;
    let (source, target) = (folder.path().join("a.sps"), folder.path().join("a.wav"));
    std::fs::write(&source, &clip.data)?;
    // -i plays a looping sound once
    let done = Command::new(program).arg("-i").arg("-o").arg(&target).arg(&source).output()?;
    if !done.status.success() {
        return Err(Error::new(format!("vgmstream: {}", String::from_utf8_lossy(&done.stderr).trim())));
    }
    Ok(std::fs::read(target)?)
}
