//! The window: opens the game, then hands over to the browser.
mod browser;
mod lines;
mod preview;
mod saving;
mod scene;

use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

use eframe::egui;

use crate::store::Store;
use crate::Result;
use browser::Browser;

const DEPTH_BITS: u8 = 24;

pub fn run(search: String) -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("BF2042 Explorer")
            .with_app_id("bf2042-explorer")
            .with_inner_size([1500.0, 900.0]),
        // the model viewer needs to know what is in front
        depth_buffer: DEPTH_BITS,
        multisampling: 4,
        ..Default::default()
    };
    eframe::run_native(
        "bf2042-explorer",
        options,
        Box::new(|context| Ok(Box::new(App::new(&context.egui_ctx, search)))),
    )
}

enum News {
    Progress(String),
    Done(Result<Arc<Store>>),
}

enum App {
    Opening { news: Receiver<News>, text: String, search: String },
    Failed(String),
    Ready(Box<Browser>),
}

impl App {
    fn new(context: &egui::Context, search: String) -> App {
        let (send, news) = channel();
        let context = context.clone();
        std::thread::spawn(move || {
            let progress = std::sync::Mutex::new(send.clone());
            let report = |text: String| {
                let send = progress.lock().unwrap_or_else(|e| e.into_inner());
                // the window may already be closed
                let _ = send.send(News::Progress(text));
                context.request_repaint();
            };
            let store = Store::open(&report);
            let _ = send.send(News::Done(store.map(Arc::new)));
            context.request_repaint();
        });
        App::Opening { news, text: "Opening the game".to_owned(), search }
    }

    /// The next state, once the game has opened or failed to.
    fn advance(&mut self, context: &egui::Context) -> Option<App> {
        let App::Opening { news, text, search } = self else { return None };
        while let Ok(item) = news.try_recv() {
            match item {
                News::Progress(now) => *text = now,
                News::Done(Err(error)) => return Some(App::Failed(error.to_string())),
                News::Done(Ok(store)) => {
                    let search = std::mem::take(search);
                    return Some(App::Ready(Box::new(Browser::new(store, context, search))));
                }
            }
        }
        None
    }
}

impl eframe::App for App {
    fn update(&mut self, context: &egui::Context, _: &mut eframe::Frame) {
        if let Some(next) = self.advance(context) {
            *self = next;
        }
        match self {
            App::Ready(browser) => browser.show(context),
            App::Opening { text, .. } => notice(context, text, true),
            App::Failed(text) => notice(context, text, false),
        }
    }
}

fn notice(context: &egui::Context, text: &str, busy: bool) {
    egui::CentralPanel::default().show(context, |ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.4);
            if busy {
                ui.spinner();
            }
            ui.heading(text);
        });
    });
}
