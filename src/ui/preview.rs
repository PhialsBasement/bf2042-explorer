//! The right-hand pane: pictures, models, sounds, data and raw bytes.
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use eframe::egui;
use rayon::prelude::*;

use super::lines::{self, Line, Target};
use super::scene::Scene;
use crate::archive::Guid;
use crate::ebx::Ebx;
use crate::mesh::{Mesh, Shape};
use crate::sound::Clip;
use crate::store::Store;
use crate::texture::Texture;
use crate::{kinds, sound, Result};

const HEX_ROW: usize = 16;
const INDENT: f32 = 16.0;
/// Enough to tell text from binary.
const TEXT_SAMPLE: usize = 4096;

enum Content {
    Picture { facts: String, slices: Vec<egui::ColorImage> },
    Model { mesh: Mesh, lod: usize, shapes: Result<Vec<Shape>> },
    Sound { clips: Vec<Clip>, missing: usize },
    Data(Vec<Line>),
    Text(Vec<String>),
    Bytes(Vec<u8>),
}

impl Content {
    fn title(&self) -> &'static str {
        match self {
            Content::Picture { .. } => "Picture",
            Content::Model { .. } => "Model",
            Content::Sound { .. } => "Sound",
            Content::Data(_) => "Data",
            Content::Text(_) => "Text",
            Content::Bytes(_) => "Bytes",
        }
    }
}

struct Loaded {
    file: usize,
    tabs: Vec<Content>,
    problems: Vec<String>,
}

fn load(store: &Store, file: usize) -> Loaded {
    let mut out = Loaded { file, tabs: Vec::new(), problems: Vec::new() };
    let entry = &store.index.entries[file];
    // a texture, model or sound shares its path with its data file
    let folder = store.folder_number(entry.folder()).map(|n| store.folders[n].files.clone());
    let mut family: Vec<usize> = folder
        .into_iter()
        .flatten()
        .filter(|&i| i != file && store.index.entries[i].path == entry.path)
        .collect();
    family.insert(0, file);
    for member in family {
        match open(store, member, member == file) {
            Ok(tabs) => out.tabs.extend(tabs),
            Err(error) => {
                let kind = store.kind(&store.index.entries[member]);
                out.problems.push(format!("{kind}: {error}"));
                out.tabs.extend(store.read(entry).ok().filter(|_| member == file).map(Content::Bytes));
            }
        }
    }
    // what can be seen or heard comes before raw data
    out.tabs.sort_by_key(|tab| match tab {
        Content::Picture { .. } | Content::Model { .. } | Content::Sound { .. } => 0,
        Content::Data(_) | Content::Text(_) => 1,
        Content::Bytes(_) => 2,
    });
    out
}

fn open(store: &Store, file: usize, is_chosen: bool) -> Result<Vec<Content>> {
    let entry = &store.index.entries[file];
    let raw = store.read(entry)?;
    let mut tabs = Vec::new();
    match store.kind(entry) {
        kinds::EBX => {
            let ebx = Ebx::parse(&raw)?;
            tabs.push(Content::Data(lines::lay_out(&ebx, &|guid| store.path_of(guid))));
        }
        kinds::TEXTURE => tabs.push(picture(store, &raw)?),
        kinds::MESH => {
            let mesh = Mesh::parse(&raw)?;
            let lod = mesh.lods.iter().position(|l| l.shapes(store).is_ok()).unwrap_or(0);
            let shapes = mesh.lods[lod].shapes(store);
            tabs.push(Content::Model { mesh, lod, shapes });
        }
        kinds::SOUND => {
            let (clips, missing) = sound::load(store, &entry.path)?;
            tabs.push(Content::Sound { clips, missing });
        }
        _ if is_text(&raw) => {
            let text = String::from_utf8_lossy(&raw);
            tabs.push(Content::Text(text.lines().map(|l| l.replace('\t', "    ")).collect()));
        }
        _ => {}
    }
    if is_chosen {
        tabs.push(Content::Bytes(raw));
    }
    Ok(tabs)
}

fn is_text(raw: &[u8]) -> bool {
    let sample = &raw[..raw.len().min(TEXT_SAMPLE)];
    !sample.is_empty() && sample.iter().all(|&b| b >= b' ' || matches!(b, b'\n' | b'\r' | b'\t'))
}

