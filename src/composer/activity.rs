use super::{images, prose, theme, widgets, Message, Palette, RunningJob, Symbol, Turn};
use crate::agents::{ActivityKind as Kind, ActivityStatus as Status, Step};
use eframe::egui::{
    self, pos2, vec2, Align, Align2, CursorIcon, FontId, Id, Rect, RichText, ScrollArea, Sense, Ui,
    WidgetInfo, WidgetType,
};

fn duration(ms: u64) -> String {
    if ms == 0 {
        "< 1 ms".into()
    } else if ms < 1000 {
        format!("{ms} ms")
    } else if ms < 60_000 {
        format!("{:.1} 秒", ms as f32 / 1000.0)
    } else {
        format!("{} 分 {:02} 秒", ms / 60_000, ms / 1000 % 60)
    }
}

fn heading(ui: &mut Ui, text: &str, colors: Palette) -> Rect {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
    let elided = widgets::text_line(
        ui,
        row.with_max_x(row.right() - 32.0),
        text,
        theme::title_font(ui, 12.0),
        colors.secondary,
    );
    if elided {
        ui.interact(row, ui.auto_id_with("agent_label"), Sense::hover())
            .on_hover_text(text);
    }
    row
}

fn disclosure(ui: &mut Ui, id: Id, row: Rect, label: &str, default: bool, colors: Palette) -> bool {
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(default);
    let r = ui
        .interact(row, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    r.widget_info(|| {
        WidgetInfo::selected(WidgetType::CollapsingHeader, ui.is_enabled(), open, label)
    });
    if r.clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_temp(id, open));
        if open {
            ui.scroll_to_rect(row, Some(Align::Min));
        }
    }
    colors.interaction(ui.painter(), &r, row, 7, false);
    widgets::glyph(
        ui.painter(),
        if open {
            Symbol::ChevronDown
        } else {
            Symbol::Chevron
        },
        row.right_center() - vec2(10.0, 0.0),
        0.9,
        colors.secondary,
    );
    open
}

fn user_message(
    ui: &mut Ui,
    turn: &Turn,
    message: &Message,
    root: &std::path::Path,
    colors: Palette,
) {
    let inline = message.steered_at_ms.is_some();
    if inline {
        ui.add_space(4.0);
    }
    // An asynchronous question already has its own timestamped notice in this turn.
    if let Some(question) = message.in_reply_to.as_ref().filter(|q| {
        !turn
            .steps
            .iter()
            .any(|s| s.item.kind == Kind::Notice && s.item.title == **q)
    }) {
        ui.add(
            egui::Label::new(
                RichText::new(question)
                    .size(prose::BODY)
                    .line_height(Some(prose::LINE))
                    .color(colors.text),
            )
            .wrap()
            .selectable(true),
        );
        ui.add_space(4.0);
    }
    ui.with_layout(egui::Layout::top_down(Align::Max), |ui| {
        let padding = egui::Margin::symmetric(14, 9);
        ui.set_max_width(ui.available_width() * 0.82 + padding.sum().x);
        ui.spacing_mut().item_spacing.y = 8.0;
        if !message.images.is_empty() {
            images::history(ui, &message.images);
        }
        if !message.files.is_empty() {
            images::files(ui, &message.files);
        }
        if !message.text.is_empty() {
            let bubble = egui::Frame::NONE
                .fill(colors.selection)
                .corner_radius(14)
                .inner_margin(padding)
                .show(ui, |ui| prose::prompt(ui, &message.text, root, colors));
            if bubble.inner {
                let rect = bubble.response.rect;
                let copy =
                    Rect::from_min_size(rect.left_top() + vec2(-32.0, 3.0), vec2(28.0, 28.0));
                if ui.rect_contains_pointer(rect.union(copy)) {
                    let mut tools =
                        ui.new_child(egui::UiBuilder::new().id_salt("copy_source").max_rect(copy));
                    if widgets::icon_button(&mut tools, Symbol::Copy, "复制 Markdown 原文", 8)
                        .on_hover_text("复制 Markdown 原文")
                        .clicked()
                    {
                        ui.ctx().copy_text(message.text.clone());
                    }
                }
            }
        }
    });
    ui.add_space(if inline { 4.0 } else { 8.0 });
}

