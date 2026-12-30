mod motion;

use crate::{glass, theme::Palette};
use eframe::egui::{
    self, accesskit,
    emath::{GuiRounding, TSTransform},
    epaint::RectShape,
    pos2, vec2, Color32, Event, FontId, Id, Key, Painter, PointerButton, Rect, Response, Sense,
    Stroke, StrokeKind, Ui, WidgetInfo, WidgetType,
};
use motion::Motion;
use std::sync::Arc;

const LIFT_HEIGHT: f32 = 0.26;

#[derive(Clone)]
struct SegmentedState {
    motion: Motion,
    last_pass: u64,
}

pub(super) fn segmented<T: Copy + PartialEq>(
    ui: &Ui,
    id: Id,
    track: Rect,
    choices: &[(T, &str)],
    current: T,
    colors: Palette,
    glass: Option<&glass::Glass>,
) -> T {
    show(ui, id, track, choices, current, colors, glass, None)
}

pub(crate) struct ToolbarIcons<T> {
    pub draw: fn(&Painter, Rect, T, Color32),
    pub help: fn(T) -> &'static str,
}

pub(crate) fn show<T: Copy + PartialEq>(
    ui: &Ui,
    id: Id,
    track: Rect,
    choices: &[(T, &str)],
    current: T,
    colors: Palette,
    glass: Option<&glass::Glass>,
    icons: Option<ToolbarIcons<T>>,
) -> T {
    let inset = if icons.is_some() { 4.0 } else { 3.0 };
    let inner = track.shrink(inset);
    if choices.is_empty() || !inner.is_positive() {
        return current;
    }
    let count = choices.len();
    let slot_w = inner.width() / count as f32;
    let current_idx = choices.iter().position(|&(v, _)| v == current).unwrap_or(0);
    let state_id = id.with("liquid_state");
    let pass = ui.ctx().cumulative_pass_nr();
    let mut state = ui
        .data(|d| d.get_temp::<SegmentedState>(state_id))
        .unwrap_or_else(|| SegmentedState {
            motion: Motion::new(current_idx, slot_w),
            last_pass: pass,
        });
    let motion = &mut state.motion;
    if pass > state.last_pass + 1 {
        motion.cancel();
        motion.snap();
    }
    state.last_pass = pass;
    motion.sync(current_idx, slot_w, count);

    // The track captures the gesture. Only its individual radio buttons take Tab focus.
    let track_response = ui
        .interact(
            track.expand2(vec2(12.0, 4.0)),
            id.with("track"),
            Sense::click_and_drag() - Sense::focusable_noninteractive(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let slot = |i: usize| {
        Rect::from_min_size(
            inner.min + vec2(slot_w * i as f32, 0.0),
            vec2(slot_w, inner.height()),
        )
    };
    let buttons: Vec<_> = choices
        .iter()
        .enumerate()
        .map(|(i, &(_, label))| {
            ui.interact(slot(i), id.with(label), Sense::focusable_noninteractive())
        })
        .collect();
    if let Some(icons) = &icons {
        if let Some(position) = ui.input(|i| i.pointer.hover_pos()) {
            let index = ((position.x - inner.left()) / slot_w).floor() as usize;
            track_response
                .clone()
                .on_hover_text((icons.help)(choices[index.min(count - 1)].0));
        }
    }
    if pointer_input(ui, &track_response, inner, motion, count) {
        buttons[motion.committed].request_focus();
    }

    let focused = buttons.iter().position(Response::has_focus);
    let activation = if ui.is_enabled() {
        let accessible = ui.input(|input| {
            buttons
                .iter()
                .position(|b| input.has_accesskit_action_request(b.id, accesskit::Action::Click))
        });
        accessible.or_else(|| focused.and_then(|i| keyboard_input(ui, i, count)))
    } else {
        None
    };
    if let Some(i) = activation {
        motion.cancel();
        motion.jump(i, true);
        buttons[i].request_focus();
    }
    let focused = buttons.iter().position(Response::has_focus);
    if let Some(i) = focused {
        // egui installs a focus lock only after this ID also held focus on the previous pass.
        // Finish that handoff in this frame so the very next arrow cannot move focus twice.
        if buttons[i].gained_focus() {
            ui.ctx()
                .request_discard("Initialize horizontal navigation on the focused tab");
        }
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                buttons[i].id,
                egui::EventFilter {
                    horizontal_arrows: true,
                    ..Default::default()
                },
            )
        });
    }
    for (i, (button, &(value, label))) in buttons.iter().zip(choices).enumerate() {
        button.widget_info(|| {
            WidgetInfo::selected(
                WidgetType::RadioButton,
                ui.is_enabled(),
                i == motion.committed,
                label,
            )
        });
        ui.ctx().accesskit_node_builder(button.id, |node| {
            node.add_action(accesskit::Action::Click);
            if let Some(icons) = &icons {
                node.set_description((icons.help)(value));
            }
        });
    }
    if ui.style().animation_time <= 0.0 {
        motion.snap();
    } else if !motion.settled() && !ui.ctx().will_discard() {
        motion.step(ui.input(|i| i.stable_dt.clamp(0.001, 0.033)));
        if !motion.settled() {
            ui.ctx().request_repaint();
        }
    }
    let scale = motion.track_scale;
    let center = track.center();
    let shift = vec2(motion.track_shift_x, 0.0);
    let visual = |rect: Rect| {
        Rect::from_center_size(
            center + (rect.center() - center) * scale + shift,
            rect.size() * scale,
        )
    };
    let paint = ui.painter();
    let bar = visual(track);
    if icons.is_some() {
        glass::surface(ui, bar, (bar.height() * 0.5).round() as u8, glass);
    } else {
        paint.add(
            RectShape::new(
                bar,
                bar.height() * 0.5,
                colors.glass_seg_track,
                Stroke::new(1.0_f32, colors.glass_divider),
                StrokeKind::Inside,
            )
            .with_round_to_pixels(false),
        );
    }

    let energy = motion.energy();
    let height =
        (inner.height() * (1.0 + LIFT_HEIGHT * energy) * motion.h_scale).max(inner.height() * 0.74);
    let cx = inner.left() + (motion.left + motion.right) * 0.5;
    let drop = visual(Rect::from_center_size(
        pos2(cx, center.y + motion.y),
        vec2(motion.right - motion.left, height),
    ));
    let max_radius = if icons.is_some() { 0.5 } else { 0.48 };
    let radius = (drop.height() * 0.5).min(drop.width() * max_radius);
    let rest = 1.0 - energy;
    if rest > 0.004 {
        paint.rect_filled(drop, radius, colors.glass_seg_active.gamma_multiply(rest));
    }
    if glass.is_none() && energy > 0.004 {
        paint.rect_stroke(
            drop,
            radius,
            Stroke::new(1.0_f32, colors.text.gamma_multiply(0.18 * energy)),
            StrokeKind::Inside,
        );
    }

    let mask = drop.shrink(1.0);
    let clip = ui.clip_rect();
    let middle = clip.with_min_x(mask.left()).with_max_x(mask.right());
    let outside = [
        clip.with_max_x(mask.left()),
        clip.with_min_x(mask.right()),
        middle.with_max_y(mask.top()),
        middle.with_min_y(mask.bottom()),
    ];
    for (i, &(value, label)) in choices.iter().enumerate() {
        if let Some(icons) = &icons {
            let at = visual(slot(i)).center();
            let side = 20.0_f32.min(slot_w).min(inner.height()) * scale;
            let icon = Rect::from_center_size(at, vec2(side, side));
            for band in outside {
                if band.is_positive() && band.intersects(icon) {
                    (icons.draw)(&paint.with_clip_rect(band), icon, value, colors.secondary);
                }
            }
            if mask.intersects(icon) {
                (icons.draw)(&paint.with_clip_rect(mask), icon, value, colors.accent);
            }
            continue;
        }
        let mut text = paint.layout_no_wrap(
            label.to_owned(),
            FontId::proportional(13.0),
            Color32::PLACEHOLDER,
        );
        let origin = (slot(i).center() - text.mesh_bounds.center().to_vec2())
            .round_to_pixels(paint.pixels_per_point());
        if scale != 1.0 || shift.x != 0.0 {
            // Anchor once on the pixel grid. Move the same glyphs with the track at subpixel precision.
            let transform = TSTransform::new((origin - center) * (scale - 1.0) + shift, scale);
            let galley = Arc::make_mut(&mut text);
            for row in &mut galley.rows {
                row.visuals.mesh.transform(transform);
                row.visuals.mesh_bounds = transform * row.visuals.mesh_bounds;
            }
            galley.mesh_bounds = transform * galley.mesh_bounds;
            galley.rect = transform * galley.rect;
        }
        let glyphs = text.mesh_bounds.translate(origin.to_vec2());
        for band in outside {
            if band.is_positive() && band.intersects(glyphs) {
                paint
                    .with_clip_rect(band)
                    .galley(origin, text.clone(), colors.secondary);
            }
        }
        if mask.intersects(glyphs) {
            paint
                .with_clip_rect(mask)
                .galley(origin, text, colors.accent);
        }
    }
    if energy > 0.004 {
        glass::droplet(ui, drop, radius, energy, glass);
    }
    let selected = choices[motion.committed].0;
    ui.data_mut(|d| d.insert_temp(state_id, state));
    selected
}

