//! The model viewer: drag to turn, scroll to zoom, right drag to move.
use std::sync::{Arc, Mutex};

use eframe::egui_glow;
use eframe::glow::{self, HasContext};
use eframe::egui;
use glam::{Mat4, Vec3};

use crate::mesh::Shape;

const VERTEX_FLOATS: usize = 6; // position, normal
const FIELD_OF_VIEW: f32 = 0.7;
const TURN_SPEED: f32 = 0.01;
const ZOOM_SPEED: f32 = 0.0015;

const VERTEX_CODE: &str = "#version 330 core
layout(location = 0) in vec3 position;
layout(location = 1) in vec3 normal;
uniform mat4 view;
out vec3 way;
void main() { gl_Position = view * vec4(position, 1.0); way = normal; }";

const PIXEL_CODE: &str = "#version 330 core
in vec3 way;
uniform vec3 colour;
uniform vec3 eye;
out vec4 shade;
void main() {
    vec3 n = normalize(way + vec3(0.00001));
    float key = abs(dot(n, normalize(eye + vec3(0.3, 0.5, 0.0))));
    float sky = 0.5 + 0.5 * n.y;
    shade = vec4(colour * (0.18 + 0.65 * key + 0.17 * sky), 1.0);
}";

/// Colours that tell a model's sections apart.
const COLOURS: [[f32; 3]; 8] = [
    [0.78, 0.78, 0.80],
    [0.55, 0.70, 0.85],
    [0.87, 0.70, 0.50],
    [0.62, 0.80, 0.60],
    [0.83, 0.60, 0.62],
    [0.72, 0.64, 0.85],
    [0.83, 0.82, 0.55],
    [0.55, 0.80, 0.80],
];

struct Part {
    array: glow::VertexArray,
    buffers: [glow::Buffer; 2],
    count: i32,
}

#[derive(Default)]
struct Drawing {
    program: Option<glow::Program>,
    parts: Vec<Part>,
    /// Geometry waiting to be sent to the graphics card.
    fresh: Option<Vec<(Vec<f32>, Vec<u32>)>>,
    error: Option<String>,
}

pub struct Scene {
    drawing: Arc<Mutex<Drawing>>,
    hidden: Vec<bool>,
    centre: Vec3,
    size: f32,
    turn: f32,
    tilt: f32,
    zoom: f32,
    shift: Vec3,
    pub wire: bool,
}

impl Scene {
    pub fn new() -> Scene {
        Scene {
            drawing: Arc::default(),
            hidden: Vec::new(),
            centre: Vec3::ZERO,
            size: 1.0,
            turn: 0.6,
            tilt: 0.25,
            zoom: 1.0,
            shift: Vec3::ZERO,
            wire: false,
        }
    }

