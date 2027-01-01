//! A new map's pictures, each once however many materials use it. Large ones are
//! streamed.
//!
//! They are named by what is in them, so one that was made before is not made
//! again.
use std::collections::HashMap;

use image::RgbaImage;
use sha1::{Digest, Sha1};

use crate::archive::Guid;
use crate::bundle_list::Resource;
use crate::material;
use crate::names::Names;
use crate::scenery::{id_of, resource_id};
use crate::stack::Writer;
use crate::store::Store;
use crate::streaming::{WORLD_COLOUR, WORLD_NORMAL};
use crate::texture::Texture;
use crate::{bytes, kinds, Error, Result};

/// Part of every name. Count this up when the pixels of a picture come out
/// differently, or a map that is made again keeps the old ones.
const ENCODER_VERSION: u32 = 1;
/// Bytes of a picture's sum that are in its name.
const NAME_SIZE: usize = 8;
/// More than this many names that clash is no chance any more.
const NAME_TRIES: usize = 16;
const META_STREAMED: [u8; 16] = [12, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
const META_IN_BUNDLE: [u8; 16] = [12, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

/// What a picture is for. Normals and the like are no colours, and the game
/// reads them as they are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Use {
    Colour,
    Normal,
}

pub struct Pictures<'a> {
    output: &'a Writer,
    /// The level's own, as it is there before all worlds in it.
    bundle: String,
    folder: String,
    names: Names,
    /// The ids of each picture's file and of its asset, by the picture's sum.
    known: HashMap<[u8; 20], (Guid, Guid)>,
}

impl<'a> Pictures<'a> {
    /// For pictures that are saved in a bundle under names in `folder`, such as
    /// `mods/<mod>/pictures`.
    pub fn new(store: &Store, output: &'a Writer, bundle: &str, folder: &str) -> Pictures<'a> {
        Pictures { output, bundle: bundle.to_owned(), folder: folder.to_lowercase(), names: Names::of(store), known: HashMap::new() }
    }

    /// How many different ones there are.
    pub fn count(&self) -> usize {
        self.known.len()
    }

    /// All names that are taken, to choose others beside them.
    pub fn into_names(self) -> Names {
        self.names
    }

    /// Save a picture unless it is there, and get the ids that a material refers
    /// to it by.
    pub fn add(&mut self, picture: &RgbaImage, used: Use) -> Result<(Guid, Guid)> {
        let sides = [ENCODER_VERSION, picture.width(), picture.height(), u32::from(used == Use::Colour)];
        let sum: [u8; 20] = Sha1::new().chain_update(bytemuck::bytes_of(&sides)).chain_update(picture.as_raw()).finalize().into();
        if let Some(known) = self.known.get(&sum) {
            return Ok(*known);
        }
        let path = self.name(&sum, used)?;
        let asset = self.save(&path, picture, used)?;
        self.known.insert(sum, asset);
        Ok(asset)
    }

    fn name(&mut self, sum: &[u8], used: Use) -> Result<String> {
        let end = if used == Use::Colour { "cs" } else { "nm" };
        let name = |number: usize| format!("{}/{}{}_{end}", self.folder, bytes::hex(&sum[..NAME_SIZE]), "x".repeat(number));
        let free = (0..NAME_TRIES).map(name).find(|name| self.names.is_free(name));
        let free = free.ok_or_else(|| Error::new("no name for a picture is free"))?;
        self.names.claim(texture_kind()?, &free)?;
        Ok(free)
    }

    fn save(&self, path: &str, picture: &RgbaImage, used: Use) -> Result<(Guid, Guid)> {
        let chunk = id_of(&format!("{path}/pixels"));
        let texture = Texture::like(picture, used == Use::Colour, chunk)?;
        let group = if used == Use::Colour { WORLD_COLOUR } else { WORLD_NORMAL };
        let (header, start, meta) = match texture.streamed_header(path, &group)? {
            Some((header, start)) => (header, Some(start), META_STREAMED),
            None => (texture.header(path, group.name), None, META_IN_BUNDLE),
        };
        if !self.output.has_chunk(&self.bundle, &chunk, texture.mips.iter().sum()) {
            self.output.chunk_data(&self.bundle, &chunk, &texture.encode(picture)?)?;
        }
        self.output.chunk_info(&self.bundle, path, &chunk, start)?;
        let resource = Resource { kind: texture_kind()?, id: resource_id(path), meta };
        self.output.new_resource(&self.bundle, path, resource, &header)?;
        let ids = (id_of(path), id_of(&format!("{path}/asset")));
        self.output.new_ebx(&self.bundle, path, &material::texture_asset(path, ids.0, ids.1, resource.id)?)?;
        Ok(ids)
    }
}

fn texture_kind() -> Result<u32> {
    kinds::resource(kinds::TEXTURE).flatten().ok_or_else(|| Error::new("textures have no type"))
}
