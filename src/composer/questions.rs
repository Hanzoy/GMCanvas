use super::{theme, widgets, Interaction, Message, Node, Palette, Symbol, Tone, Turn};
use crate::agents::{
    Activity, ActivityKind, ActivityStatus, InputReply, UserInputRequest, UserQuestion,
};
use eframe::egui::{
    self, vec2, Align, CursorIcon, FontId, Key, Layout, Rect, RichText, ScrollArea, Sense,
    TextEdit, Ui, UiBuilder, WidgetInfo, WidgetType,
};
use std::{collections::VecDeque, sync::Arc};
use uuid::Uuid;

#[derive(Default)]
pub(super) struct Inbox {
    prompts: VecDeque<Prompt>,
    pub notice: Option<usize>,
    height: f32,
}

struct Prompt {
    request: UserInputRequest,
    async_step: Option<usize>,
    page: usize,
    answers: Vec<Answer>,
    sent: Option<u64>,
}

#[derive(Default)]
struct Answer {
    selected: Option<usize>,
    custom: String,
}

impl Answer {
    fn value<'a>(&'a self, question: &'a UserQuestion) -> &'a str {
        match self.selected {
            Some(i) => &question.options[i].label,
            None => &self.custom,
        }
    }
}

impl Inbox {
    pub fn push(&mut self, request: UserInputRequest, turn: &mut Arc<Turn>, ms: u64) -> bool {
        let async_step = if let InputReply::Async(text) = &request.reply {
            let mut summary = text.clone();
            for q in &request.questions {
                if !summary.contains(&q.question) {
                    if !summary.is_empty() {
                        summary.push('\n');
                    }
                    summary.push_str(&q.question);
                }
            }
            Some(Self::record_notice(Arc::make_mut(turn), summary, ms))
        } else {
            None
        };
        self.prompts.push_back(Prompt {
            answers: request
                .questions
                .iter()
                .map(|_| Answer::default())
                .collect(),
            request,
            async_step,
            page: 0,
            sent: None,
        });
        async_step.is_some()
    }

    pub fn resolve(&mut self, id: &serde_json::Value, turn: &mut Arc<Turn>) -> bool {
        let Some(index) = self
            .prompts
            .iter()
            .position(|p| p.async_step.is_none() && p.request.id == *id)
        else {
            return false;
        };
        let prompt = self.prompts.remove(index).unwrap();
        // Codex also resolves withdrawn requests. Only retain answers we submitted.
        let Some(sent) = prompt.sent else {
            return false;
        };
        for (question, answer) in prompt.request.questions.iter().zip(&prompt.answers) {
            if !question.is_secret {
                Arc::make_mut(turn).add_guidance(Message {
                    text: answer.selected.map_or_else(
                        || answer.custom.clone(),
                        |i| option_label(&question.options[i].label).to_owned(),
                    ),
                    in_reply_to: Some(question.question.clone()),
                    steered_at_ms: Some(sent),
                    ..Default::default()
                });
            }
        }
        true
    }

    pub fn record_notice(turn: &mut Turn, text: String, ms: u64) -> usize {
        let index = turn.steps.len();
        turn.steps.push(crate::agents::Step {
            item: Activity {
                id: format!("gmc_notice_{index}"),
                kind: ActivityKind::Notice,
                title: text,
                detail: String::new(),
                status: ActivityStatus::Done,
            },
            start_ms: ms,
            duration_ms: None,
        });
        index
    }

    pub fn pinned_notice(&self) -> Option<usize> {
        self.prompts.front().map_or(self.notice, |p| p.async_step)
    }

    pub fn waiting(&self) -> bool {
        self.prompts
            .front()
            .is_some_and(|p| p.request.is_blocking && p.sent.is_none())
    }

    pub fn status(&self) -> Option<&'static str> {
        match self.prompts.front() {
            Some(p) if p.sent.is_some() => Some("正在提交"),
            Some(_) if self.waiting() => Some("等待回答"),
            Some(_) => Some("待回答"),
            None => self.notice.map(|_| "新提醒"),
        }
    }
}

impl Node {
    pub(super) fn panel_height(&self) -> f32 {
        let Some(job) = &self.runtime.job else {
            return 0.0;
        };
        let inbox = &job.inbox;
        if inbox.status().is_none() {
            0.0
        } else if inbox.height > 0.0 {
            inbox.height
        } else {
            244.0
        }
    }