    pub fn set(&mut self, shapes: &[Shape]) {
        let points = || shapes.iter().flat_map(|s| &s.positions).map(|&p| Vec3::from(p));
        let low = points().fold(Vec3::MAX, Vec3::min);
        let high = points().fold(Vec3::MIN, Vec3::max);
        if low.is_finite() && high.is_finite() && low.x <= high.x {
            self.centre = (low + high) / 2.0;
            self.size = (high - low).length().max(1e-4);
        }
        self.hidden = vec![false; shapes.len()];
        let fresh = shapes.iter().map(|shape| {
            let rows = shape.positions.iter().zip(&shape.normals);
            (rows.flat_map(|(p, n)| [p[0], p[1], p[2], n[0], n[1], n[2]]).collect(), shape.indices.clone())
        });
        self.lock().fresh = Some(fresh.collect());
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Drawing> {
        self.drawing.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn hidden(&mut self, section: usize) -> Option<&mut bool> {
        self.hidden.get_mut(section)
    }

    pub fn colour(section: usize) -> egui::Color32 {
        let [r, g, b] = COLOURS[section % COLOURS.len()].map(|c| (c * 255.0) as u8);
        egui::Color32::from_rgb(r, g, b)
    }

    fn eye(&self) -> Vec3 {
        let flat = self.tilt.cos();
        Vec3::new(flat * self.turn.sin(), self.tilt.sin(), flat * self.turn.cos())
    }

    fn steer(&mut self, ui: &egui::Ui, response: &egui::Response) {
        let drag = response.drag_delta();
        if response.dragged_by(egui::PointerButton::Primary) {
            self.turn -= drag.x * TURN_SPEED;
            self.tilt = (self.tilt + drag.y * TURN_SPEED).clamp(-1.5, 1.5);
        } else if response.dragged() {
            let eye = self.eye();
            let right = Vec3::Y.cross(eye).normalize_or_zero();
            let scale = self.size * self.zoom / response.rect.height().max(1.0);
            self.shift += (eye.cross(right) * drag.y - right * drag.x) * scale;
        }
        if response.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            self.zoom = (self.zoom * (-scroll * ZOOM_SPEED).exp()).clamp(0.02, 10.0);
        }
        if response.double_clicked() {
            self.zoom = 1.0;
            self.shift = Vec3::ZERO;
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui) {
        let size = ui.available_size().max(egui::vec2(64.0, 64.0));
        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
        self.steer(ui, &response);
        let eye = self.eye();
        let away = self.size * self.zoom * 1.5;
        let aim = self.centre + self.shift;
        let lens = Mat4::perspective_rh_gl(
            FIELD_OF_VIEW,
            rect.width() / rect.height(),
            away * 0.01,
            away + self.size * 4.0,
        );
        let view = lens * Mat4::look_at_rh(aim + eye * away, aim, Vec3::Y);
        let (drawing, hidden, wire) = (self.drawing.clone(), self.hidden.clone(), self.wire);
        let draw = move |_: egui::PaintCallbackInfo, painter: &egui_glow::Painter| {
            let mut drawing = drawing.lock().unwrap_or_else(|e| e.into_inner());
            if let Err(error) = drawing.draw(painter.gl(), view, eye, &hidden, wire) {
                drawing.error = Some(error);
            }
        };
        ui.painter().rect_filled(rect, 0.0, egui::Color32::from_gray(28));
        ui.painter().add(egui::PaintCallback { rect, callback: Arc::new(egui_glow::CallbackFn::new(draw)) });
        if let Some(error) = &self.lock().error {
            ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, error, egui::FontId::default(), egui::Color32::LIGHT_RED);
        }
    }
}

impl Drawing {
    // every call here is a plain OpenGL call on the window's own context
    fn draw(&mut self, gl: &glow::Context, view: Mat4, eye: Vec3, hidden: &[bool], wire: bool) -> Result<(), String> {
        let program = match self.program {
            Some(program) => program,
            None => *self.program.insert(compile(gl)?),
        };
        if let Some(fresh) = self.fresh.take() {
            self.clear(gl);
            for (vertices, indices) in fresh {
                self.parts.push(upload(gl, &vertices, &indices)?);
            }
        }
        unsafe {
            gl.enable(glow::DEPTH_TEST);
            gl.depth_mask(true);
            gl.clear_depth_f32(1.0);
            gl.clear(glow::DEPTH_BUFFER_BIT);
            gl.disable(glow::CULL_FACE);
            gl.disable(glow::BLEND);
            gl.use_program(Some(program));
            if wire {
                gl.polygon_mode(glow::FRONT_AND_BACK, glow::LINE);
            }
            let place = |name| gl.get_uniform_location(program, name);
            gl.uniform_matrix_4_f32_slice(place("view").as_ref(), false, &view.to_cols_array());
            gl.uniform_3_f32(place("eye").as_ref(), eye.x, eye.y, eye.z);
            for (i, part) in self.parts.iter().enumerate() {
                if hidden.get(i) == Some(&true) {
                    continue;
                }
                let [r, g, b] = COLOURS[i % COLOURS.len()];
                gl.uniform_3_f32(place("colour").as_ref(), r, g, b);
                gl.bind_vertex_array(Some(part.array));
                gl.draw_elements(glow::TRIANGLES, part.count, glow::UNSIGNED_INT, 0);
            }
            gl.bind_vertex_array(None);
            gl.polygon_mode(glow::FRONT_AND_BACK, glow::FILL);
            gl.disable(glow::DEPTH_TEST);
            gl.enable(glow::BLEND);
        }
        Ok(())
    }

    fn clear(&mut self, gl: &glow::Context) {
        for part in self.parts.drain(..) {
            unsafe {
                gl.delete_vertex_array(part.array);
                for buffer in part.buffers {
                    gl.delete_buffer(buffer);
                }
            }
        }
    }
}

fn compile(gl: &glow::Context) -> Result<glow::Program, String> {
    unsafe {
        let program = gl.create_program()?;
        for (kind, code) in [(glow::VERTEX_SHADER, VERTEX_CODE), (glow::FRAGMENT_SHADER, PIXEL_CODE)] {
            let shader = gl.create_shader(kind)?;
            gl.shader_source(shader, code);
            gl.compile_shader(shader);
            if !gl.get_shader_compile_status(shader) {
                return Err(gl.get_shader_info_log(shader));
            }
            gl.attach_shader(program, shader);
            gl.delete_shader(shader);
        }
        gl.link_program(program);
        if !gl.get_program_link_status(program) {
            return Err(gl.get_program_info_log(program));
        }
        Ok(program)
    }
}

fn upload(gl: &glow::Context, vertices: &[f32], indices: &[u32]) -> Result<Part, String> {
    unsafe {
        let array = gl.create_vertex_array()?;
        let buffers = [gl.create_buffer()?, gl.create_buffer()?];
        gl.bind_vertex_array(Some(array));
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffers[0]));
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytemuck::cast_slice(vertices), glow::STATIC_DRAW);
        gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(buffers[1]));
        gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, bytemuck::cast_slice(indices), glow::STATIC_DRAW);
        for slot in 0..2 {
            gl.enable_vertex_attrib_array(slot);
            gl.vertex_attrib_pointer_f32(slot, 3, glow::FLOAT, false, 4 * VERTEX_FLOATS as i32, 12 * slot as i32);
        }
        gl.bind_vertex_array(None);
        Ok(Part { array, buffers, count: indices.len() as i32 })
    }
}
