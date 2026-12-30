use super::menus::{compact_option, popup, popup_frame, selector, MenuStyle};
use crate::{
    agents::{
        models::{self, effort_name, Catalog, ModelChoice},
        Agent, Conversation, Job, Settings,
    },
    settings::controls::{self as widgets, Symbol, Tone},
    theme::Palette,
};
use eframe::egui::{
    self, vec2, CursorIcon, Event, FontId, Id, Key, Rect, Response, ScrollArea, Sense, TextEdit,
    Ui, WidgetInfo, WidgetType,
};
use std::{
    collections::HashMap,
    path::Path,
    time::{Duration, Instant},
};

const REFRESH_INTERVAL: Duration = Duration::from_secs(300);
const RECHECK_INTERVAL: Duration = Duration::from_secs(30);
const MODEL_MENU_WIDTH: f32 = 216.0;

impl Conversation {
    pub(super) fn select_model(&mut self, model: String) -> bool {
        if self.model == model {
            return false;
        }
        self.model = model;
        self.effort.clear();
        self.fast = None;
        self.audio_input = false;
        true
    }
}

#[derive(Default)]
pub(crate) struct ModelMenu {
    sources: HashMap<Id, ModelSource>,
}

#[derive(Default)]
pub(crate) struct ModelSource {
    job: Option<Job<Catalog>>,
    last_request: Option<Instant>,
    catalog: Option<Catalog>,
    error: Option<String>,
}

impl ModelSource {
    fn poll(&mut self) {
        if let Some(result) = Job::take_result(&mut self.job) {
            match result {
                Ok(catalog) if !catalog.choices.is_empty() => {
                    self.catalog = Some(catalog);
                    self.error = None;
                }
                Ok(_) => self.error = Some("当前连接没有返回可选模型。".into()),
                Err(error) => self.error = Some(error),
            }
        }
    }

    fn fetch(
        &mut self,
        ui: &Ui,
        interval: Duration,
        load: impl FnOnce() -> Result<Job<Catalog>, String>,
    ) {
        if self.job.is_some() {
            return;
        }
        let age = self.last_request.map_or(Duration::MAX, |at| at.elapsed());
        if age < interval {
            ui.ctx().request_repaint_after(interval - age);
            return;
        }
        // A hidden node may not poll the result until long after the request finished.
        self.last_request = Some(Instant::now());
        match load() {
            Ok(job) => self.job = Some(job),
            Err(error) => self.error = Some(error),
        }
    }
}

impl ModelMenu {
    fn source(&mut self, settings: &Settings, chat: &Conversation) -> &mut ModelSource {
        let agent = chat.agent.id();
        let local = settings.local.get(&agent);
        let active = local.and_then(|l| l.cli_active_account);
        let profile = chat
            .account_id
            .and_then(|id| local?.accounts.iter().find(|p| p.id == id));
        let provider = chat
            .provider
            .as_deref()
            .and_then(|id| settings.provider(id));
        let key = Id::new((
            &agent,
            chat.harness_route(),
            settings.command(&chat.agent),
            chat.account_id,
            active,
            profile.map(|p| p.needs_login),
            chat.provider.as_deref(),
            provider.map(|p| (&p.base_url, p.protocol.name(), p.has_key)),
        ));
        let source = self.sources.entry(key).or_default();
        source.poll();
        source
    }

