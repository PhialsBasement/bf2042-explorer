//! Make a map from a plan: `bf2042-map maps/empty/map.json`. Then run
//! `bf2042-overlays` to put it in the game.
use std::path::Path;

use bf2042_explorer::{new_map::{make, plan::Plan}, stack::Writer, store::Store, Error, Result};

fn main() -> Result<()> {
    let argument = std::env::args().nth(1).ok_or_else(|| Error::new("say which plan to make a map from, such as maps/empty/map.json"))?;
    let path = Path::new(&argument);
    let plan = Plan::open(path)?;
    let store = Store::open(&|_| {})?;
    let output = Writer::for_map(&store, &plan.mod_name, &plan.name);
    let made = make(&store, &plan, path.parent().unwrap_or(Path::new(".")), &output)?;
    println!("{} ({}): {} objects in {} places, {} spawn points, with {} of the game's files", plan.title, plan.name, made.objects, made.copies, made.spawns, made.files);
    for ways in &made.ways {
        println!("bots {}: {} areas and {} leaps ({} KB)", ways.name, ways.areas, ways.leaps, ways.bytes / 1000);
        for at in &ways.cut_off {
            println!("  they cannot get from the first base to {at:?}");
        }
    }
    Ok(())
}
