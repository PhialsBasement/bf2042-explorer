//! Folder tree, search, file list and the preview pane.
use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;

use eframe::egui::{self, Key};
use egui_extras::{Column, TableBuilder};

use super::preview::Preview;
use super::saving::Saving;
use crate::export::Form;
use crate::store::Store;

const ROW: f32 = 20.0;
const INDENT: f32 = 14.0;

/// What the file list shows.
enum List {
    Folder(Range<usize>),
    Found(Vec<usize>),
}

impl List {
    fn len(&self) -> usize {
        match self {
            List::Folder(range) => range.len(),
            List::Found(files) => files.len(),
        }
    }

    fn get(&self, row: usize) -> Option<usize> {
        match self {
            List::Folder(range) => range.clone().nth(row),
            List::Found(files) => files.get(row).copied(),
        }
    }

    fn row_of(&self, file: usize) -> Option<usize> {
        match self {
            List::Folder(range) => range.contains(&file).then(|| file - range.start),
            List::Found(files) => files.iter().position(|&f| f == file),
        }
    }
}

pub struct Browser {
    store: Arc<Store>,
    preview: Preview,
    kinds: Vec<String>,
    search: String,
    kind: Option<String>,
    list: List,
    folder: usize,
    open: HashSet<usize>,
    /// The tree as drawn: a folder and its depth per row.
    rows: Vec<(usize, usize)>,
    file: Option<usize>,
    history: Vec<usize>,
    /// How many steps of history are behind the current file.
    at: usize,
    scroll_list: bool,
    scroll_tree: bool,
    focus_search: bool,
    saving: Option<Saving>,
}

impl Browser {
    pub fn new(store: Arc<Store>, context: &egui::Context, search: String) -> Browser {
        let mut kinds = store.index.kinds.clone();
        kinds.sort();
        let mut browser = Browser {
            preview: Preview::new(store.clone(), context),
            store,
            kinds,
            search,
            kind: None,
            list: List::Folder(0..0),
            folder: 0,
            open: HashSet::from([0]),
            rows: Vec::new(),
            file: None,
            history: Vec::new(),
            at: 0,
            scroll_list: false,
            scroll_tree: false,
            focus_search: true,
            saving: None,
        };
        browser.lay_out_tree();
        browser.find();
        if let Some(file) = browser.list.get(0) {
            browser.choose(file);
        }
        browser
    }

    fn lay_out_tree(&mut self) {
        self.rows.clear();
        let mut waiting: Vec<(usize, usize)> =
            self.store.folders[0].children.iter().rev().map(|&c| (c, 0)).collect();
        while let Some((folder, depth)) = waiting.pop() {
            self.rows.push((folder, depth));
            if self.open.contains(&folder) {
                let children = self.store.folders[folder].children.iter().rev();
                waiting.extend(children.map(|&c| (c, depth + 1)));
            }
        }
    }

    fn find(&mut self) {
        let empty = self.search.trim().is_empty() && self.kind.is_none();
        self.list = match empty {
            true => List::Folder(self.store.folders[self.folder].files.clone()),
            false => List::Found(self.store.search(&self.search, self.kind.as_deref())),
        };
        self.scroll_list = true;
    }

    fn choose(&mut self, file: usize) {
        if self.file == Some(file) {
            return;
        }
        self.history.truncate(self.at);
        self.history.push(file);
        self.at = self.history.len();
        self.file = Some(file);
        self.preview.open(file);
    }

    fn step(&mut self, back: bool) {
        let to = if back { self.at.checked_sub(1) } else { Some(self.at + 1) };
        let Some(to) = to.filter(|to| (1..=self.history.len()).contains(to)) else { return };
        self.at = to;
        let file = self.history[to - 1];
        self.file = Some(file);
        self.preview.open(file);
        self.reveal(file);
    }

    /// Show a file where it lives, opening the folders around it.
    fn reveal(&mut self, file: usize) {
        if self.list.row_of(file).is_none() {
            self.search.clear();
            self.kind = None;
            let path = self.store.index.entries[file].folder().to_owned();
            self.folder = self.store.folder_number(&path).unwrap_or(0);
            let mut parent = path.as_str();
            while let Some((up, _)) = parent.rsplit_once('/') {
                self.open.extend(self.store.folder_number(up));
                parent = up;
            }
            self.lay_out_tree();
            self.scroll_tree = true;
            self.find();
        }
        self.scroll_list = true;
    }

