use eframe::egui::{
    Color32, ColorImage, Context, IconData, TextureHandle, TextureId, TextureOptions,
};
use image::{imageops, GrayImage, Luma};
use std::collections::HashMap;

pub const SIZE: f32 = 34.0;

pub struct SidebarLogo {
    mask: GrayImage,
    textures: HashMap<u32, TextureHandle>,
}

impl SidebarLogo {
    pub fn new(icon: &IconData) -> Self {
        // The launcher tile has extra padding around the standalone controller mark.
        let inset_x = icon.width / 8;
        let inset_y = icon.height / 8;
        let width = icon.width - 2 * inset_x;
        let height = icon.height - 2 * inset_y;
        let mask = GrayImage::from_fn(width, height, |x, y| {
            let offset = 4 * ((y + inset_y) * icon.width + x + inset_x) as usize;
            let rgba = &icon.rgba[offset..offset + 4];
            let luma = 0.2126 * f32::from(rgba[0])
                + 0.7152 * f32::from(rgba[1])
                + 0.0722 * f32::from(rgba[2]);
            // The dark purple tile is below 16 and the near-white mark reaches 246.
            let coverage = (luma * f32::from(rgba[3]) / 255.0 - 16.0) / (246.0 - 16.0);
            Luma([(coverage.clamp(0.0, 1.0) * 255.0).round() as u8])
        });
        Self {
            mask,
            textures: HashMap::new(),
        }
    }

    pub fn texture(&mut self, ctx: &Context) -> TextureId {
        self.texture_at_size(ctx, SIZE)
    }

    pub fn texture_at_size(&mut self, ctx: &Context, points: f32) -> TextureId {
        let side = (points * ctx.pixels_per_point()).round().max(1.0) as u32;
        let size = [side as usize; 2];
        if let Some(texture) = self.textures.get(&side) {
            return texture.id();
        }

        let mask = imageops::resize(&self.mask, side, side, imageops::FilterType::CatmullRom);
        let image = ColorImage {
            size,
            // egui multiplies the tint in gamma space. Give each channel the same coverage.
            pixels: mask
                .into_raw()
                .into_iter()
                .map(|a| Color32::from_rgba_premultiplied(a, a, a, a))
                .collect(),
        };
        let texture = ctx.load_texture("gmcanvas_logo", image, TextureOptions::LINEAR);
        let id = texture.id();
        self.textures.insert(side, texture);
        id
    }
}
