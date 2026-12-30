use super::{widgets, Palette, Symbol};
use crate::attachments;
use eframe::egui::{
    self, vec2, Align, Align2, Context, CursorIcon, Id, Key, Layout, Rect, ScrollArea, Sense,
    Stroke, StrokeKind, TextureHandle, Ui, UiBuilder, Vec2, WidgetInfo, WidgetType,
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

pub(super) const DRAFT_HEIGHT: f32 = 62.0;
const GAP: f32 = 8.0;

// Keep only visible textures. Opening a preview requests a separate, larger copy.
type Texture = Arc<OnceLock<Option<TextureHandle>>>;
type Textures = egui::cache::FramePublisher<Id, Texture>;

fn thumbnail_texture(ctx: &Context, path: &Path) -> Texture {
    let key = Id::new(path);
    let cached = ctx.memory_mut(|m| m.caches.cache::<Textures>().get(&key).cloned());
    let handle = cached.unwrap_or_else(|| load_texture(ctx, path, 640));
    ctx.memory_mut(|m| m.caches.cache::<Textures>().set(key, handle.clone()));
    handle
}

fn load_texture(ctx: &Context, path: &Path, limit: usize) -> Texture {
    let handle = Texture::default();
    let output = handle.clone();
    let ctx = ctx.clone();
    let path = path.to_owned();
    std::thread::spawn(move || {
        let limit = ctx.input(|i| i.max_texture_side).min(limit) as u32;
        let loaded = image::open(path).ok().map(|mut image| {
            if image.width().max(image.height()) > limit {
                image = image.thumbnail(limit, limit);
            }
            let size = [image.width() as usize, image.height() as usize];
            let pixels = egui::ColorImage::from_rgba_unmultiplied(size, &image.into_rgba8());
            ctx.load_texture("chat-image", pixels, egui::TextureOptions::LINEAR)
        });
        let _ = output.set(loaded);
        ctx.request_repaint();
    });
    handle
}

// Reserve the same space before and after decoding, even when scrolling back through old turns.
#[derive(Default)]
struct Dimensions;

impl egui::cache::ComputerMut<&Path, Vec2> for Dimensions {
    fn compute(&mut self, path: &Path) -> Vec2 {
        let (w, h) = image::image_dimensions(path).unwrap_or((144, 80));
        vec2(w as f32, h as f32)
    }
}

pub(super) fn fitted(ctx: &Context, path: &Path, bounds: Vec2, min_long_side: f32) -> Vec2 {
    let size = ctx.memory_mut(|m| {
        m.caches
            .cache::<egui::cache::FrameCache<Vec2, Dimensions>>()
            .get(path)
    });
    let scale = (min_long_side / size.max_elem()).max(1.0);
    size * (bounds / size).min_elem().min(scale)
}

#[derive(Clone)]
struct ImageView {
    path: PathBuf,
    focus: Id,
    source: Rect,
    last_frame: f64,
    phase: f32,
    closing: bool,
    detail: Option<Texture>,
    zoom: f32,
    offset: Vec2,
}

pub(super) fn open_preview(ui: &Ui, tile: Rect, path: &Path, focus: Id) {
    crate::diagnostics::event("preview opening");
    let ctx = ui.ctx();
    let view = ImageView {
        path: path.to_owned(),
        focus,
        source: ctx
            .layer_transform_to_global(ui.layer_id())
            .unwrap_or_default()
            * tile,
        last_frame: ctx.input(|i| i.time),
        phase: 0.0,
        closing: false,
        detail: None,
        zoom: 1.0,
        offset: Vec2::ZERO,
    };
    ctx.data_mut(|d| d.insert_temp(Id::new("image-preview"), view));
    ctx.request_repaint();
}

pub(super) fn adjust_preview(
    ctx: &Context,
    zoom: Option<f64>,
    offset: Option<[f64; 2]>,
    close: bool,
) -> Result<(), String> {
    ctx.data_mut(|d| {
        let id = Id::new("image-preview");
        let mut view = d.get_temp::<ImageView>(id).ok_or("未打开图片预览")?;
        if let Some(zoom) = zoom {
            view.zoom = zoom.clamp(0.1, 16.0) as f32;
        }
        if let Some([x, y]) = offset {
            view.offset = vec2(x as f32, y as f32);
        }
        view.closing = close;
        d.insert_temp(id, view);
        Ok(())
    })
}

// Only a widget built in the return pass can reclaim focus. A saved ID alone
// may refer to a thumbnail that has scrolled out of the accessibility tree.
pub(super) fn focus_to_restore(ctx: &Context) -> Option<Id> {
    ctx.data(|d| d.get_temp(Id::new("image-preview-focus")))
}

fn paint(ui: &Ui, rect: Rect, image: &Texture, crop: bool) {
    let colors = Palette::from_visuals(ui.visuals());
    ui.painter().rect_filled(rect, 8, colors.glass_recessed);
    match image.get() {
        Some(Some(handle)) => {
            let mut image = egui::Image::new(handle).corner_radius(8);
            if crop {
                let ratio = rect.size() / handle.size_vec2();
                image = image.uv(Rect::from_center_size(
                    egui::pos2(0.5, 0.5),
                    ratio / ratio.max_elem(),
                ));
            }
            image.paint_at(ui, rect);
        }
        Some(None) => {
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                if rect.width() < 78.0 {
                    "失效"
                } else {
                    "图片不可用"
                },
                egui::FontId::proportional(12.0),
                colors.secondary,
            );
        }
        None => egui::Spinner::new()
            .paint_at(ui, Rect::from_center_size(rect.center(), Vec2::splat(16.0))),
    }
}

