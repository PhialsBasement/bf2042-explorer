//! Browse, search, preview and export Battlefield 2042's files.
pub mod archive;
pub mod archives;
pub mod assemble;
pub mod bc6h;
pub mod bc7;
pub mod boxes;
pub mod bundle_list;
pub mod bytes;
pub mod city_model;
pub mod common;
pub mod cut;
pub mod ebx;
pub mod ebx_new;
pub mod ebx_write;
pub mod emblem;
pub mod export;
pub mod game;
pub mod index;
pub mod initfs;
pub mod kinds;
pub mod layout;
pub mod map;
pub mod material;
pub mod menu;
pub mod mesh;
pub mod mesh_new;
pub mod mesh_write;
pub mod model;
pub mod names;
pub mod navmesh;
pub mod new_map;
pub mod object;
pub mod overlay;
pub mod physics;
pub mod pictures;
pub mod scenery;
pub mod scripting;
pub mod skeleton;
pub mod solid_faces;
pub mod sound;
pub mod sound_write;
pub mod stack;
pub mod store;
pub mod streaming;
pub mod surface_kind;
pub mod table;
pub mod tagged;
pub mod terrain;
pub mod texture;
pub mod types;
pub mod ui;

/// Anything that stops a file being read, in words for the user.
#[derive(Debug, Clone)]
pub struct Error(String);

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn new(text: impl Into<String>) -> Error {
        Error(text.into())
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Error {
        Error(error.to_string())
    }
}