fn picture(store: &Store, raw: &[u8]) -> Result<Content> {
    let (texture, data) = Texture::load(store, raw)?;
    let slices = (0..texture.slices)
        .into_par_iter()
        .map(|slice| {
            let picture = texture.picture(&data, slice)?;
            let size = [texture.width, texture.height];
            Ok(egui::ColorImage::from_rgba_unmultiplied(size, picture.as_raw()))
        })
        .collect::<Result<_>>()?;
    let facts = format!("{} x {}, {}, {} mips", texture.width, texture.height, texture.format_name(), texture.mips.len());
    Ok(Content::Picture { facts, slices })
}

struct PictureView {
    slice: usize,
    see_through: bool,
    zoom: Option<f32>,
    /// The drawn texture, and the slice and setting it was made from.
    made: Option<(egui::TextureHandle, usize, bool)>,
}

struct Player {
    // sound stops when the stream is dropped
    _stream: rodio::OutputStream,
    sink: rodio::Sink,
    clip: usize,
}

pub struct Preview {
    store: Arc<Store>,
    jobs: Sender<usize>,
    results: Receiver<Loaded>,
    wanted: Option<usize>,
    loaded: Option<Loaded>,
    tab: usize,
    picture: PictureView,
    scene: Scene,
    player: Option<Player>,
    problem: Option<String>,
    jump: Option<usize>,
    filter: String,
}

impl Preview {
    pub fn new(store: Arc<Store>, context: &egui::Context) -> Preview {
        let (jobs, inbox) = channel::<usize>();
        let (send, results) = channel();
        let (reader, context) = (store.clone(), context.clone());
        std::thread::spawn(move || {
            while let Ok(first) = inbox.recv() {
                // only the newest choice matters
                let file = inbox.try_iter().last().unwrap_or(first);
                if send.send(load(&reader, file)).is_err() {
                    return;
                }
                context.request_repaint();
            }
        });
        Preview {
            store,
            jobs,
            results,
            wanted: None,
            loaded: None,
            tab: 0,
            picture: PictureView { slice: 0, see_through: false, zoom: None, made: None },
            scene: Scene::new(),
            player: None,
            problem: None,
            jump: None,
            filter: String::new(),
        }
    }

    pub fn open(&mut self, file: usize) {
        if self.wanted == Some(file) {
            return;
        }
        self.wanted = Some(file);
        // the loader outlives the window, so this cannot fail
        let _ = self.jobs.send(file);
    }

    fn receive(&mut self) {
        let Some(loaded) = self.results.try_iter().last() else { return };
        self.picture = PictureView { slice: 0, see_through: false, zoom: None, made: None };
        self.player = None;
        self.problem = None;
        self.jump = Some(0);
        self.tab = 0;
        for tab in &loaded.tabs {
            if let Content::Model { shapes: Ok(shapes), .. } = tab {
                self.scene.set(shapes);
            }
        }
        self.loaded = Some(loaded);
    }

    /// Draws the pane; returns a file the user clicked through to.
    pub fn show(&mut self, ui: &mut egui::Ui) -> Option<usize> {
        self.receive();
        let Some(mut loaded) = self.loaded.take() else {
            ui.centered_and_justified(|ui| {
                ui.weak(if self.wanted.is_some() { "Loading" } else { "Choose a file to see it here" })
            });
            return None;
        };
        let clicked = self.pane(ui, &mut loaded);
        self.loaded = Some(loaded);
        clicked.and_then(|guid| self.store.by_guid(&guid, kinds::EBX))
    }

