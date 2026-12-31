//! Exports run on their own thread, with progress and a way to stop.
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use eframe::egui;
use rayon::prelude::*;

use crate::export::{self, Form};
use crate::store::Store;

#[derive(Default)]
struct State {
    done: AtomicUsize,
    failed: AtomicUsize,
    stop: AtomicBool,
    finished: AtomicBool,
    first_error: Mutex<Option<String>>,
    folder: Mutex<Option<PathBuf>>,
}

pub struct Saving {
    total: usize,
    state: Arc<State>,
}

impl Saving {
    pub fn start(store: Arc<Store>, files: Vec<usize>, form: Form, context: &egui::Context) -> Saving {
        let state = Arc::new(State::default());
        let total = files.len();
        let (shared, context) = (state.clone(), context.clone());
        std::thread::spawn(move || {
            let folder = rfd::FileDialog::new().set_title("Export to").pick_folder();
            if let Some(folder) = folder {
                *shared.folder.lock().unwrap_or_else(|e| e.into_inner()) = Some(folder.clone());
                files.par_iter().for_each(|&file| {
                    if !shared.stop.load(Relaxed) {
                        shared.save(&store, file, &folder, form);
                        context.request_repaint();
                    }
                });
            }
            shared.finished.store(true, Relaxed);
            context.request_repaint();
        });
        Saving { total, state }
    }

    pub fn is_running(&self) -> bool {
        !self.state.finished.load(Relaxed)
    }

    pub fn show(&self, ui: &mut egui::Ui) {
        let (done, failed) = (self.state.done.load(Relaxed), self.state.failed.load(Relaxed));
        let folder = self.state.folder.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let Some(folder) = folder else {
            ui.label(if self.is_running() { "Choose a folder" } else { "Export cancelled" });
            return;
        };
        if self.is_running() {
            let part = (done + failed) as f32 / self.total.max(1) as f32;
            ui.add(egui::ProgressBar::new(part).desired_width(200.0).show_percentage());
            if ui.button("Stop").clicked() {
                self.state.stop.store(true, Relaxed);
            }
        }
        ui.label(format!("Exported {done} of {} to {}", self.total, folder.display()));
        if failed > 0 {
            let error = self.state.first_error.lock().unwrap_or_else(|e| e.into_inner()).clone();
            ui.colored_label(ui.visuals().warn_fg_color, format!("{failed} could not be exported"))
                .on_hover_text(error.unwrap_or_default());
        }
    }
}

impl State {
    fn save(&self, store: &Store, file: usize, folder: &std::path::Path, form: Form) {
        let entry = &store.index.entries[file];
        match export::save(store, entry, folder, form) {
            Ok(_) => {
                self.done.fetch_add(1, Relaxed);
            }
            Err(error) => {
                self.failed.fetch_add(1, Relaxed);
                let mut first = self.first_error.lock().unwrap_or_else(|e| e.into_inner());
                first.get_or_insert(format!("{}: {error}", entry.path));
            }
        }
    }
}
