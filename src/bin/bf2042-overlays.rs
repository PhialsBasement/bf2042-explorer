//! Stack every mod in the game's Overlays folder: bf2042-overlays
use bf2042_explorer::{game, stack, store::Store, Error, Result};

fn main() -> Result<()> {
    if game::is_running() {
        return Err(Error::new("close the game first; it has the mods open"));
    }
    let store = Store::open(&|text| eprintln!("{text}"))?;
    let report = stack::build(&store)?;
    if report.mods.is_empty() {
        println!("No mods in {}; the game is back to normal.", store.archive.root.join(stack::FOLDER).display());
        return Ok(());
    }
    for (number, name) in report.mods.iter().enumerate() {
        println!("{}. {name}", number + 1);
    }
    for (file, loser, winner) in &report.clashes {
        println!("Both {loser} and {winner} change {file}; {winner} wins.");
    }
    println!("{} files, {} tables changed. Restart the game to see them.", report.files, report.tables.len());
    Ok(())
}