    pub fn show(&mut self, context: &egui::Context) {
        self.keys(context);
        egui::TopBottomPanel::top("search").show(context, |ui| self.bar(ui));
        egui::TopBottomPanel::bottom("status").show(context, |ui| self.status(ui));
        egui::SidePanel::left("tree").default_width(280.0).show(context, |ui| self.tree(ui));
        egui::SidePanel::right("preview").default_width(720.0).min_width(320.0).show(context, |ui| {
            if let Some(file) = self.preview.show(ui) {
                self.choose(file);
                self.reveal(file);
            }
        });
        egui::CentralPanel::default().show(context, |ui| self.table(ui));
    }

    fn keys(&mut self, context: &egui::Context) {
        let (find, back, forward) = context.input(|i| {
            let mouse = |button| i.pointer.button_clicked(button);
            (
                i.modifiers.command && i.key_pressed(Key::F),
                i.modifiers.alt && i.key_pressed(Key::ArrowLeft) || mouse(egui::PointerButton::Extra1),
                i.modifiers.alt && i.key_pressed(Key::ArrowRight) || mouse(egui::PointerButton::Extra2),
            )
        });
        self.focus_search |= find;
        if back || forward {
            self.step(back);
        }
        if context.memory(|m| m.focused().is_some()) {
            return;
        }
        let (up, down) = context.input(|i| (i.key_pressed(Key::ArrowUp), i.key_pressed(Key::ArrowDown)));
        let row = self.file.and_then(|file| self.list.row_of(file));
        let next = match (up, down, row) {
            (true, _, Some(row)) => row.checked_sub(1),
            (_, true, Some(row)) => Some(row + 1),
            (_, true, None) => Some(0),
            _ => None,
        };
        if let Some(file) = next.and_then(|row| self.list.get(row)) {
            self.choose(file);
            self.scroll_list = true;
        }
    }

