//! What the game loads only when somebody is near: the large versions of
//! textures, and the near levels of detail of meshes. All of a map's table says
//! where those are; the bundles just have the rest.
//!
//! The rules are those that all of the game's own files follow.
use crate::archives::BLOCK_SIZE;
use crate::{bytes, Error, Result};

/// A sort of textures that are streamed in the same way.
#[derive(Clone, Copy, Debug)]
pub struct Group {
    /// As textures spell it, which is cut off after 15 letters.
    pub name: &'static str,
    /// How many of the largest versions may be left out of the bundle.
    pub skip_limit: usize,
    /// What a texture has in its header when some are.
    pub mark: u32,
}

/// For the colours of what stands in a level.
pub const WORLD_COLOUR: Group = Group { name: "World_BaseColor", skip_limit: 3, mark: 0x101 };
/// For its normals, and all else that is no colour.
pub const WORLD_NORMAL: Group = Group { name: "World_Normal(Li", skip_limit: 3, mark: 0x101 };

impl Group {
    /// How many versions of a texture are only streamed, by the bytes in each:
    /// those that are larger than a block of an archive. The last never is.
    pub fn skipped(&self, mips: &[usize]) -> usize {
        let large = mips.iter().filter(|size| **size > BLOCK_SIZE).count();
        large.min(self.skip_limit).min(mips.len().saturating_sub(1))
    }
}

/// Where a mesh says where its levels are, and how many it can have.
const LEVELS_AT: usize = 0x20;
const LEVEL_LIMIT: usize = 6;
/// In a level: set when its data is in the bundle, and else the table has it.
const FLAGS_AT: usize = 0x50;
const IN_BUNDLE: u32 = 1;
/// Most of the game's meshes stream this many, and keep the rest in the bundle.
const LOOSE_LEVELS: usize = 2;

/// With more levels than this, all but the last two are streamed, as some of the
/// game's are. What is in a bundle is always loaded, and takes the room that the
/// near levels need.
const MANY_LEVELS: usize = 4;

/// How many of a mesh's levels are streamed. The last is always in the bundle.
pub fn loose_levels(levels: usize) -> usize {
    LOOSE_LEVELS.max(levels.saturating_sub(MANY_LEVELS - LOOSE_LEVELS)).min(levels.saturating_sub(1))
}

/// Say in a mesh's file that its nearest levels are streamed, and no other.
pub fn mark_levels(file: &mut [u8], loose: usize) -> Result<()> {
    for level in 0..LEVEL_LIMIT {
        let at = bytes::u64_le(file, LEVELS_AT + 8 * level)? as usize;
        if at == 0 {
            continue;
        }
        let at = at.checked_add(FLAGS_AT).ok_or_else(|| Error::new("a mesh's levels are damaged"))?;
        let flags = bytes::u32_le(file, at)?;
        let flags = if level < loose { flags & !IN_BUNDLE } else { flags | IN_BUNDLE };
        file[at..at + 4].copy_from_slice(&flags.to_le_bytes());
    }
    Ok(())
}
