use eframe::egui::{self, vec2, Color32, FontId, Painter, Pos2, Shape, Stroke, Visuals};

#[derive(Clone, Copy)]
pub struct Palette {
    pub app: Color32,
    pub bar: Color32,
    pub canvas: Color32,
    pub grid: Color32,
    pub surface: Color32,
    pub glass_well: Color32,
    pub glass_well_hover: Color32,
    pub glass_border: Color32,
    pub glass_recessed: Color32,
    pub glass_divider: Color32,
    pub glass_seg_track: Color32,
    pub glass_seg_active: Color32,
    pub glass_button: Color32,
    pub quota_track: Color32,
    pub hover: Color32,
    pub selection: Color32,
    pub accent: Color32,
    pub switch_on: Color32,
    pub on_accent: Color32,
    pub border: Color32,
    pub text: Color32,
    pub secondary: Color32,
    pub muted: Color32,
    pub warning: Color32,
    pub destructive: Color32,
    pub project_cover: Color32,
    pub project_ink: Color32,
}

impl Palette {
    pub fn from_visuals(visuals: &Visuals) -> Self {
        let rgb = |dark: [u8; 3], light: [u8; 3]| {
            let [r, g, b] = if visuals.dark_mode { dark } else { light };
            Color32::from_rgb(r, g, b)
        };
        let accent = rgb([88, 166, 255], [0, 112, 240]);
        let text = rgb([244, 245, 247], [36, 37, 41]);
        let material = |dark, light| if visuals.dark_mode { dark } else { light };
        // Glow blends premultiplied sRGB channels in its gamma-space framebuffer.
        let white = |alpha| Color32::WHITE.gamma_multiply_u8(alpha);
        let black = Color32::from_black_alpha;
        Self {
            app: rgb([20, 21, 25], [238, 240, 245]),
            bar: rgb([24, 25, 29], [248, 249, 252]),
            canvas: rgb([18, 19, 22], [245, 246, 249]),
            grid: rgb([38, 40, 46], [212, 216, 224]),
            surface: rgb([30, 32, 37], [255, 255, 255]),
            glass_well: material(white(15), white(168)),
            glass_well_hover: material(white(24), white(218)),
            glass_border: material(white(22), black(18)),
            glass_recessed: material(black(62), black(12)),
            glass_divider: material(white(20), black(18)),
            glass_seg_track: material(white(19), black(15)),
            glass_seg_active: material(black(168), white(218)),
            glass_button: material(white(20), white(160)),
            quota_track: material(text.gamma_multiply(0.14), black(26)),
            hover: rgb([38, 40, 47], [242, 244, 248]),
            selection: material(white(24), black(18)),
            accent,
            switch_on: rgb([48, 124, 255], [0, 122, 255]),
            on_accent: Color32::WHITE,
            border: rgb([48, 50, 58], [218, 221, 228]),
            text,
            secondary: rgb([176, 180, 189], [92, 95, 104]),
            muted: rgb([134, 138, 148], [130, 134, 144]),
            warning: rgb([245, 185, 81], [194, 118, 12]),
            destructive: rgb([255, 145, 141], [174, 46, 43]),
            project_cover: rgb([28, 38, 52], [230, 238, 250]),
            project_ink: rgb([142, 188, 245], [38, 102, 184]),
        }
    }

    pub fn interaction(
        self,
        painter: &Painter,
        button: &egui::Response,
        face: egui::Rect,
        radius: u8,
        background_highlighted: bool,
    ) {
        let opacity = if button.is_pointer_button_down_on() {
            0.17
        } else if button.has_focus() {
            0.12
        } else if button.hovered() && !background_highlighted {
            0.065
        } else {
            return;
        };
        painter.rect_filled(face, radius, self.text.gamma_multiply(opacity));
    }
}

pub fn title_family(dark: bool) -> egui::FontFamily {
    egui::FontFamily::Name(if dark { "title" } else { "light-title" }.into())
}

pub fn title_font(ui: &egui::Ui, size: f32) -> FontId {
    FontId::new(size, title_family(ui.visuals().dark_mode))
}

pub fn configure(ctx: &egui::Context) {
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        ctx.style_mut_of(theme, |style| {
            for (role, font) in [
                (
                    egui::TextStyle::Heading,
                    FontId::new(20.0, title_family(style.visuals.dark_mode)),
                ),
                (egui::TextStyle::Body, FontId::proportional(14.0)),
                (egui::TextStyle::Button, FontId::proportional(14.0)),
                (egui::TextStyle::Small, FontId::proportional(12.0)),
            ] {
                style.text_styles.insert(role, font);
            }
            style.spacing.menu_margin = egui::Margin::same(6);
            style.spacing.button_padding = vec2(9.0, 4.0);
            style.spacing.scroll.floating = true;
            style.spacing.scroll.floating_width = 3.0;
            style.spacing.scroll.bar_width = 7.0;
            let visuals = &mut style.visuals;
            let colors = Palette::from_visuals(visuals);
            visuals.window_fill = colors.surface;
            visuals.window_stroke = Stroke::new(1.0_f32, colors.border);
            visuals.window_corner_radius = 14.into();
            visuals.menu_corner_radius = 12.into();
            visuals.popup_shadow = egui::epaint::Shadow {
                offset: [0, 4],
                blur: 16,
                spread: 0,
                color: Color32::from_black_alpha(if visuals.dark_mode { 80 } else { 38 }),
            };
            visuals.panel_fill = colors.bar;
            visuals.hyperlink_color = colors.accent;
            visuals.selection.bg_fill = colors.accent.gamma_multiply(0.32);
            // egui also uses this stroke's color for the text of selected menu items.
            visuals.selection.stroke = Stroke::new(0.0_f32, colors.accent);
            visuals.text_cursor.stroke = Stroke::new(1.5_f32, colors.accent);
            visuals.extreme_bg_color = colors.canvas;
            visuals.faint_bg_color = colors.app;
            visuals.widgets.noninteractive.fg_stroke.color = colors.text;
            visuals.widgets.noninteractive.bg_stroke.color = colors.border;
            visuals.widgets.inactive.fg_stroke.color = colors.secondary;
            for (state, fill) in [
                (&mut visuals.widgets.hovered, colors.hover),
                (&mut visuals.widgets.active, colors.selection),
                (&mut visuals.widgets.open, colors.selection),
            ] {
                state.weak_bg_fill = fill;
                state.bg_stroke = Stroke::NONE;
                state.fg_stroke.color = colors.text;
                state.corner_radius = 7.into();
                state.expansion = 0.0;
            }
        });
    }
    sync_window_theme(ctx);
}

pub fn sync_window_theme(ctx: &egui::Context) {
    let native = match ctx.options(|o| o.theme_preference) {
        egui::ThemePreference::System => egui::SystemTheme::SystemDefault,
        egui::ThemePreference::Light => egui::SystemTheme::Light,
        egui::ThemePreference::Dark => egui::SystemTheme::Dark,
    };
    ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(native));
}

pub fn project_folder(painter: &Painter, center: Pos2, scale: f32, ink: Color32) {
    let pt = |x, y| center + vec2(x, y) * scale;
    painter.add(Shape::closed_line(
        vec![
            pt(-15.0, -8.0),
            pt(-13.0, -10.0),
            pt(-5.0, -10.0),
            pt(-1.0, -6.0),
            pt(12.0, -6.0),
            pt(15.0, -3.0),
            pt(15.0, 9.0),
            pt(13.0, 11.0),
            pt(-13.0, 11.0),
            pt(-15.0, 9.0),
        ],
        Stroke::new(1.9 * scale, ink),
    ));
}
