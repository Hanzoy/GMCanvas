use eframe::{
    egui,
    egui_glow::{CallbackFn, ShaderVersion},
    glow::{self, HasContext as _},
};
use std::sync::{Arc, Mutex};

pub fn surface(ui: &egui::Ui, rect: egui::Rect, radius: u8, glass: Option<&Glass>) {
    let painter = ui.painter();
    if let Some(glass) = glass {
        glass.paint_lens(
            painter,
            rect,
            f32::from(radius),
            ui.visuals().dark_mode,
            0.0,
        );
    } else {
        let colors = crate::theme::Palette::from_visuals(ui.visuals());
        painter.add(
            ui.visuals()
                .popup_shadow
                .as_shape(rect, radius)
                .with_round_to_pixels(false),
        );
        painter.add(
            egui::epaint::RectShape::new(
                rect,
                radius,
                colors.surface,
                egui::Stroke::new(1.0_f32, colors.border),
                egui::StrokeKind::Inside,
            )
            .with_round_to_pixels(false),
        );
    }
}

pub fn droplet(ui: &egui::Ui, rect: egui::Rect, radius: f32, energy: f32, glass: Option<&Glass>) {
    if energy <= 0.004 {
        return;
    }
    if let Some(glass) = glass {
        glass.paint_lens(
            ui.painter(),
            rect,
            radius,
            ui.visuals().dark_mode,
            energy.clamp(0.0, 1.0),
        );
    }
}

const VERTEX: &str = "
void main() {
    vec2 position = vec2(gl_VertexID == 1 ? 3.0 : -1.0, gl_VertexID == 2 ? 3.0 : -1.0);
    gl_Position = vec4(position, 0.0, 1.0);
}";

pub struct Glass {
    gpu: Arc<Mutex<Option<Lens>>>,
    clear: bool,
}

#[derive(Clone, Copy)]
struct Appearance {
    dark: bool,
    clear: bool,
    lens_energy: f32,
}

impl Glass {
    pub fn new(gl: &glow::Context) -> Option<Self> {
        // eframe supplies its current context at creation and during the paint callback.
        Some(Self {
            gpu: Arc::new(Mutex::new(Some(unsafe { Lens::new(gl) }?))),
            clear: true,
        })
    }

    pub fn set_clear(&mut self, clear: bool) {
        self.clear = clear;
    }

    fn paint_lens(
        &self,
        painter: &egui::Painter,
        surface: egui::Rect,
        radius: f32,
        dark: bool,
        lens_energy: f32,
    ) {
        let gpu = Arc::clone(&self.gpu);
        let pointer = painter.ctx().pointer_hover_pos();
        let appearance = Appearance {
            dark,
            clear: self.clear,
            lens_energy,
        };
        painter.add(egui::PaintCallback {
            rect: surface.expand(12.0),
            callback: Arc::new(CallbackFn::new(move |info, painter| {
                if let Some(lens) = gpu.lock().unwrap().as_mut() {
                    unsafe { lens.draw(painter.gl(), info, surface, radius, pointer, appearance) };
                }
            })),
        });
    }

    pub fn destroy(&mut self, gl: &glow::Context) {
        if let Some(lens) = self.gpu.lock().unwrap().take() {
            unsafe {
                gl.delete_framebuffer(lens.blur_target);
                gl.delete_texture(lens.filtered);
                gl.delete_texture(lens.texture);
                gl.delete_vertex_array(lens.vao);
                gl.delete_program(lens.program);
            }
        }
    }
}

struct Lens {
    program: glow::Program,
    vao: glow::VertexArray,
    texture: glow::Texture,
    filtered: glow::Texture,
    blur_target: glow::Framebuffer,
    allocated: [i32; 2],
    backdrop: Option<glow::UniformLocation>,
    capture: Option<glow::UniformLocation>,
    panel: Option<glow::UniformLocation>,
    pointer: Option<glow::UniformLocation>,
    scale: Option<glow::UniformLocation>,
    radius: Option<glow::UniformLocation>,
    dark_mode: Option<glow::UniformLocation>,
    clear_glass: Option<glow::UniformLocation>,
    lens_energy: Option<glow::UniformLocation>,
    horizontal_pass: Option<glow::UniformLocation>,
}