pub(super) fn thumbnail(ui: &Ui, rect: Rect, id: Id, path: &Path, crop: bool, focus: Id) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    paint(ui, rect, &thumbnail_texture(ui.ctx(), path), crop);
    let r = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(CursorIcon::ZoomIn);
    if focus_to_restore(ui.ctx()) == Some(r.id) {
        r.request_focus();
    }
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), "查看大图"));
    let colors = Palette::from_visuals(ui.visuals());
    ui.painter().rect_stroke(
        rect,
        8,
        Stroke::new(1.0_f32, colors.glass_border),
        StrokeKind::Inside,
    );
    if r.clicked() {
        open_preview(ui, rect, path, focus);
    }
}

// Reveal the item without launching a program associated with the attachment.
pub(super) fn reveal_file(path: &Path) {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer.exe")
        .arg("/select,")
        .arg(path)
        .spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open")
        .arg("-R")
        .arg(path)
        .spawn();
    #[cfg(target_os = "linux")]
    if let Some(parent) = path.parent() {
        let _ = std::process::Command::new("xdg-open").arg(parent).spawn();
    }
}

fn file_card(ui: &Ui, rect: Rect, id: Id, path: &Path, removable: bool) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let colors = Palette::from_visuals(ui.visuals());
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let r = ui.interact(rect, id, Sense::click());
    r.widget_info(|| {
        WidgetInfo::labeled(
            WidgetType::Button,
            ui.is_enabled(),
            format!("定位文件 {name}"),
        )
    });
    ui.painter().rect(
        rect,
        9,
        colors.glass_well,
        Stroke::new(1.0_f32, colors.glass_border),
        StrokeKind::Inside,
    );
    colors.interaction(ui.painter(), &r, rect, 9, false);
    let mut label = rect.shrink2(vec2(9.0, 0.0));
    if removable {
        label.set_right(rect.right() - 24.0);
    }
    if rect.height() >= 38.0 {
        let kind = if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("webm"))
        {
            "媒体"
        } else if attachments::is_audio(path) {
            "音频"
        } else if attachments::is_video(path) {
            "视频"
        } else {
            "文件"
        };
        let detail = match path.extension().and_then(|s| s.to_str()) {
            Some(ext) if !ext.is_empty() => format!("{} {kind}", ext.to_ascii_uppercase()),
            _ => kind.to_owned(),
        };
        widgets::text_line(
            ui,
            label.translate(vec2(0.0, 9.0)),
            &detail,
            egui::FontId::proportional(12.0),
            colors.secondary,
        );
        label = label.translate(vec2(0.0, -8.0));
    }
    widgets::text_line(
        ui,
        label,
        &name,
        egui::FontId::proportional(13.0),
        colors.text,
    );
    if r.on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(format!("本地文件 · 点击定位\n{}", path.display()))
        .clicked()
    {
        reveal_file(path);
    }
}