pub(super) fn timeline(
    ui: &mut Ui,
    index: usize,
    turn: &Turn,
    sending: &[Message],
    running: Option<&RunningJob>,
    latest: bool,
    root: &std::path::Path,
) -> Rect {
    let colors = Palette::from_visuals(ui.visuals());
    let render_message = |ui: &mut Ui, message| user_message(ui, turn, message, root, colors);
    render_message(ui, &turn.question);
    let mut guidance = turn.guidance.iter().chain(sending).peekable();
    // Older saves and messages included in a retry have no position in this run.
    while let Some(message) = guidance.next_if(|m| m.steered_at_ms.is_none()) {
        render_message(ui, message);
    }
    let live = running.is_some();
    let elapsed = running
        .map(|job| job.started.elapsed().as_millis() as u64)
        .or(turn.elapsed_ms);
    let simple = turn.steps.len() == 1
        && turn.steps[0].item.kind == Kind::Session
        && guidance.peek().is_none();
    if !live && simple && turn.answer.is_some() && turn.steps[0].item.detail.is_empty() {
        let mut caption = format!("{} · {}", turn.agent, turn.steps[0].item.title);
        if let Some(ms) = elapsed {
            caption.push_str(" · ");
            caption.push_str(&duration(ms));
        }
        return heading(ui, &caption, colors);
    }
    let agent_row = heading(ui, &turn.agent, colors);
    if !live && turn.steps.is_empty() {
        for message in guidance {
            render_message(ui, message);
        }
        return agent_row;
    }
    let expandable = !turn.steps.is_empty() && !simple;
    let title = if running.is_some_and(|job| job.inbox.waiting()) {
        "等待回答".to_owned()
    } else if turn.steps.is_empty() {
        "等待响应".to_owned()
    } else if simple {
        turn.steps[0].item.title.clone()
    } else {
        let state = if live { "执行中" } else { "执行过程" };
        format!("{state} · {} 项", turn.steps.len())
    };
    egui::Frame::NONE
        .fill(colors.glass_well)
        .corner_radius(12)
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let id = ui.id().with(("timeline", index));
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
            let open = expandable && disclosure(ui, id, row, &title, latest, colors);
            let center = row.left_center() + vec2(11.0, 0.0);
            if live {
                egui::Spinner::new()
                    .color(colors.accent)
                    .paint_at(ui, Rect::from_center_size(center, vec2(13.0, 13.0)));
            } else if turn.answer.is_some() {
                widgets::glyph(ui.painter(), Symbol::Check, center, 1.05, colors.secondary);
            } else {
                widgets::glyph(ui.painter(), Symbol::Close, center, 1.0, colors.warning);
            }
            let right = row.right() - if expandable { 25.0 } else { 7.0 };
            let time = ui.painter().text(
                pos2(right, center.y),
                Align2::RIGHT_CENTER,
                elapsed.map(duration).unwrap_or_default(),
                FontId::proportional(12.0),
                colors.secondary,
            );
            widgets::text_line(
                ui,
                row.with_min_x(center.x + 14.0)
                    .with_max_x(time.left() - 6.0),
                &title,
                theme::title_font(ui, 13.0),
                if live {
                    colors.accent
                } else {
                    colors.secondary
                },
            );
            for (i, step) in turn.steps.iter().enumerate() {
                if open || step.item.kind == Kind::Notice {
                    while let Some(message) =
                        guidance.next_if(|m| m.steered_at_ms < Some(step.start_ms))
                    {
                        render_message(ui, message);
                    }
                    if !running.is_some_and(|job| job.inbox.pinned_notice() == Some(i)) {
                        show_step(ui, id.with(i), step, live, colors);
                    }
                }
            }
            // Keep user messages visible even when the execution details are folded.
            for message in guidance {
                render_message(ui, message);
            }
        });
    ui.add_space(8.0);
    if expandable && turn.answer.is_some() {
        heading(ui, "最终回复", colors)
    } else {
        agent_row
    }
}

