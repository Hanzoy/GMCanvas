use super::{draft_selection, prose, Edit, Interaction, Node, Palette};
use eframe::egui::{
    self,
    text::{CCursor, CCursorRange},
    vec2, Align, FontId, Key, Rect, StrokeKind, TextEdit, Ui, UiBuilder,
};

impl Node {
    pub(super) fn title(&mut self, ui: &Ui) -> &str {
        if !self.name.is_empty() {
            return &self.name;
        }
        let Some(first) = self.chat.turns.first() else {
            return "新会话";
        };
        // Keep the automatic name local and stable across account changes and retries.
        if self.runtime.auto_title.is_none() {
            let text = self
                .chat
                .turns
                .iter()
                .flat_map(|t| std::iter::once(&t.question).chain(&t.guidance))
                .map(|message| message.text.trim())
                .find(|text| !text.is_empty());
            self.runtime.auto_title = text.map(|text| short_title(ui, text));
        }
        if let Some(title) = &self.runtime.auto_title {
            title
        } else if let Some(file) = first.question.files.first() {
            file.file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("文件会话")
        } else if !first.question.images.is_empty() {
            "图片会话"
        } else {
            "新会话"
        }
    }

    pub(super) fn edit_title(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        current: &str,
        action: &mut Interaction,
    ) {
        let start = action.rename == Some(self.id);
        let id = ui.id().with("rename");
        if start {
            self.runtime.focus_editor = false;
            self.runtime.renaming = Some(current.to_owned());
            let mut state = egui::text_edit::TextEditState::default();
            state.cursor.set_char_range(Some(CCursorRange::two(
                CCursor::new(0),
                CCursor::new(current.chars().count()),
            )));
            state.store(ui.ctx(), id);
            ui.memory_mut(|m| m.request_focus(id));
        }
        let Some(name) = self.runtime.renaming.as_mut() else {
            return;
        };
        let field = Rect::from_center_size(rect.center(), vec2(rect.width(), 29.0));
        let colors = Palette::from_visuals(ui.visuals());
        ui.painter().rect(
            field,
            8,
            colors.glass_well_hover,
            (1.0, colors.glass_border),
            StrokeKind::Inside,
        );
        let mut editor = ui.new_child(UiBuilder::new().id_salt("title_field").max_rect(field));
        let mut output = TextEdit::singleline(name)
            .id(id)
            .frame(false)
            .font(FontId::proportional(13.0))
            .margin(egui::Margin::symmetric(9, 0))
            .min_size(vec2(0.0, field.height()))
            .desired_width(field.width())
            .vertical_align(Align::Center)
            .hint_text("清空后自动命名")
            .show(&mut editor);
        if !ui.input(|i| i.pointer.secondary_clicked()) {
            draft_selection(ui, field, &mut output, None);
        }
        let input = output.response;
        action.track_editor(self.id, &input, false);
        if ui.input(|i| i.key_pressed(Key::Escape)) {
            input.surrender_focus();
            self.runtime.renaming = None;
        } else if !start && !input.has_focus() {
            let name = name.trim().lines().next().unwrap_or_default();
            if name != current && name != self.name {
                action.edits.push(Edit::Rename(
                    self.id,
                    std::mem::replace(&mut self.name, name.to_owned()),
                ));
            }
            self.runtime.renaming = None;
        }
    }
}

fn short_title(ui: &Ui, text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with("```") && !line.starts_with("~~~"))
        .unwrap_or(text);
    let line = &line[..line.floor_char_boundary(512)];
    let plain = prose::document(ui.ctx(), line)
        .map(|doc| doc.to_string())
        .unwrap_or_default();
    let plain = if line.starts_with('|') && line.ends_with('|') {
        line.split('|')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    } else {
        plain
    };
    let plain = if plain.trim().is_empty() {
        line
    } else {
        plain.trim()
    };
    let sentence = plain
        .split(['。', '！', '？', '\n'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(plain);
    match sentence.char_indices().nth(32) {
        Some((end, _)) => format!("{}…", sentence[..end].trim_end()),
        None => sentence.to_owned(),
    }
}