pub(super) fn draft(
    ui: &mut Ui,
    rect: Rect,
    paths: &[PathBuf],
    files: &[PathBuf],
    editor: Id,
) -> Option<usize> {
    let mut strip = ui.new_child(
        UiBuilder::new()
            .id_salt("images")
            .max_rect(rect)
            .layout(Layout::left_to_right(Align::Min)),
    );
    strip.set_clip_rect(ui.clip_rect().intersect(rect));
    strip.style_mut().always_scroll_the_only_direction = true;
    strip.spacing_mut().item_spacing.x = GAP;
    let colors = Palette::from_visuals(ui.visuals());
    let height = (rect.height() - 8.0).max(26.0);
    let image_width = height.max(46.0);
    let remaining = rect.width() + GAP - (image_width + GAP) * paths.len() as f32;
    let file_width = (remaining / files.len().max(1) as f32 - GAP)
        .clamp(126.0, 174.0)
        .min(rect.width());
    let mut remove = None;
    ScrollArea::horizontal()
        .min_scrolled_width(0.0)
        .stick_to_right(true)
        .show(&mut strip, |ui| {
            ui.set_min_height(rect.height());
            for (i, path) in paths.iter().chain(files).enumerate() {
                let image = i < paths.len();
                let width = if image { image_width } else { file_width };
                let (id, tile) = ui.allocate_space(vec2(width, height));
                if !ui.is_rect_visible(tile) {
                    continue;
                }
                let remove_label = if image {
                    thumbnail(ui, tile, id, path, true, editor);
                    "移除图片"
                } else {
                    file_card(ui, tile, id, path, true);
                    "移除文件"
                };
                let center = tile.right_top() + vec2(-10.0, 10.0);
                let hit = Rect::from_center_size(center, Vec2::splat(22.0));
                let close = ui.interact(hit, id.with("remove"), Sense::click());
                close.widget_info(|| {
                    WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), remove_label)
                });
                ui.painter().circle_filled(center, 9.0, colors.surface);
                colors.interaction(ui.painter(), &close, hit.shrink(2.0), 9, false);
                widgets::glyph(ui.painter(), Symbol::Close, center, 0.9, colors.text);
                if close
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(remove_label)
                    .clicked()
                {
                    remove = Some(i);
                }
            }
        });
    remove
}

pub(super) fn files(ui: &mut Ui, paths: &[PathBuf]) {
    let width = ui.available_width();
    let columns = if width >= 336.0 && paths.len() > 1 {
        2
    } else {
        1
    };
    let cell = ((width + GAP) / columns as f32 - GAP).min(220.0);
    for row in paths.chunks(columns) {
        let (id, bounds) = ui.allocate_space(vec2((cell + GAP) * row.len() as f32 - GAP, 46.0));
        for (i, path) in row.iter().enumerate() {
            let pos = bounds.min + vec2((cell + GAP) * i as f32, 0.0);
            let rect = Rect::from_min_size(pos, vec2(cell, bounds.height()));
            file_card(ui, rect, id.with(i), path, false);
        }
    }
}

pub(super) fn history(ui: &mut Ui, paths: &[PathBuf]) {
    let width = ui.available_width();
    if let [path] = paths {
        let size = fitted(ui.ctx(), path, vec2(width.min(260.0), 174.0), 54.0);
        let (id, rect) = ui.allocate_space(size);
        thumbnail(ui, rect, id, path, false, id);
    } else {
        let columns = paths.len().min(3);
        let side = ((width + GAP) / columns as f32 - GAP).min(116.0);
        for row in paths.chunks(columns) {
            let (id, rect) = ui.allocate_space(vec2(row.len() as f32 * (side + GAP) - GAP, side));
            for (i, path) in row.iter().enumerate() {
                let pos = rect.min + vec2(i as f32 * (side + GAP), 0.0);
                let tile = Rect::from_min_size(pos, Vec2::splat(side));
                thumbnail(ui, tile, id.with(i), path, true, id.with(i));
            }
        }
    }
}