    pub(super) fn list(
        &mut self,
        ui: &Ui,
        root: &Path,
        settings: &Settings,
        chat: &Conversation,
    ) -> Result<serde_json::Value, String> {
        use serde_json::json;
        if !settings.enabled(&chat.agent)
            || (chat.provider.is_none() && matches!(chat.agent, Agent::Plugin(_)))
        {
            return Err("此连接没有可用的模型列表".into());
        }
        let source = self.source(settings, chat);
        source.fetch(ui, RECHECK_INTERVAL, || {
            models::load(ui.ctx(), root, settings, chat)
        });
        let Some(catalog) = &source.catalog else {
            return if source.job.is_some() {
                Ok(json!({"loading":true}))
            } else {
                Err("读取模型列表失败，请查看会话中的模型菜单。".into())
            };
        };
        let choices = catalog
            .choices
            .iter()
            .map(|model| {
                json!({
                    "id":model.id,
                    "variants":model.variants.iter().map(|v| &v.id).collect::<Vec<_>>(),
                    "efforts":catalog.efforts(&model.id).iter().map(|e| &e.id).collect::<Vec<_>>(),
                    "fast":catalog.fast_mode(&model.id).is_some(),
                })
            })
            .collect::<Vec<_>>();
        Ok(
            json!({"models":choices, "loading":source.job.is_some(), "stale":source.error.is_some()}),
        )
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        bounds: Rect,
        root: &Path,
        settings: &Settings,
        chat: &mut Conversation,
        query: &mut String,
    ) -> bool {
        let provider = chat
            .provider
            .as_deref()
            .and_then(|id| settings.provider(id));
        let harness = chat.agent == Agent::DeepSeek && settings.enabled(&chat.agent);
        let builtin = chat.provider.is_none()
            && settings.enabled(&chat.agent)
            && matches!(
                chat.agent,
                Agent::Codex | Agent::Claude | Agent::Antigravity | Agent::DeepSeek
            );
        let source = self.source(settings, chat);
        if (builtin || harness)
            && ui.is_enabled()
            && ui.is_rect_visible(bounds)
            && ui.input(|i| i.focused)
        {
            let interval = if (harness && source.error.is_some())
                || ui.input(|i| i.events.contains(&Event::WindowFocused(true)))
            {
                RECHECK_INTERVAL
            } else {
                REFRESH_INTERVAL
            };
            source.fetch(ui, interval, || {
                models::load(ui.ctx(), root, settings, chat)
            });
        }
        let automatic = provider
            .map(|p| p.model.trim())
            .filter(|id| !id.is_empty())
            .or_else(|| {
                source
                    .catalog
                    .as_ref()
                    .filter(|_| source.error.is_none())?
                    .default
                    .as_deref()
            });
        let name = if chat.model.trim().is_empty() {
            automatic.unwrap_or(if source.job.is_some() {
                "读取模型…"
            } else if source.error.is_some() {
                "读取失败"
            } else if builtin {
                "CLI 默认"
            } else {
                "默认模型"
            })
        } else {
            chat.model.trim()
        };
        let choice = source.catalog.as_ref().and_then(|c| c.choice(name));
        let label = choice.map_or(name, |c| c.name.as_str());
        let variants = choice.map_or(&[][..], |c| c.variants.as_slice());
        let variant = variants.iter().find(|v| v.id == name);
        let codex = builtin && chat.agent == Agent::Codex;
        chat.audio_input = codex && choice.is_some_and(|model| model.audio_input);
        let model = if chat.model.is_empty() {
            automatic
        } else {
            Some(chat.model.as_str())
        };
        let catalog = source.catalog.as_ref().zip(model);
        let mut changed = false;
        if let Some((c, id)) = catalog.filter(|_| (codex || harness) && source.error.is_none()) {
            if !chat.effort.is_empty() && !c.efforts(id).iter().any(|e| e.id == chat.effort) {
                chat.effort.clear();
                changed = true;
            }
            if chat.fast.is_some() && c.fast_mode(id).is_none() {
                chat.fast = None;
                changed = true;
            }
        }
        let show_effort = (codex || harness)
            && (!chat.effort.is_empty()
                || chat.fast.is_some()
                || catalog
                    .is_none_or(|(c, id)| !c.efforts(id).is_empty() || c.fast_mode(id).is_some()));
        let active_effort = if chat.effort.is_empty() {
            catalog.and_then(|(c, id)| c.default_effort(id))
        } else {
            Some(chat.effort.as_str())
        };
        let compact = bounds.width() < 292.0;
        let model_bounds = if variant.is_some() {
            bounds.with_max_x(bounds.right() - if compact { 110.0 } else { 174.0 })
        } else if show_effort {
            let text = active_effort.map_or("思考深度", effort_name);
            let width = ui
                .painter()
                .layout_no_wrap(
                    text.into(),
                    FontId::proportional(13.0),
                    ui.visuals().text_color(),
                )
                .size()
                .x;
            // Keep the model readable by reducing the effort selector to its icon first.
            let full = 55.0 + width.min(70.0);
            let reserved = if bounds.width() - full < 78.0 {
                52.0
            } else {
                full
            };
            bounds.with_max_x(bounds.right() - reserved)
        } else {
            bounds
        };
        let trigger = selector(ui, model_bounds, "模型", label, MenuStyle::Compact);
        let mut picked = None;
        let effort_bounds = bounds.with_min_x(trigger.rect.right() + 2.0);
        if let Some(current) = variant {
            let label = if compact {
                current.effort.clone()
            } else {
                format!("思考深度 · {}", current.effort)
            };
            let button = selector(
                ui,
                effort_bounds,
                "思考深度",
                &label,
                MenuStyle::Icon(Symbol::Effort),
            );
            popup(ui, &button, 144.0, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for v in variants {
                    if compact_option(ui, &v.effort, None, v.id == current.id) {
                        picked = Some(v.id.clone());
                    }
                }
            });
        } else if show_effort {
            let previous = chat.fast;
            if let Some(id) = effort_menu(
                ui,
                effort_bounds,
                source,
                model,
                active_effort,
                &mut chat.fast,
            ) {
                chat.effort = id;
                changed = true;
            }
            changed |= previous != chat.fast;
        }
        let default_label = if let Some(id) = automatic {
            let name = source
                .catalog
                .as_ref()
                .and_then(|c| c.choice(id))
                .map_or(id, |c| c.name.as_str());
            if builtin {
                format!("跟随 CLI · {name}")
            } else {
                format!("账号默认 · {name}")
            }
        } else if builtin {
            "跟随 CLI 默认模型".to_owned()
        } else {
            "默认模型".to_owned()
        };
        let load = (builtin || provider.is_some())
            .then_some(|| models::load(ui.ctx(), root, settings, chat));
        picked =
            picked.or_else(|| source.pick(ui, &trigger, &chat.model, &default_label, query, load));
        if let Some(model) = picked {
            ui.memory_mut(|m| m.close_popup());
            changed |= chat.select_model(model);
        }
        changed
    }
}

