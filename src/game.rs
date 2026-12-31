//! Find the game, and the folders this program keeps things in.
use std::path::{Path, PathBuf};

use crate::{Error, Result};

const FOLDERS: [&str; 2] = ["Battlefield 2042", "BF2042"];
const OVERRIDE: &str = "BF2042_DIR";

fn holds_game(path: &Path) -> bool {
    path.join("Data/layout.toc").is_file()
}

/// Every Steam library named in libraryfolders.vdf.
fn steam_libraries() -> Vec<PathBuf> {
    let mut homes = vec![PathBuf::from(r"C:\Program Files (x86)\Steam")];
    if let Some(home) = dirs::home_dir() {
        homes.push(home.join(".local/share/Steam"));
        homes.push(home.join(".steam/steam"));
    }
    let mut out = Vec::new();
    for home in homes {
        let list = std::fs::read_to_string(home.join("steamapps/libraryfolders.vdf"));
        for line in list.unwrap_or_default().lines() {
            let mut words = line.split('"').skip(1).step_by(2);
            if let (Some("path"), Some(path)) = (words.next(), words.next()) {
                out.push(PathBuf::from(path.replace(r"\\", r"\")));
            }
        }
    }
    out
}

pub fn find() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os(OVERRIDE).map(PathBuf::from) {
        return holds_game(&path)
            .then_some(path)
            .ok_or_else(|| Error::new(format!("{OVERRIDE} does not name a Battlefield 2042 folder")));
    }
    steam_libraries()
        .iter()
        .flat_map(|library| FOLDERS.map(|name| library.join("steamapps/common").join(name)))
        .find(|path| holds_game(path))
        .ok_or_else(|| Error::new(format!("Battlefield 2042 was not found. Set {OVERRIDE} to its folder.")))
}

pub fn cache() -> PathBuf {
    dirs::cache_dir().unwrap_or_else(std::env::temp_dir).join("bf2042-explorer")
}

/// A file kept beside the program, or in the source folder while developing.
pub fn beside_program(name: &str) -> PathBuf {
    let near = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.join(name)));
    near.filter(|path| path.exists())
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join(name))
}

/// Whether the game is open, as far as can be told; Windows itself refuses
/// to replace files that are in use.
pub fn is_running() -> bool {
    let Ok(rows) = std::fs::read_dir("/proc") else { return false };
    rows.flatten().any(|row| {
        let line = std::fs::read(row.path().join("cmdline")).unwrap_or_default();
        // the program itself, not a shell or launcher that mentions it
        is_game(&line.split(|&b| b == 0).next().unwrap_or_default().to_ascii_lowercase())
    })
}

/// Whether a lower case program path is the game's. Under Wine this tool's
/// own programs, bf2042-*.exe, are listed too.
fn is_game(program: &[u8]) -> bool {
    let name = program.rsplit(|&b| b == b'\\' || b == b'/').next().unwrap_or_default();
    let ours = name.starts_with(b"bf2042-");
    let games = name.starts_with(b"bf2042") || name.starts_with(b"eaanticheat.gameservicelauncher");
    name.ends_with(b".exe") && games && !ours
}

#[cfg(test)]
mod tests {
    use super::is_game;

    #[test]
    fn the_games_programs_count_as_the_game() {
        assert!(is_game(br"z:\games\battlefield 2042\bf2042.exe"));
        assert!(is_game(br"z:\games\battlefield 2042\eaanticheat.gameservicelauncher.exe"));
    }

    #[test]
    fn our_own_programs_do_not() {
        assert!(!is_game(br"z:\tools\bf2042-overlays.exe"));
        assert!(!is_game(br"z:\tools\bf2042-explorer.exe"));
    }
}