// Replies often contain screenshots. Fit the complete image rather than cropping a square.
pub(super) fn reply(ui: &mut Ui, pictures: &[(PathBuf, String)], captions: bool) {
    let width = ui.available_width();
    let columns = pictures.len().min(3);
    let limit = ((width + GAP) / columns as f32 - GAP).max(1.0);
    let colors = Palette::from_visuals(ui.visuals());
    for (index, row) in pictures.chunks(columns).enumerate() {
        if index > 0 {
            ui.add_space(GAP);
        }
        let sizes: Vec<_> = row
            .iter()
            .map(|(path, _)| fitted(ui.ctx(), path, vec2(limit, 216.0), 54.0))
            .collect();
        let height = sizes.iter().map(|s| s.y).fold(0.0, f32::max);
        let cell = sizes.iter().map(|s| s.x).fold(112.0, f32::max).min(limit);
        let labeled = captions && row.iter().any(|(_, title)| !title.is_empty());
        let (id, bounds) =
            ui.allocate_space(vec2(width, height + if labeled { 22.0 } else { 0.0 }));
        let start = bounds.center().x - (row.len() - 1) as f32 * (cell + GAP) * 0.5;
        for (i, ((path, title), size)) in row.iter().zip(sizes).enumerate() {
            let x = start + i as f32 * (cell + GAP);
            let center = egui::pos2(x, bounds.top() + height * 0.5);
            let tile = Rect::from_center_size(center, size);
            thumbnail(ui, tile, id.with(i), path, false, id.with(i));
            if labeled && !title.is_empty() {
                let mut job = egui::text::LayoutJob::simple_singleline(
                    title.clone(),
                    egui::FontId::proportional(12.0),
                    colors.secondary,
                );
                job.wrap = egui::text::TextWrapping::truncate_at_width(cell);
                let label = ui.painter().layout_job(job);
                let pos = egui::pos2(x - label.size().x * 0.5, bounds.top() + height + 4.0);
                let caption = ui
                    .interact(
                        Rect::from_min_size(pos, label.size()),
                        id.with(("caption", i)),
                        Sense::click(),
                    )
                    .on_hover_cursor(CursorIcon::ZoomIn);
                if caption.clicked() {
                    open_preview(ui, tile, path, id.with(i));
                }
                if label.elided {
                    caption.on_hover_text(title);
                }
                ui.painter().galley(pos, label, colors.secondary);
            }
        }
    }
}

// Keep wheel ticks out of egui's scroll smoothing so they cannot reach the
// canvas or a conversation after the preview closes.
pub(crate) fn preview_input(ctx: &Context, raw: &mut egui::RawInput) {
    if ctx.memory(|m| m.top_modal_layer().map(|l| l.id)) != Some(Id::new("image-preview")) {
        return;
    }
    let (line, speed) = ctx.options(|o| (o.line_scroll_speed, o.scroll_zoom_speed));
    for event in &mut raw.events {
        if let egui::Event::MouseWheel { unit, delta, .. } = event {
            let points = match unit {
                egui::MouseWheelUnit::Point => 1.0,
                egui::MouseWheelUnit::Line => line,
                egui::MouseWheelUnit::Page => ctx.screen_rect().height(),
            };
            *event = egui::Event::Zoom((delta.y * points * speed).exp());
        }
    }
}

impl ImageView {
    fn advance(&mut self, ctx: &Context) -> f32 {
        let now = ctx.input(|i| i.time);
        // A slow frame or a second layout pass must not skip part of the transition.
        let dt = ((now - self.last_frame) as f32).clamp(0.0, 0.025);
        self.last_frame = now;
        self.phase = if ctx.style().animation_time <= 0.0 {
            if self.closing {
                0.0
            } else {
                1.0
            }
        } else if self.closing {
            (self.phase - dt / 0.22).max(0.0)
        } else {
            (self.phase + dt / 0.28).min(1.0)
        };
        if self.phase < 1.0 {
            ctx.request_repaint();
        } else if self.detail.is_none() {
            // Defer the large GPU upload until the thumbnail has finished moving.
            self.detail = Some(load_texture(ctx, &self.path, 4096));
        }
        egui::emath::easing::sin_in_out(self.phase)
    }