    fn pane(&mut self, ui: &mut egui::Ui, loaded: &mut Loaded) -> Option<Guid> {
        let store = self.store.clone();
        let entry = &store.index.entries[loaded.file];
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.heading(entry.name());
            if self.wanted != Some(loaded.file) {
                ui.spinner();
            }
        });
        ui.horizontal(|ui| {
            for (i, tab) in loaded.tabs.iter().enumerate() {
                ui.selectable_value(&mut self.tab, i, tab.title());
            }
        });
        for problem in loaded.problems.iter().chain(&self.problem) {
            ui.colored_label(ui.visuals().warn_fg_color, problem);
        }
        ui.separator();
        match loaded.tabs.get_mut(self.tab)? {
            Content::Picture { facts, slices } => self.picture.show(ui, facts, slices),
            Content::Model { mesh, lod, shapes } => self.model(ui, mesh, lod, shapes),
            Content::Sound { clips, missing } => self.sounds(ui, clips, *missing),
            Content::Data(rows) => return self.data(ui, rows),
            Content::Text(rows) => text(ui, rows),
            Content::Bytes(raw) => hex(ui, raw),
        }
        None
    }

    fn model(&mut self, ui: &mut egui::Ui, mesh: &Mesh, lod: &mut usize, shapes: &mut Result<Vec<Shape>>) {
        let before = *lod;
        ui.horizontal_wrapped(|ui| {
            ui.label("Detail");
            for level in 0..mesh.lods.len() {
                ui.selectable_value(lod, level, level.to_string());
            }
            ui.separator();
            ui.checkbox(&mut self.scene.wire, "Wireframe");
            if let Ok(shapes) = shapes {
                let triangles: usize = shapes.iter().map(|s| s.indices.len() / 3).sum();
                let vertices: usize = shapes.iter().map(|s| s.positions.len()).sum();
                let kind = if mesh.skinned { "animated" } else { "rigid" };
                ui.weak(format!("{triangles} triangles, {vertices} vertices, {kind}"));
            }
        });
        if *lod != before {
            *shapes = mesh.lods[*lod].shapes(&self.store);
            if let Ok(shapes) = shapes {
                self.scene.set(shapes);
            }
        }
        match shapes {
            Err(error) => {
                ui.colored_label(ui.visuals().warn_fg_color, error.to_string());
            }
            Ok(shapes) => {
                ui.horizontal_wrapped(|ui| {
                    for (i, shape) in shapes.iter().enumerate() {
                        let Some(hidden) = self.scene.hidden(i) else { continue };
                        let label = egui::RichText::new(&shape.name).color(Scene::colour(i));
                        if ui.selectable_label(!*hidden, label).on_hover_text("Show or hide").clicked() {
                            *hidden = !*hidden;
                        }
                    }
                });
                self.scene.show(ui);
            }
        }
    }

    fn sounds(&mut self, ui: &mut egui::Ui, clips: &[Clip], missing: usize) {
        if missing > 0 {
            ui.weak(format!("{missing} clips are not installed (other languages)"));
        }
        let playing = self.player.as_ref().filter(|p| !p.sink.empty()).map(|p| p.clip);
        if playing.is_some() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
        }
        let height = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, height, clips.len(), |ui, rows| {
            for i in rows {
                let clip = &clips[i];
                ui.horizontal(|ui| {
                    if ui.button(if playing == Some(i) { "Stop" } else { "Play" }).clicked() {
                        self.toggle(clip, i, playing == Some(i));
                    }
                    let shape = if clip.channels == 1 { "mono".to_owned() } else { format!("{} channels", clip.channels) };
                    ui.label(format!("Clip {}", clip.label));
                    ui.weak(format!("{:.1} s, {shape}, {}", clip.seconds, clip.codec));
                });
            }
        });
    }

    fn toggle(&mut self, clip: &Clip, number: usize, is_playing: bool) {
        self.player = None;
        if is_playing {
            return;
        }
        match play(clip, number) {
            Ok(player) => {
                self.player = Some(player);
                self.problem = None;
            }
            Err(error) => self.problem = Some(error),
        }
    }

    fn data(&mut self, ui: &mut egui::Ui, rows: &[Line]) -> Option<Guid> {
        ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("Filter these values").desired_width(f32::INFINITY));
        let wanted = self.filter.to_lowercase();
        let has = |text: &str| text.to_lowercase().contains(&wanted);
        let shown: Option<Vec<usize>> = (!wanted.is_empty())
            .then(|| (0..rows.len()).filter(|&i| has(&rows[i].name) || has(&rows[i].text)).collect());
        let count = shown.as_ref().map_or(rows.len(), Vec::len);
        let height = ui.text_style_height(&egui::TextStyle::Monospace);
        let mut area = egui::ScrollArea::both().auto_shrink(false);
        if let Some(line) = self.jump.take() {
            area = area.vertical_scroll_offset(line as f32 * (height + ui.spacing().item_spacing.y));
        }
        let mut clicked = None;
        area.show_rows(ui, height, count, |ui, range| {
            for i in range {
                let row = &rows[shown.as_ref().map_or(i, |s| s[i])];
                if let Some(target) = line(ui, row) {
                    clicked = Some(target);
                }
            }
        });
        match clicked? {
            Target::File(guid) => return Some(guid),
            Target::Line(to) => {
                self.filter.clear();
                self.jump = Some(to);
            }
        }
        None
    }
}

