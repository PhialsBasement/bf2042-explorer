//! Turns the owner's installed copy of Vice City into the folder that a new map is made from.
mod archive;
mod areas;
mod convert;
mod data;
mod error;
mod glb;
mod grid;
mod look;
mod pictures;
mod places;
mod shape;
mod solid;
mod source;

use std::path::PathBuf;

use error::Result;

const USAGE: &str = "usage: city VICE_CITY_FOLDER OUT [PART...]
  PART: pictures, models, solids, plan or data; all when none is given
        like=TEXT writes only the models and solids with TEXT in their name";

fn run() -> Result<()> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [game, out, rest @ ..] = arguments.as_slice() else {
        return error::fail(USAGE);
    };
    let wanted = convert::Wanted::read(rest).ok_or_else(|| error::Error(USAGE.into()))?;
    convert::run(&PathBuf::from(game), &PathBuf::from(out), &wanted)
}

fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