    fn bar(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui.add_enabled(self.at > 1, egui::Button::new("Back")).clicked() {
                self.step(true);
            }
            if ui.add_enabled(self.at < self.history.len(), egui::Button::new("Forward")).clicked() {
                self.step(false);
            }
            let mut changed = false;
            egui::ComboBox::from_id_salt("kind")
                .selected_text(self.kind.as_deref().unwrap_or("All kinds"))
                .height(500.0)
                .show_ui(ui, |ui| {
                    changed |= ui.selectable_value(&mut self.kind, None, "All kinds").changed();
                    for kind in &self.kinds {
                        changed |= ui.selectable_value(&mut self.kind, Some(kind.clone()), kind).changed();
                    }
                });
            if !self.search.is_empty() && ui.button("Clear").clicked() {
                self.search.clear();
                changed = true;
            }
            let hint = "Search every file by name, type or id";
            let field = ui.add(
                egui::TextEdit::singleline(&mut self.search).hint_text(hint).desired_width(f32::INFINITY),
            );
            if std::mem::take(&mut self.focus_search) {
                field.request_focus();
            }
            if changed || field.changed() {
                self.find();
            }
        });
        ui.add_space(4.0);
    }

    fn status(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(format!("{} files", self.list.len()));
            if let Some(file) = self.file {
                ui.separator();
                let path = &self.store.index.entries[file].path;
                ui.add(egui::Label::new(path).truncate()).on_hover_text("Click to copy").clicked().then(|| {
                    ui.ctx().copy_text(path.clone());
                });
            }
            if let Some(saving) = &self.saving {
                ui.separator();
                saving.show(ui);
            }
        });
    }

    fn tree(&mut self, ui: &mut egui::Ui) {
        let mut area = egui::ScrollArea::both().auto_shrink(false);
        let step = ROW + ui.spacing().item_spacing.y;
        if std::mem::take(&mut self.scroll_tree) {
            let row = self.rows.iter().position(|&(folder, _)| folder == self.folder);
            let middle = ui.available_height() / 2.0;
            area = area.vertical_scroll_offset((row.unwrap_or(0) as f32 * step - middle).max(0.0));
        }
        let (mut toggled, mut chosen, mut export) = (None, None, None);
        area.show_rows(ui, ROW, self.rows.len(), |ui, range| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            for &(number, depth) in &self.rows[range] {
                let folder = &self.store.folders[number];
                ui.horizontal(|ui| {
                    ui.set_height(ROW);
                    ui.add_space(depth as f32 * INDENT);
                    let is_open = self.open.contains(&number);
                    let sign = match (folder.children.is_empty(), is_open) {
                        (true, _) => "   ",
                        (false, true) => "⏷",
                        (false, false) => "⏵",
                    };
                    if ui.add(egui::Label::new(sign).sense(egui::Sense::click())).clicked() {
                        toggled = Some(number);
                    }
                    let label = ui.selectable_label(self.folder == number, folder.name());
                    if label.double_clicked() {
                        toggled = Some(number);
                    } else if label.clicked() {
                        chosen = Some(number);
                    }
                    label.context_menu(|ui| {
                        if let Some(form) = export_menu(ui, "Export this folder") {
                            export = Some((number, form));
                        }
                    });
                });
            }
        });
        if let Some(folder) = toggled {
            if !self.open.remove(&folder) {
                self.open.insert(folder);
            }
            self.lay_out_tree();
        }
        if let Some(folder) = chosen {
            self.folder = folder;
            self.search.clear();
            self.kind = None;
            self.find();
        }
        if let Some((folder, form)) = export {
            self.export(ui.ctx(), self.store.files_under(folder), form);
        }
    }

    fn export(&mut self, context: &egui::Context, files: Vec<usize>, form: Form) {
        if self.saving.as_ref().is_some_and(Saving::is_running) {
            return;
        }
        self.saving = Some(Saving::start(self.store.clone(), files, form, context));
    }

    fn table(&mut self, ui: &mut egui::Ui) {
        if self.list.len() == 0 {
            ui.centered_and_justified(|ui| {
                ui.weak(match self.list {
                    List::Folder(_) => "No files directly in this folder",
                    List::Found(_) => "Nothing matches",
                })
            });
            return;
        }
        ui.horizontal(|ui| {
            if let Some(form) = export_menu(ui, "Export all listed") {
                let files = (0..self.list.len()).filter_map(|row| self.list.get(row)).collect();
                self.export(&ui.ctx().clone(), files, form);
            }
        });
        let is_search = matches!(self.list, List::Found(_));
        let mut table = TableBuilder::new(ui)
            .striped(true)
            .sense(egui::Sense::click())
            .column(Column::initial(300.0).at_least(120.0).clip(true).resizable(true))
            .column(Column::initial(90.0).clip(true).resizable(true))
            .column(Column::initial(140.0).clip(true).resizable(true))
            .column(Column::initial(70.0).clip(true).resizable(true));
        if is_search {
            table = table.column(Column::remainder().clip(true));
        }
        if std::mem::take(&mut self.scroll_list) {
            let row = self.file.and_then(|file| self.list.row_of(file)).unwrap_or(0);
            table = table.scroll_to_row(row, None);
        }
        let (mut chosen, mut export, mut goto) = (None, None, None);
        let titles = ["Name", "Kind", "Type", "Size", "Folder"];
        table
            .header(ROW, |mut header| {
                for title in &titles[..if is_search { 5 } else { 4 }] {
                    header.col(|ui| {
                        ui.strong(*title);
                    });
                }
            })
            .body(|body| {
                body.rows(ROW, self.list.len(), |mut row| {
                    let Some(file) = self.list.get(row.index()) else { return };
                    let entry = &self.store.index.entries[file];
                    row.set_selected(self.file == Some(file));
                    let mut cell = |text: &str| {
                        row.col(|ui| {
                            ui.add(egui::Label::new(text).selectable(false).truncate());
                        });
                    };
                    cell(entry.name());
                    cell(self.store.kind(entry));
                    cell(self.store.class(entry));
                    cell(&entry.size.map(size_text).unwrap_or_default());
                    if is_search {
                        cell(entry.folder());
                    }
                    let response = row.response();
                    if response.clicked() {
                        chosen = Some(file);
                    }
                    response.context_menu(|ui| {
                        if let Some(form) = export_menu(ui, "Export") {
                            export = Some((file, form));
                        }
                        if ui.button("Copy path").clicked() {
                            ui.ctx().copy_text(entry.path.clone());
                            ui.close_menu();
                        }
                        if is_search && ui.button("Go to folder").clicked() {
                            goto = Some(file);
                            ui.close_menu();
                        }
                    });
                });
            });
        if let Some(file) = chosen {
            self.choose(file);
        }
        if let Some((file, form)) = export {
            self.export(&ui.ctx().clone(), vec![file], form);
        }
        if let Some(file) = goto {
            self.choose(file);
            self.list = List::Folder(0..0);
            self.reveal(file);
        }
    }
}

fn export_menu(ui: &mut egui::Ui, title: &str) -> Option<Form> {
    let mut chosen = None;
    ui.menu_button(title, |ui| {
        for (label, form) in [("Converted (PNG, WAV, GLB, text)", Form::Converted), ("Raw", Form::Raw)] {
            if ui.button(label).clicked() {
                chosen = Some(form);
                ui.close_menu();
            }
        }
    });
    chosen
}

fn size_text(bytes: u32) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.1} KB", bytes as f32 / 1024.0),
        _ => format!("{:.1} MB", bytes as f32 / 1_048_576.0),
    }
}