fn play(clip: &Clip, number: usize) -> std::result::Result<Player, String> {
    let wav = sound::wav(clip).map_err(|e| e.to_string())?;
    let (stream, handle) = rodio::OutputStream::try_default().map_err(|e| e.to_string())?;
    let sink = rodio::Sink::try_new(&handle).map_err(|e| e.to_string())?;
    let source = rodio::Decoder::new(std::io::Cursor::new(wav)).map_err(|e| e.to_string())?;
    sink.append(source);
    Ok(Player { _stream: stream, sink, clip: number })
}

/// One value; returns its target when clicked.
fn line(ui: &mut egui::Ui, row: &Line) -> Option<Target> {
    ui.horizontal(|ui| {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        ui.add_space(row.depth as f32 * INDENT);
        let name = egui::RichText::new(&row.name).monospace();
        if row.depth == 0 {
            ui.label(name.strong());
            return None;
        }
        ui.label(name.color(egui::Color32::from_rgb(140, 180, 220)));
        let text = egui::RichText::new(&row.text).monospace();
        match &row.target {
            Some(target) => ui.link(text).clicked().then(|| target.clone()),
            None => {
                ui.label(text);
                None
            }
        }
    })
    .inner
}

fn text(ui: &mut egui::Ui, rows: &[String]) {
    let height = ui.text_style_height(&egui::TextStyle::Monospace);
    egui::ScrollArea::both().auto_shrink(false).show_rows(ui, height, rows.len(), |ui, range| {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        for row in &rows[range] {
            ui.monospace(row);
        }
    });
}

fn hex(ui: &mut egui::Ui, raw: &[u8]) {
    let height = ui.text_style_height(&egui::TextStyle::Monospace);
    egui::ScrollArea::both().auto_shrink(false).show_rows(ui, height, raw.len().div_ceil(HEX_ROW), |ui, range| {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        for i in range {
            let row = &raw[i * HEX_ROW..raw.len().min((i + 1) * HEX_ROW)];
            let bytes: Vec<String> = row.iter().map(|b| format!("{b:02x}")).collect();
            let letters: String = row.iter().map(|&b| if (32..127).contains(&b) { b as char } else { '.' }).collect();
            ui.monospace(format!("{:08x}  {:<47}  {letters}", i * HEX_ROW, bytes.join(" ")));
        }
    });
}

impl PictureView {
    fn show(&mut self, ui: &mut egui::Ui, facts: &str, slices: &[egui::ColorImage]) {
        ui.horizontal_wrapped(|ui| {
            ui.weak(facts);
            ui.separator();
            // game textures often keep a mask here, not see-through parts
            ui.checkbox(&mut self.see_through, "Use alpha");
            if slices.len() > 1 {
                ui.add(egui::Slider::new(&mut self.slice, 0..=slices.len() - 1).text("slice"));
            }
            if ui.button("Fit").clicked() {
                self.zoom = None;
            }
            if ui.button("100%").clicked() {
                self.zoom = Some(1.0);
            }
        });
        let Some(image) = slices.get(self.slice) else { return };
        let current = matches!(&self.made, Some((_, slice, alpha)) if *slice == self.slice && *alpha == self.see_through);
        if !current {
            let mut image = image.clone();
            if !self.see_through {
                image.pixels.par_iter_mut().for_each(|p| *p = opaque(*p));
            }
            let handle = ui.ctx().load_texture("preview", image, egui::TextureOptions::LINEAR);
            self.made = Some((handle, self.slice, self.see_through));
        }
        let Some((handle, ..)) = &self.made else { return };
        let (room, full) = (ui.available_size(), handle.size_vec2());
        let fit = (room.x / full.x).min(room.y / full.y).min(1.0);
        let mut zoom = self.zoom.unwrap_or(fit);
        egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
            let response = ui.add(egui::Image::new((handle.id(), full * zoom)));
            let step = ui.input(|i| i.zoom_delta());
            if response.hovered() && step != 1.0 {
                zoom = (zoom * step).clamp(0.05, 32.0);
                self.zoom = Some(zoom);
            }
        });
    }
}

fn opaque(pixel: egui::Color32) -> egui::Color32 {
    let [r, g, b, _] = pixel.to_srgba_unmultiplied();
    egui::Color32::from_rgb(r, g, b)
}