impl Lens {
    unsafe fn new(gl: &glow::Context) -> Option<Self> {
        let version = ShaderVersion::get(gl);
        if !version.is_new_shader_interface() {
            return None;
        }
        let prefix = if version.is_embedded() {
            "#version 300 es\nprecision highp float;\nprecision highp int;\n"
        } else {
            "#version 140\n"
        };
        let program = gl.create_program().ok()?;
        for (kind, body) in [
            (glow::VERTEX_SHADER, VERTEX),
            (glow::FRAGMENT_SHADER, include_str!("glass.frag")),
        ] {
            let Ok(shader) = gl.create_shader(kind) else {
                gl.delete_program(program);
                return None;
            };
            gl.shader_source(shader, &format!("{prefix}{body}"));
            gl.compile_shader(shader);
            if !gl.get_shader_compile_status(shader) {
                eprintln!("Glass shader: {}", gl.get_shader_info_log(shader));
                gl.delete_shader(shader);
                gl.delete_program(program);
                return None;
            }
            gl.attach_shader(program, shader);
            gl.delete_shader(shader);
        }
        gl.link_program(program);
        if !gl.get_program_link_status(program) {
            eprintln!("Glass program: {}", gl.get_program_info_log(program));
            gl.delete_program(program);
            return None;
        }
        let Ok(vao) = gl.create_vertex_array() else {
            gl.delete_program(program);
            return None;
        };
        let Ok(texture) = gl.create_texture() else {
            gl.delete_vertex_array(vao);
            gl.delete_program(program);
            return None;
        };
        let Ok(filtered) = gl.create_texture() else {
            gl.delete_texture(texture);
            gl.delete_vertex_array(vao);
            gl.delete_program(program);
            return None;
        };
        let Ok(blur_target) = gl.create_framebuffer() else {
            gl.delete_texture(filtered);
            gl.delete_texture(texture);
            gl.delete_vertex_array(vao);
            gl.delete_program(program);
            return None;
        };
        Some(Self {
            program,
            vao,
            texture,
            filtered,
            blur_target,
            allocated: [0, 0],
            backdrop: gl.get_uniform_location(program, "backdrop"),
            capture: gl.get_uniform_location(program, "capture"),
            panel: gl.get_uniform_location(program, "panel"),
            pointer: gl.get_uniform_location(program, "pointer"),
            scale: gl.get_uniform_location(program, "scale"),
            radius: gl.get_uniform_location(program, "radius"),
            dark_mode: gl.get_uniform_location(program, "dark_mode"),
            clear_glass: gl.get_uniform_location(program, "clear_glass"),
            lens_energy: gl.get_uniform_location(program, "lens_energy"),
            horizontal_pass: gl.get_uniform_location(program, "horizontal_pass"),
        })
    }

