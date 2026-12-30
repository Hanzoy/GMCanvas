use super::{widgets, Interaction, Node, Palette, Symbol, Tone};
use eframe::egui::{self, vec2, Align, Layout, Rect, ScrollArea, Sense, Ui, UiBuilder};

const ROW: f32 = 34.0;

impl Node {
    pub(super) fn unsent_count(&self) -> usize {
        self.queue.len() - self.runtime.job.as_ref().map_or(0, |job| job.pending.len())
    }

    fn can_edit_queued(&self) -> bool {
        self.chat.draft.text.is_empty() && !self.chat.draft.has_attachments()
    }

    pub(super) fn take_queued(&mut self, index: usize, edit: bool) -> Result<(), String> {
        if index >= self.unsent_count() {
            return Err("该消息不在待发送队列中。".into());
        }
        if edit && !self.can_edit_queued() {
            return Err("请先处理输入框中的草稿。".into());
        }
        let message = self.queue.remove(index);
        if edit {
            self.chat.draft = message;
            self.runtime.draft_height = 0.0;
        }
        if self.unsent_count() == 0 {
            self.runtime.notice.clear();
        }
        Ok(())
    }

    pub(super) fn queue_height(&self, node_height: f32) -> f32 {
        if self.panel_height() > 0.0 && node_height < 360.0 {
            return 0.0;
        }
        let rows = if node_height < 320.0 { 1 } else { 2 };
        self.unsent_count().min(rows) as f32 * ROW
    }

    pub(super) fn show_queue(&mut self, ui: &mut Ui, rect: Rect, action: &mut Interaction) -> bool {
        let unsent = &self.queue[..self.unsent_count()];
        if unsent.is_empty() || !rect.is_positive() {
            return false;
        }
        let mut list = ui.new_child(UiBuilder::new().id_salt("queue").max_rect(rect));
        list.set_clip_rect(ui.clip_rect().intersect(rect));
        let colors = Palette::from_visuals(ui.visuals());
        let job = self.runtime.job.as_ref();
        let mut send = false;
        let mut remove = None;
        let mut edit = false;
        ScrollArea::vertical()
            .id_salt(job.is_some())
            .max_height(rect.height())
            .min_scrolled_height(0.0)
            .stick_to_bottom(job.is_some())
            .show(&mut list, |ui| {
                ui.spacing_mut().item_spacing = vec2(3.0, 0.0);
                for (i, message) in unsent.iter().enumerate() {
                    let (_, row) = ui.allocate_space(vec2(rect.width() - 6.0, ROW));
                    let mut tools = ui.new_child(
                        UiBuilder::new()
                            .id_salt(i)
                            .max_rect(row)
                            .layout(Layout::right_to_left(Align::Center)),
                    );
                    if widgets::icon_button(&mut tools, Symbol::Close, "移除消息", 8)
                        .on_hover_text("移除这条消息")
                        .clicked()
                    {
                        remove = Some(i);
                    }
                    if self.can_edit_queued()
                        && widgets::icon_button(&mut tools, Symbol::Edit, "编辑消息", 8)
                            .on_hover_text("移回输入框编辑")
                            .clicked()
                    {
                        remove = Some(i);
                        edit = true;
                    }
                    if job.is_none() && i == 0 {
                        send = widgets::button(&mut tools, "发送", None, Tone::Normal)
                            .on_hover_text("发送这条消息")
                            .clicked();
                    }
                    let prefix = format!("待发送  {}/{}", i + 1, unsent.len());
                    let label = ui.painter().text(
                        row.left_center() + vec2(6.0, 0.0),
                        egui::Align2::LEFT_CENTER,
                        prefix,
                        egui::FontId::proportional(12.0),
                        colors.muted,
                    );
                    let mut preview = row
                        .with_min_x(label.right() + 10.0)
                        .with_max_x(tools.min_rect().left() - 6.0);
                    if let Some(path) = message.images.first().filter(|_| preview.width() >= 30.0) {
                        let id = ui.id().with(("queue_image", i));
                        let tile = Rect::from_center_size(
                            preview.left_center() + vec2(12.0, 0.0),
                            vec2(24.0, 24.0),
                        );
                        super::images::thumbnail(ui, tile, id, path, true, id);
                        preview.set_left(tile.right() + 6.0);
                    }
                    let description;
                    let text = match message.images.len() {
                        count if !message.files.is_empty() => {
                            description =
                                format!("{} 个附件  {}", count + message.files.len(), message.text);
                            &description
                        }
                        0 => &message.text,
                        1 if !message.text.is_empty() => &message.text,
                        count => {
                            description = format!("{count} 张图片  {}", message.text);
                            &description
                        }
                    };
                    widgets::text_line(
                        ui,
                        preview,
                        text,
                        egui::FontId::proportional(14.0),
                        colors.secondary,
                    );
                    ui.interact(preview, ui.id().with(i), Sense::hover())
                        .on_hover_text(text);
                }
            });
        if let Some(index) = remove {
            if self.take_queued(index, edit).is_ok() {
                self.runtime.focus_editor |= edit;
                action.changed = true;
                ui.ctx().request_repaint();
            }
        }
        send
    }
}