impl ModelSource {
    pub(crate) fn pick(
        &mut self,
        ui: &Ui,
        trigger: &Response,
        current: &str,
        default_label: &str,
        query: &mut String,
        load: Option<impl Fn() -> Result<Job<Catalog>, String>>,
    ) -> Option<String> {
        let mut picked = None;
        let width = MODEL_MENU_WIDTH
            .max(trigger.rect.width() - egui::Frame::popup(ui.style()).total_margin().sum().x);
        popup_frame(ui, trigger, width, |ui| {
            self.poll();
            if trigger.clicked() {
                query.clear();
                if let Some(load) = &load {
                    self.fetch(ui, RECHECK_INTERVAL, load);
                }
            }
            let can_read = load.is_some();
            let mut refresh = false;
            let mut enter = false;
            let mut reset_scroll = trigger.clicked();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let width = ui.available_width()
                    - if can_read {
                        28.0 + ui.spacing().item_spacing.x
                    } else {
                        0.0
                    };
                let r = widgets::input(
                    ui,
                    trigger.id,
                    width,
                    TextEdit::singleline(query),
                    "搜索模型或输入 ID",
                );
                if trigger.clicked() {
                    r.request_focus();
                }
                reset_scroll |= r.changed();
                enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                if can_read {
                    if self.job.is_some() {
                        ui.add_sized(vec2(28.0, 28.0), eframe::egui::Spinner::new().size(16.0));
                    } else {
                        refresh = widgets::icon_button(ui, Symbol::Refresh, "刷新模型", 8)
                            .on_hover_text("刷新模型列表")
                            .clicked();
                    }
                }
            });
            ui.add_space(3.0);
            let mut scroll = ScrollArea::vertical().auto_shrink([false, true]);
            if reset_scroll {
                scroll = scroll.vertical_scroll_offset(0.0);
            }
            scroll.show(ui, |ui| {
                ui.set_width(width);
                if let Some(error) = self.error.as_ref().filter(|_| self.job.is_none()) {
                    ui.colored_label(Palette::from_visuals(ui.visuals()).secondary, error);
                    refresh |=
                        widgets::button(ui, "重试", Some(Symbol::Refresh), Tone::Quiet).clicked();
                } else if self.catalog.is_none() && self.job.is_some() {
                    ui.weak("正在读取可用模型…");
                }
                if self.catalog.is_some() && self.error.is_some() {
                    ui.weak("以下是上次成功读取的模型。");
                }
                let list = self
                    .catalog
                    .as_ref()
                    .map_or(&[][..], |c| c.choices.as_slice());
                picked = choices(ui, list, default_label, current, query.trim(), enter);
            });
            if let Some(load) = load.filter(|_| refresh) {
                self.fetch(ui, Duration::ZERO, load);
            }
        });
        picked
    }
}

