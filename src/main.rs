#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> eframe::Result {
    // an optional word to search for on opening
    bf2042_explorer::ui::run(std::env::args().skip(1).collect::<Vec<_>>().join(" "))
}
