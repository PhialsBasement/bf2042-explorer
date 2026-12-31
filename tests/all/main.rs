//! Every check in one program, as each one more would hold the whole app.
mod bundle_list;
mod damaged;
mod ebx_write;
mod game;
mod import;
mod key;
mod material;
mod mesh_new;
mod object;
mod overlay;
mod physics;
mod scenery;

use std::sync::OnceLock;

use bf2042_explorer::{game as install, store::Store};

/// The game's files, opened once for all checks; none where it is not
/// installed.
fn store() -> Option<&'static Store> {
    static STORE: OnceLock<Option<Store>> = OnceLock::new();
    STORE
        .get_or_init(|| {
            if install::find().is_err() {
                eprintln!("skipped: Battlefield 2042 is not installed here");
                return None;
            }
            Some(Store::open(&|_| {}).expect("the game should open"))
        })
        .as_ref()
}
