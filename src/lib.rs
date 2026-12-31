//! Browse, search, preview and export Battlefield 2042's files.
pub mod archive;
pub mod bc7;
pub mod bytes;
pub mod ebx;
pub mod export;
pub mod game;
pub mod index;
pub mod initfs;
pub mod kinds;
pub mod mesh;
pub mod mesh_write;
pub mod model;
pub mod overlay;
pub mod skeleton;
pub mod stack;
pub mod sound;
pub mod store;
pub mod tagged;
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