    pub(super) fn show_panel(&mut self, ui: &mut Ui, rect: Rect, action: &mut Interaction) {
        let Some(job) = &mut self.runtime.job else {
            return;
        };
        let inbox = &mut job.inbox;
        let colors = Palette::from_visuals(ui.visuals());
        ui.painter().rect(
            rect,
            13,
            colors.glass_well,
            (1.0, colors.glass_border),
            egui::StrokeKind::Inside,
        );
        let inside = rect.shrink2(vec2(10.0, 8.0));
        let mut card = ui.new_child(
            UiBuilder::new()
                .id_salt(("questions", job.started))
                .max_rect(inside),
        );
        card.set_clip_rect(ui.clip_rect().intersect(rect));
        if job.worker.is_stopping() {
            card.disable();
        }
        let height = if let Some(prompt) = inbox.prompts.front_mut() {
            let (height, submit) = card
                .push_id(
                    egui::Id::new((&prompt.request.id, prompt.async_step)),
                    |ui| prompt.show(ui, self.id, action, colors),
                )
                .inner;
            if submit {
                let answers: Vec<_> = prompt
                    .request
                    .questions
                    .iter()
                    .zip(&prompt.answers)
                    .map(|(q, a)| a.value(q).to_owned())
                    .collect();
                let ms = job.started.elapsed().as_millis() as u64;
                if let Some(index) = prompt.async_step {
                    let question = &self.chat.turns.last().unwrap().steps[index].item.title;
                    let message = Message {
                        text: answers.join("\n"),
                        in_reply_to: Some(question.clone()),
                        steered_at_ms: Some(ms),
                        ..Default::default()
                    };
                    if let Some(steering) = &job.steering {
                        job.pending.push_back(steering.send(message.trimmed()));
                    }
                    self.queue.push(message);
                    inbox.prompts.pop_front();
                    action.changed = true;
                } else if prompt.request.answer(answers) {
                    prompt.sent = Some(ms);
                }
            }
            height
        } else if let Some(index) = inbox.notice {
            let text = &self.chat.turns.last().unwrap().steps[index].item.title;
            let scroll = scroll(&mut card, index, inside.height(), |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Codex 提醒").color(colors.accent).size(12.0));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::icon_button(ui, Symbol::Close, "收起提醒", 7).clicked() {
                            inbox.notice = None;
                        }
                        if widgets::button(ui, "回复", None, Tone::Quiet).clicked() {
                            inbox.notice = None;
                            self.runtime.focus_editor = true;
                        }
                    });
                });
                ui.add(
                    egui::Label::new(RichText::new(text).size(13.0).line_height(Some(20.0))).wrap(),
                );
            });
            scroll.min(116.0)
        } else {
            return;
        };
        let height = (height + 16.0).ceil().min(296.0);
        if inbox.height != height {
            inbox.height = height;
            ui.ctx().request_discard("Fit the active question");
        }
    }
}

fn scroll(ui: &mut Ui, salt: usize, height: f32, content: impl FnOnce(&mut Ui)) -> f32 {
    ScrollArea::vertical()
        .id_salt(salt)
        .max_height(height)
        .min_scrolled_height(0.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.set_width(ui.available_width() - 5.0);
            content(ui);
        })
        .content_size
        .y
}

