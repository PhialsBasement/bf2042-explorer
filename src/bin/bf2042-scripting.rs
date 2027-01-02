//! Let match scripts run in modes of the game's own maps:
//! `bf2042-scripting mp_orbital conquest0 conquestsmall0`. Then run
//! `bf2042-overlays` to put it in the game.
use bf2042_explorer::{scripting, stack::Writer, store::Store, Error, Result};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [map, modes @ ..] = args.as_slice() else { return Err(Error::new("say which map and modes, such as mp_orbital conquestsmall0")) };
    if modes.is_empty() {
        return Err(Error::new("say which modes of the map, such as conquestsmall0"));
    }
    let store = Store::open(&|_| {})?;
    let output = Writer::new(&store, &format!("scripting-{}", map.to_lowercase()));
    for given in scripting::overlay(&store, map, modes, &output)? {
        println!("{}: {} files, {} chunks, {} on the network, {} flags", given.bundle, given.files, given.chunks, given.shared, given.flags);
    }
    Ok(())
}
