//! Make the "vice-city" mod: Exposure's ground in hot pink.
use bf2042_explorer::{kinds, stack::Writer, store::Store, texture::Texture, Error, Result};

const GRASS: &str = "common/artassets/lck/ridge/terraintextures/t_rdg_grass_01_cs";
const PINK: [u8; 3] = [255, 41, 165];

fn main() -> Result<()> {
    let store = Store::open(&|_| {})?;
    let file = store.find(GRASS, kinds::TEXTURE).ok_or_else(|| Error::new("no grass"))?;
    let (texture, data) = Texture::load(&store, &store.read(&store.index.entries[file])?)?;
    let mut picture = texture.picture(&data, 0)?;
    // alpha holds how smooth the ground is, so it stays
    picture.pixels_mut().for_each(|p| p.0[..3].copy_from_slice(&PINK));
    Writer::new(&store, "vice-city").picture(GRASS, &picture)
}