impl Prompt {
    fn show(
        &mut self,
        ui: &mut Ui,
        node: Uuid,
        action: &mut Interaction,
        colors: Palette,
    ) -> (f32, bool) {
        if self.sent.is_some() {
            ui.disable();
        }
        let height = ui.available_height();
        let footer = if height >= 100.0 { 34.0 } else { 0.0 };
        let mut advance = false;
        let mut back = false;
        let content = scroll(ui, self.page, height - footer, |ui| {
            let question = &self.request.questions[self.page];
            ui.horizontal(|ui| {
                let status = if self.async_step.is_some() {
                    "可随时回答"
                } else {
                    "请确认"
                };
                ui.label(
                    RichText::new(status)
                        .font(theme::title_font(ui, 12.0))
                        .color(colors.accent),
                );
                if !question.header.is_empty() {
                    ui.add(
                        egui::Label::new(
                            RichText::new(&question.header)
                                .size(12.0)
                                .color(colors.secondary),
                        )
                        .truncate(),
                    );
                }
                if self.answers.len() > 1 {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("{} / {}", self.page + 1, self.answers.len()))
                                .size(12.0)
                                .color(colors.secondary),
                        );
                    });
                }
            });
            if let InputReply::Async(text) = &self.request.reply {
                if !text.is_empty() && !text.contains(&question.question) {
                    ui.add(egui::Label::new(RichText::new(text).size(13.0)).wrap());
                }
            }
            let title = ui.add(
                egui::Label::new(
                    RichText::new(&question.question)
                        .font(theme::title_font(ui, 14.0))
                        .line_height(Some(21.0)),
                )
                .wrap(),
            );
            let answer = &mut self.answers[self.page];
            for (i, option) in question.options.iter().enumerate() {
                if choice(
                    ui,
                    &option.label,
                    &option.description,
                    answer.selected == Some(i),
                    colors,
                ) {
                    answer.selected = Some(i);
                }
            }
            if question.is_other || question.options.is_empty() {
                let hint = if question.options.is_empty() {
                    "输入回答…"
                } else {
                    "其他，输入自定义回答…"
                };
                let input = widgets::input(
                    ui,
                    title.id,
                    ui.available_width(),
                    TextEdit::singleline(&mut answer.custom)
                        .password(question.is_secret)
                        .id(ui.id().with(("custom", self.page))),
                    hint,
                );
                action.track_editor(node, &input, false);
                if question.is_secret {
                    if let Some(mut state) = TextEdit::load_state(ui.ctx(), input.id) {
                        state.clear_undoer();
                    }
                }
                if input.changed() || input.gained_focus() {
                    answer.selected = None;
                }
                advance = input.lost_focus()
                    && ui.input(|i| {
                        i.key_pressed(Key::Enter)
                            && !i
                                .events
                                .iter()
                                .any(|event| matches!(event, egui::Event::Ime(_)))
                    });
            }
            if footer == 0.0 {
                self.buttons(ui, &mut advance, &mut back);
            }
        });
        if footer > 0.0 {
            ui.add_space(3.0);
            self.buttons(ui, &mut advance, &mut back);
        }
        let mut submit = false;
        if back {
            self.page -= 1;
        } else if advance && self.ready() && self.sent.is_none() {
            if self.page + 1 < self.answers.len() {
                self.page += 1;
            } else {
                submit = true;
            }
        }
        (content + footer, submit)
    }

    fn ready(&self) -> bool {
        !self.answers[self.page]
            .value(&self.request.questions[self.page])
            .trim()
            .is_empty()
    }

    fn buttons(&self, ui: &mut Ui, advance: &mut bool, back: &mut bool) {
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), 28.0),
            Layout::right_to_left(Align::Center),
            |ui| {
                let label = if self.sent.is_some() {
                    "提交中…"
                } else if self.page + 1 == self.answers.len() {
                    "提交"
                } else {
                    "下一步"
                };
                *advance |= ui
                    .add_enabled_ui(self.ready(), |ui| {
                        widgets::button(ui, label, None, Tone::Primary)
                    })
                    .inner
                    .clicked();
                if self.page > 0 {
                    *back = widgets::button(ui, "上一步", None, Tone::Quiet).clicked();
                }
            },
        );
    }
}

fn option_label(text: &str) -> &str {
    text.strip_suffix(" (Recommended)").unwrap_or(text)
}

fn choice(ui: &mut Ui, label: &str, description: &str, selected: bool, colors: Palette) -> bool {
    let name = option_label(label);
    let recommended = name != label;
    let width = ui.available_width();
    let p = ui.painter();
    let title = p.layout(
        name.to_owned(),
        FontId::proportional(13.0),
        colors.text,
        width - if recommended { 76.0 } else { 34.0 },
    );
    let detail = (!description.is_empty()).then(|| {
        p.layout(
            description.to_owned(),
            FontId::proportional(12.0),
            colors.secondary,
            width - 34.0,
        )
    });
    let height = 10.0 + title.size().y + detail.as_ref().map_or(0.0, |d| d.size().y + 2.0);
    let (row, r) = ui.allocate_exact_size(vec2(width, height.max(28.0)), Sense::click());
    r.widget_info(|| {
        WidgetInfo::selected(WidgetType::RadioButton, ui.is_enabled(), selected, name)
    });
    let p = ui.painter();
    if selected {
        p.rect_filled(row, 8, colors.selection);
    }
    colors.interaction(p, &r, row, 8, selected);
    let mark = row.left_top() + vec2(13.0, 5.0 + title.size().y / 2.0);
    p.circle_stroke(
        mark,
        5.5,
        (
            1.2,
            if selected {
                colors.accent
            } else {
                colors.muted
            },
        ),
    );
    if selected {
        p.circle_filled(mark, 3.0, colors.accent);
    }
    let pos = row.left_top() + vec2(27.0, 5.0);
    if let Some(detail) = detail {
        p.galley(
            pos + vec2(0.0, title.size().y + 2.0),
            detail,
            colors.secondary,
        );
    }
    p.galley(pos, title, colors.text);
    if recommended {
        p.text(
            egui::pos2(row.right() - 8.0, mark.y),
            egui::Align2::RIGHT_CENTER,
            "推荐",
            FontId::proportional(12.0),
            colors.secondary,
        );
    }
    r.on_hover_cursor(CursorIcon::PointingHand).clicked()
}