    unsafe fn draw(
        &mut self,
        gl: &glow::Context,
        info: egui::PaintCallbackInfo,
        surface: egui::Rect,
        radius: f32,
        pointer: Option<egui::Pos2>,
        appearance: Appearance,
    ) {
        let viewport = info.viewport_in_pixels();
        let scale = info.pixels_per_point;
        let pad = (12.0 * scale).ceil() as i32;
        let x = (viewport.left_px - pad).max(0);
        let y = (viewport.from_bottom_px - pad).max(0);
        let width =
            (viewport.left_px + viewport.width_px + pad).min(info.screen_size_px[0] as i32) - x;
        let height = (viewport.from_bottom_px + viewport.height_px + pad)
            .min(info.screen_size_px[1] as i32)
            - y;
        if width <= 0 || height <= 0 {
            return;
        }

        let old_program = gl.get_parameter_program(glow::CURRENT_PROGRAM);
        let old_vao = gl.get_parameter_vertex_array(glow::VERTEX_ARRAY_BINDING);
        let old_texture = gl.get_parameter_texture(glow::TEXTURE_BINDING_2D);
        let unit = gl.get_parameter_i32(glow::ACTIVE_TEXTURE) - glow::TEXTURE0 as i32;

        if width > self.allocated[0] || height > self.allocated[1] {
            // Grow in tiles so a resize drag reuses storage on most frames.
            self.allocated = [
                self.allocated[0].max((width + 63) / 64 * 64),
                self.allocated[1].max((height + 63) / 64 * 64),
            ];
            for texture in [self.texture, self.filtered] {
                gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                gl.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    glow::RGBA8 as i32,
                    self.allocated[0],
                    self.allocated[1],
                    0,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(None),
                );
                for (parameter, value) in [
                    (glow::TEXTURE_MIN_FILTER, glow::LINEAR),
                    (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
                    (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                    (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
                ] {
                    gl.tex_parameter_i32(glow::TEXTURE_2D, parameter, value as i32);
                }
            }
        }

        gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));
        let read_buffer = gl.get_parameter_framebuffer(glow::READ_FRAMEBUFFER_BINDING);
        let draw_buffer = gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING);
        if read_buffer != draw_buffer {
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, draw_buffer);
        }
        gl.copy_tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, x, y, width, height);
        if read_buffer != draw_buffer {
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, read_buffer);
        }
        gl.use_program(Some(self.program));
        gl.bind_vertex_array(Some(self.vao));
        gl.uniform_1_i32(self.backdrop.as_ref(), unit);
        gl.uniform_4_f32(
            self.capture.as_ref(),
            x as f32,
            y as f32,
            width as f32,
            height as f32,
        );
        gl.uniform_4_f32(
            self.panel.as_ref(),
            surface.left() * scale,
            info.screen_size_px[1] as f32 - surface.bottom() * scale,
            surface.width() * scale,
            surface.height() * scale,
        );
        let pointer = pointer.map_or([-1.0e5, -1.0e5], |p| {
            [p.x * scale, info.screen_size_px[1] as f32 - p.y * scale]
        });
        gl.uniform_2_f32(self.pointer.as_ref(), pointer[0], pointer[1]);
        gl.uniform_1_f32(self.scale.as_ref(), scale);
        gl.uniform_1_f32(self.radius.as_ref(), radius);
        gl.uniform_1_f32(self.dark_mode.as_ref(), f32::from(appearance.dark));
        gl.uniform_1_i32(self.clear_glass.as_ref(), i32::from(appearance.clear));
        gl.uniform_1_f32(self.lens_energy.as_ref(), appearance.lens_energy);

        if appearance.lens_energy == 0.0 {
            // The blur pass uses texture-local coordinates. Only the final
            // composite uses egui's window-space viewport and scissor.
            let scissor = gl.is_enabled(glow::SCISSOR_TEST);
            gl.disable(glow::SCISSOR_TEST);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(self.blur_target));
            gl.framebuffer_texture_2d(
                glow::DRAW_FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(self.filtered),
                0,
            );
            gl.viewport(0, 0, width, height);
            gl.uniform_1_i32(self.horizontal_pass.as_ref(), 1);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);

            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, draw_buffer);
            if scissor {
                gl.enable(glow::SCISSOR_TEST);
            }
            gl.viewport(
                viewport.left_px,
                viewport.from_bottom_px,
                viewport.width_px,
                viewport.height_px,
            );
            gl.bind_texture(glow::TEXTURE_2D, Some(self.filtered));
        }
        // A droplet samples the original capture, including the labels immediately
        // beneath it, in one draw directly into the callback's framebuffer.
        gl.uniform_1_i32(self.horizontal_pass.as_ref(), 0);
        gl.draw_arrays(glow::TRIANGLES, 0, 3);

        gl.bind_vertex_array(old_vao);
        gl.bind_texture(glow::TEXTURE_2D, old_texture);
        gl.use_program(old_program);
    }
}