fn show_step(ui: &mut Ui, id: Id, step: &Step, live: bool, colors: Palette) {
    let item = &step.item;
    let status = match item.status {
        Status::Running if !live => Status::Stopped,
        status => status,
    };
    let ink = match status {
        Status::Failed => colors.destructive,
        Status::Stopped => colors.warning,
        Status::Running => colors.accent,
        Status::Done if item.kind == Kind::Warning => colors.warning,
        Status::Done => colors.secondary,
    };
    if matches!(item.kind, Kind::Message | Kind::Notice) {
        egui::Frame::NONE
            .inner_margin(egui::Margin {
                left: 25,
                right: 9,
                top: 5,
                bottom: 5,
            })
            .show(ui, |ui| {
                if item.kind == Kind::Notice {
                    ui.label(RichText::new("Codex 提醒").size(12.0).color(colors.accent));
                }
                ui.add(
                    egui::Label::new(
                        RichText::new(&item.title)
                            .size(prose::BODY)
                            .line_height(Some(prose::LINE))
                            .color(colors.text),
                    )
                    .wrap(),
                );
            });
        return;
    }
    let kind = match item.kind {
        Kind::Command => "命令",
        Kind::File => "文件",
        Kind::Tool => "工具",
        Kind::Search => "搜索",
        Kind::Plan => "计划",
        Kind::Agent => "子代理",
        Kind::Warning => "提示",
        Kind::Session => "会话",
        Kind::Message | Kind::Notice => unreachable!(),
    };
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    let marker = row.left_center() + vec2(11.0, 0.0);
    let title = item.title.lines().next().unwrap_or("");
    let can_expand = !item.detail.is_empty() || item.kind != Kind::Session;
    let open =
        can_expand && disclosure(ui, id, row, title, item.kind == Kind::Plan && live, colors);
    let p = ui.painter();
    match status {
        Status::Running => egui::Spinner::new()
            .color(ink)
            .paint_at(ui, Rect::from_center_size(marker, vec2(12.0, 12.0))),
        Status::Done => widgets::glyph(p, Symbol::Check, marker, 0.82, ink),
        _ => widgets::glyph(p, Symbol::Close, marker, 0.84, ink),
    }
    let tag = p.text(
        marker + vec2(14.0, 0.0),
        Align2::LEFT_CENTER,
        kind,
        FontId::proportional(12.0),
        ink,
    );
    let end = row.right() - if can_expand { 24.0 } else { 6.0 };
    let state = match status {
        Status::Failed => "失败".to_owned(),
        Status::Stopped => "已中断".to_owned(),
        Status::Running => "进行中".to_owned(),
        Status::Done => step.duration_ms.map(duration).unwrap_or_default(),
    };
    let note = p.text(
        pos2(end, marker.y),
        Align2::RIGHT_CENTER,
        state,
        FontId::proportional(12.0),
        ink,
    );
    let preview = if item.kind == Kind::Command {
        title
            .split_once(" -Command ")
            .map_or(title, |(_, s)| s.trim_matches('"'))
    } else {
        title
    };
    let font = if item.kind == Kind::Command {
        FontId::monospace(12.0)
    } else {
        FontId::proportional(13.0)
    };
    widgets::text_line(
        ui,
        row.with_min_x(tag.right() + 8.0)
            .with_max_x(note.left() - 6.0),
        preview,
        font,
        colors.text,
    );
    if open {
        let mut detail = item.title.clone();
        if !item.detail.is_empty() {
            detail.push('\n');
            detail.push_str(item.detail.trim_end());
        }
        let label = match item.kind {
            Kind::Command if !item.detail.is_empty() => "命令与输出",
            Kind::Tool => "调用详情",
            _ => kind,
        };
        let content = RichText::new(&detail)
            .monospace()
            .size(12.5)
            .line_height(Some(18.0))
            .color(colors.text);
        ui.push_id(id, |ui| block(ui, &detail, label, content, colors));
        ui.add_space(4.0);
    }
}

pub(super) fn block(
    ui: &mut Ui,
    text: &str,
    label: &str,
    content: impl Into<egui::WidgetText>,
    colors: Palette,
) {
    egui::Frame::NONE
        .fill(colors.glass_recessed)
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(9, 6))
        .show(ui, |ui| {
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
            widgets::text_line(
                ui,
                row.with_max_x(row.right() - 32.0),
                label,
                theme::title_font(ui, 12.0),
                colors.secondary,
            );
            let id = ui.id().with("copy");
            let now = ui.input(|i| i.time);
            let copied = ui
                .data(|d| d.get_temp::<f64>(id))
                .is_some_and(|at| now - at < 1.4);
            let mut tools = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("tools")
                    .max_rect(row.with_min_x(row.right() - 28.0)),
            );
            let icon = if copied { Symbol::Check } else { Symbol::Copy };
            if widgets::icon_button(&mut tools, icon, "复制内容", 7)
                .on_hover_text("复制内容")
                .clicked()
            {
                ui.ctx().copy_text(text.to_owned());
                ui.data_mut(|d| d.insert_temp(id, now));
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(1400));
            }
            // Measure the block independently of its position in the history scroll area.
            // Short output still shrinks to the actual text height.
            ScrollArea::vertical()
                .max_height(162.0)
                .min_scrolled_height(162.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.add(egui::Label::new(content).wrap().selectable(true));
                });
        });
}