    fn interact(&mut self, ui: &mut Ui, screen: Rect, fit: Vec2) -> egui::Response {
        let response = ui.allocate_rect(screen, Sense::click_and_drag());
        if self.closing {
            return response;
        }
        let (zoom, pivot) = ui.input(|i| {
            if i.key_pressed(Key::Num0) {
                (1.0, Vec2::ZERO)
            } else if i.key_pressed(Key::Plus) || i.key_pressed(Key::Equals) {
                (self.zoom * 1.25, Vec2::ZERO)
            } else if i.key_pressed(Key::Minus) {
                (self.zoom * 0.8, Vec2::ZERO)
            } else {
                let anchor = i.pointer.hover_pos().unwrap_or(screen.center());
                (self.zoom * i.zoom_delta(), anchor - screen.center())
            }
        });
        let zoom = zoom.clamp(0.1, 16.0);
        if zoom != self.zoom {
            self.offset = pivot + (self.offset - pivot) * (zoom / self.zoom);
            self.zoom = zoom;
        }
        // Keep the original fitted area covered and recenter when zooming out.
        let limit = fit * (self.zoom - 1.0).max(0.0) * 0.5;
        self.offset = (self.offset + response.drag_delta()).clamp(-limit, limit);
        response
    }
}

pub(crate) fn preview(ctx: &Context) {
    let id = Id::new("image-preview");
    if focus_to_restore(ctx).is_some() {
        ctx.data_mut(|d| d.remove::<Id>(Id::new("image-preview-focus")));
        crate::diagnostics::event("preview closed");
        ctx.request_repaint();
    }
    let Some(mut view) = ctx.data(|d| d.get_temp::<ImageView>(id)) else {
        return;
    };
    let screen = ctx.screen_rect();
    let fit = fitted(
        ctx,
        &view.path,
        screen.shrink(44.0).size().max(Vec2::splat(1.0)),
        192.0,
    );
    let progress = view.advance(ctx);
    let response = egui::Modal::new(id)
        .area(
            egui::Modal::default_area(id)
                .anchor(Align2::LEFT_TOP, Vec2::ZERO)
                .fade_in(false),
        )
        .backdrop_color(egui::Color32::from_black_alpha((162.0 * progress) as u8))
        .frame(egui::Frame::NONE)
        .show(ctx, |ui| {
            let image = view.interact(ui, screen, fit);
            // Ease a magnified view back to fit as it returns to the thumbnail.
            // A reduced image should move straight back without growing first.
            let zoom = if view.zoom > 1.0 {
                view.zoom.powf(progress)
            } else {
                view.zoom
            };
            let target = Rect::from_center_size(
                screen.center() + view.offset * (zoom / view.zoom),
                fit * zoom,
            );
            let rect = view.source.lerp_towards(&target, progress);
            let texture = view
                .detail
                .as_ref()
                .filter(|t| t.get().is_some())
                .cloned()
                .unwrap_or_else(|| thumbnail_texture(ctx, &view.path));
            paint(ui, rect, &texture, progress < 1.0);
            if image.dragged() && view.zoom > 1.0 {
                ctx.set_cursor_icon(CursorIcon::Grabbing);
            } else if image.hover_pos().is_some_and(|pos| rect.contains(pos)) {
                ctx.set_cursor_icon(if view.zoom > 1.0 {
                    CursorIcon::Grab
                } else {
                    CursorIcon::ZoomOut
                });
            }
            ui.multiply_opacity(progress);
            let colors = Palette::from_visuals(ui.visuals());
            let button =
                Rect::from_center_size(screen.right_top() + vec2(-28.0, 28.0), Vec2::splat(28.0));
            ui.painter()
                .circle_filled(button.center(), 14.0, colors.surface);
            let mut tools = ui.new_child(UiBuilder::new().max_rect(button));
            let close = widgets::icon_button(&mut tools, Symbol::Close, "关闭预览", 14);
            close.request_focus();
            close.clicked() || image.clicked()
        });
    if response.inner || response.should_close() {
        if !view.closing {
            crate::diagnostics::event("preview closing");
        }
        view.closing = true;
        ctx.request_repaint();
    }
    if view.closing && (view.phase == 0.0 || ctx.style().animation_time <= 0.0) {
        ctx.data_mut(|d| {
            d.remove::<ImageView>(id);
            d.insert_temp(Id::new("image-preview-focus"), view.focus);
        });
        ctx.request_discard("close image preview");
        ctx.request_repaint();
    } else {
        ctx.data_mut(|d| d.insert_temp(id, view));
    }
}