fn pointer_input(
    ui: &Ui,
    response: &Response,
    inner: Rect,
    motion: &mut Motion,
    count: usize,
) -> bool {
    let owns_press = response.is_pointer_button_down_on()
        || response.clicked_by(PointerButton::Primary)
        || response.drag_stopped();
    let scale = motion.track_scale;
    let shift = motion.track_shift_x;
    let to_local =
        |x: f32| inner.center().x + (x - inner.center().x - shift) / scale - inner.left();
    ui.input(|input| {
        if !input.focused
            || !response.enabled()
            || input.events.iter().any(|e| {
                matches!(
                    e,
                    Event::Touch {
                        phase: egui::TouchPhase::Cancel,
                        ..
                    }
                )
            })
        {
            motion.cancel();
            return false;
        }
        let p = &input.pointer;
        let mut focus = false;
        for event in &input.events {
            match *event {
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: true,
                    ..
                } if owns_press && response.interact_rect.contains(pos) => {
                    motion.press(to_local(pos.x), [pos.x, pos.y], input.time, count);
                    focus = true;
                }
                Event::PointerMoved(pos) if motion.dragging => {
                    motion.pointer(to_local(pos.x), [pos.x, pos.y], input.time, count);
                }
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: false,
                    ..
                } if motion.dragging => {
                    motion.pointer(to_local(pos.x), [pos.x, pos.y], input.time, count);
                    motion.release(input.time, count);
                    focus = true;
                }
                _ => {}
            }
        }
        if motion.dragging {
            if !p.primary_down() {
                motion.cancel();
            } else if let Some(pos) = p.interact_pos() {
                motion.pointer(to_local(pos.x), [pos.x, pos.y], input.time, count);
            }
        }
        focus
    })
}

fn keyboard_input(ui: &Ui, focused: usize, count: usize) -> Option<usize> {
    let mut index = focused;
    let mut handled = false;
    ui.input_mut(|input| {
        input.events.retain(|event| {
            let Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = event
            else {
                return true;
            };
            if !modifiers.is_none() {
                return true;
            }
            match key {
                Key::ArrowLeft => index = index.saturating_sub(1),
                Key::ArrowRight => index = (index + 1).min(count - 1),
                Key::Space | Key::Enter => {}
                _ => return true,
            }
            handled = true;
            false
        });
    });
    handled.then_some(index)
}
