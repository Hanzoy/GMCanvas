use eframe::egui::{emath::GuiRounding, epaint::Mesh, pos2, Color32, Pos2, Rect, Vec2};

const GRID_STEP: f64 = 24.0;

#[derive(Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Viewport {
    center: [f64; 2],
    zoom: f64,
}

impl Default for Viewport {
    fn default() -> Self {
        Self {
            center: [0.0, 0.0],
            zoom: 1.0,
        }
    }
}

impl Viewport {
    pub fn set_center(&mut self, center: [f64; 2]) {
        self.center = center;
    }

    pub fn zoom(&self) -> f64 {
        self.zoom
    }

    pub fn world_to_screen(&self, point: [f64; 2], board: Rect) -> Pos2 {
        board.center()
            + eframe::egui::vec2(
                ((point[0] - self.center[0]) * self.zoom) as f32,
                ((point[1] - self.center[1]) * self.zoom) as f32,
            )
    }

    pub fn screen_to_world(&self, point: Pos2, board: Rect) -> [f64; 2] {
        let offset = point - board.center();
        [
            self.center[0] + f64::from(offset.x) / self.zoom,
            self.center[1] + f64::from(offset.y) / self.zoom,
        ]
    }

    pub fn pan(&mut self, delta: Vec2) {
        self.center[0] -= f64::from(delta.x) / self.zoom;
        self.center[1] -= f64::from(delta.y) / self.zoom;
    }

    pub fn zoom_step(&mut self, factor: f64, anchor: Pos2, rect: Rect) {
        let next = self.zoom * factor;
        // A wheel step can straddle 100% or end just short due to f32 input rounding.
        let crosses_normal =
            (self.zoom < 1.0 && next >= 1.0 - 1e-6) || (self.zoom > 1.0 && next <= 1.0 + 1e-6);
        self.zoom_to(if crosses_normal { 1.0 } else { next }, anchor, rect);
    }

    pub fn zoom_to(&mut self, zoom: f64, anchor: Pos2, rect: Rect) {
        let next = zoom.clamp(0.1, 2.0);
        let offset = anchor - rect.center();
        // Keep the world position under the anchor fixed as the scale changes.
        let shift = self.zoom.recip() - next.recip();
        self.center[0] += f64::from(offset.x) * shift;
        self.center[1] += f64::from(offset.y) * shift;
        self.zoom = next;
    }

    pub fn grid(&self, board: Rect, pixels_per_point: f32, color: Color32) -> Mesh {
        let origin_x = f64::from(board.center().x) - self.center[0] * self.zoom;
        let origin_y = f64::from(board.center().y) - self.center[1] * self.zoom;
        let mut spacing = GRID_STEP * self.zoom;
        // At low zoom draw every second (then fourth, etc.) world grid point.
        while spacing < 14.0 {
            spacing *= 2.0;
        }

        let left = f64::from(board.left());
        let top = f64::from(board.top());
        let first_x = left + (origin_x - left).rem_euclid(spacing);
        let mut y = top + (origin_y - top).rem_euclid(spacing);
        let mut dots = Mesh::default();
        while y <= f64::from(board.bottom()) {
            let mut x = first_x;
            while x <= f64::from(board.right()) {
                let pixel = pos2(x as f32, y as f32).round_to_pixels(pixels_per_point);
                let dot = Rect::from_min_size(pixel, Vec2::splat(1.0));
                dots.add_colored_rect(dot, color);
                x += spacing;
            }
            y += spacing;
        }
        dots
    }
}