fn fast_toggle(ui: &mut Ui, fast: &models::FastMode, selected: &mut Option<bool>) {
    let colors = Palette::from_visuals(ui.visuals());
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
    let mut enabled = selected.unwrap_or(fast.default);
    if r.clicked() {
        enabled = !enabled;
        *selected = Some(enabled);
    }
    r.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::Checkbox,
            ui.is_enabled(),
            enabled,
            "快速模式 Fast",
        )
    });
    let p = ui.painter();
    colors.interaction(p, &r, rect, 8, false);
    widgets::paint_switch(ui, r.id, rect.right_center() - vec2(25.0, 0.0), enabled);
    let text = rect
        .with_min_x(rect.left() + 10.0)
        .with_max_x(rect.right() - 48.0);
    widgets::text_line(ui, text, "Fast", FontId::proportional(13.0), colors.text);
    let note = if let Some((rate, detail)) = fast
        .description
        .as_deref()
        .and_then(|s| s.split_once("x speed"))
    {
        widgets::text_line(
            ui,
            text.with_min_x(text.left() + 30.0),
            &format!("{rate}×"),
            FontId::proportional(12.0),
            colors.secondary,
        );
        if detail.contains("increased usage") {
            format!("{rate} 倍生成速度，消耗更多额度")
        } else {
            format!("{rate} 倍生成速度")
        }
    } else {
        "加快生成速度，可能消耗更多额度".into()
    };
    r.on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(note);
}

fn effort_menu(
    ui: &mut Ui,
    bounds: Rect,
    source: &ModelSource,
    model: Option<&str>,
    active: Option<&str>,
    fast_override: &mut Option<bool>,
) -> Option<String> {
    let catalog = source.catalog.as_ref().zip(model);
    let levels = catalog.map_or(&[][..], |(c, id)| c.efforts(id));
    let fast = catalog.and_then(|(c, id)| c.fast_mode(id));
    let enabled = fast_override.unwrap_or_else(|| fast.is_some_and(|f| f.default));
    let speed_only = fast.is_some() && levels.is_empty();
    let mut picked = None;
    let current = if speed_only {
        if enabled {
            "快速"
        } else {
            "标准"
        }
    } else {
        active.map_or("思考深度", effort_name)
    };
    let icon = if enabled {
        Symbol::Bolt
    } else {
        Symbol::Effort
    };
    let kind = if speed_only {
        "生成速度"
    } else {
        "思考深度"
    };
    let r = selector(ui, bounds, kind, current, MenuStyle::Icon(icon));
    popup(ui, &r, 144.0, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        if levels.is_empty() && fast.is_none() {
            ui.label(if source.job.is_some() {
                "正在读取可选档位…"
            } else if source.error.is_some() {
                "请在模型菜单中重试。"
            } else {
                "当前模型未提供可选档位。"
            });
            return;
        }
        for level in levels {
            if compact_option(
                ui,
                effort_name(&level.id),
                level.description.as_deref(),
                active == Some(level.id.as_str()),
            ) {
                picked = Some(level.id.clone());
            }
        }
        if let Some(fast) = fast {
            if !speed_only {
                menu_divider(ui);
            }
            fast_toggle(ui, fast, fast_override);
        }
    });
    picked
}

fn menu_divider(ui: &mut Ui) {
    ui.add_space(3.0);
    widgets::divider(ui);
    ui.add_space(3.0);
}

fn choices(
    ui: &mut Ui,
    list: &[ModelChoice],
    default: &str,
    current: &str,
    query: &str,
    enter: bool,
) -> Option<String> {
    ui.spacing_mut().item_spacing.y = 0.0;
    let filter = query.to_lowercase();
    if filter.is_empty() {
        if compact_option(ui, default, None, current.is_empty()) {
            return Some(String::new());
        }
        if !list.is_empty() {
            menu_divider(ui);
        }
        if !current.is_empty() && !list.iter().any(|choice| choice.contains(current)) {
            compact_option(ui, current, None, true);
        }
    }

    let mut first = None;
    let mut exact = None;
    for choice in list {
        let mut id = if choice.contains(current) {
            current
        } else {
            choice.id.as_str()
        };
        if !filter.is_empty() {
            // Search original CLI names and IDs while showing one row per model.
            let variants = choice
                .variants
                .iter()
                .map(|v| (v.id.as_str(), v.name.as_str()));
            let mut matched = None;
            for (value, name) in std::iter::once((id, choice.name.as_str())).chain(variants) {
                let (key, label) = (value.to_lowercase(), name.to_lowercase());
                if key == filter || label == filter {
                    exact = Some(value);
                    matched = Some(value);
                    break;
                }
                if key.contains(&filter) || label.contains(&filter) {
                    matched.get_or_insert(value);
                }
            }
            let Some(value) = matched else { continue };
            id = value;
            first.get_or_insert(id);
        }
        let hint = (choice.name != id).then_some(id);
        if compact_option(ui, &choice.name, hint, id == current) {
            return Some(id.to_owned());
        }
    }
    if !filter.is_empty() {
        if enter {
            return Some(exact.or(first).unwrap_or(query).to_owned());
        }
        if exact.is_none() && compact_option(ui, &format!("使用自定义 ID「{query}」"), None, false)
        {
            return Some(query.to_owned());
        }
    }
    None
}
