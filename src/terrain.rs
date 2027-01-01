//! Change a level's ground.
use crate::{Error, Result};

/// The height range is somewhere in this many first bytes, in front of the
/// mark below. Heights are stored as parts of it.
const HEADER_SIZE: usize = 128;
const MARK: [u8; 8] = [0x00, 0x00, 0x80, 0xbf, 0xff, 0xff, 0xff, 0xff];
const RANGE_SIZE: usize = 4;

fn range_at(tree: &[u8]) -> Result<usize> {
    let header = tree.get(..HEADER_SIZE).ok_or_else(|| Error::new("the terrain is too short"))?;
    let mark = header.windows(MARK.len()).position(|bytes| bytes == MARK);
    mark.and_then(|at| at.checked_sub(RANGE_SIZE)).ok_or_else(|| Error::new("the terrain does not say how high it is"))
}

/// How high the ground can be, in metres. `tree` is a terrain tree file.
pub fn height_range(tree: &[u8]) -> Result<f32> {
    let at = range_at(tree)?;
    Ok(f32::from_le_bytes(std::array::from_fn(|i| tree[at + i])))
}

/// Press the ground together, so that nothing on it is higher than this.
pub fn set_height_range(tree: &mut [u8], metres: f32) -> Result<()> {
    if !metres.is_finite() || metres <= 0.0 {
        return Err(Error::new("the ground needs a height above zero"));
    }
    let at = range_at(tree)?;
    tree[at..at + RANGE_SIZE].copy_from_slice(&metres.to_le_bytes());
    Ok(())
}
