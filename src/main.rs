#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod agent_settings;
mod agents;
mod attachments;
mod canvas_actions;
mod canvas_store;
#[cfg(windows)]
mod caption;
mod composer;
mod controls;
mod diagnostics;
mod glass;
mod home;
mod logo;
mod node_plugins;
mod project;
#[cfg(windows)]
mod restart;
mod settings;
mod shell;
#[cfg(windows)]
mod text_drop;
mod theme;
mod viewport;

use canvas_store::CanvasStore;
use controls::Action;
use eframe::egui::{
    self, vec2, CursorIcon, FontData, FontDefinitions, FontFamily, Key, PointerButton, Rect, Sense,
    Stroke, StrokeKind,
};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};
use viewport::Viewport;

const RECENT_PROJECTS: &str = "recent_project_folders";
const SIDEBAR_PROJECTS: &str = "sidebar_project_folders";
const CLEAR_GLASS: &str = "clear_glass";
const AGENTS: &str = "agent_settings";
const CANVASES: &str = "project_chat_nodes";
const LAST_VIEW: &str = "last_view";
const DEFAULT_WINDOW_SIZE: egui::Vec2 = vec2(1264.0, 848.0);
const MIN_WINDOW_SIZE: egui::Vec2 = vec2(540.0, 420.0);

fn settings_shortcut() -> egui::KeyboardShortcut {
    egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, Key::Comma)
}

fn window_title(active: Option<&Path>) -> String {
    let name = active
        .map(|p| p.file_name().unwrap_or(p.as_os_str()).to_string_lossy())
        .unwrap_or_else(|| "主页".into());
    format!("{name} · GMCanvas")
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--canvas-mcp")) {
        return agents::serve_canvas_mcp().map_err(Into::into);
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--codex-provider-auth"))
    {
        return agents::account::serve_key().map_err(Into::into);
    }
    let resume = std::env::args_os().any(|arg| arg == "--resume");
    diagnostics::init(resume);
    let result = run(resume);
    match &result {
        Ok(()) => diagnostics::event("exit ok"),
        Err(error) => diagnostics::event(format_args!("exit error: {error}")),
    }
    result
}

fn run(resume: bool) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(windows)]
    let restart = restart::Restart::new(resume)?;
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png"))
        .expect("bundled canvas icon");
    let logo = logo::SidebarLogo::new(&icon);
    let options = eframe::NativeOptions {
        #[cfg(windows)]
        event_loop_builder: Some(attachments::paste_hook()),
        viewport: egui::ViewportBuilder::default()
            .with_title(window_title(None))
            // Windows only allows one OLE target per window. Ours accepts both files and text.
            .with_drag_and_drop(!cfg!(windows))
            .with_inner_size(DEFAULT_WINDOW_SIZE)
            .with_icon(icon)
            .with_min_inner_size(MIN_WINDOW_SIZE),
        window_builder: Some(Box::new(|mut window| {
            // eframe has already applied the previous session's size and position here.
            if window
                .inner_size
                .is_some_and(|size| size.x < MIN_WINDOW_SIZE.x || size.y < MIN_WINDOW_SIZE.y)
            {
                window.inner_size = Some(DEFAULT_WINDOW_SIZE);
                window.position = None;
            }
            window
        })),
        ..Default::default()
    };
    eframe::run_native(
        "GMCanvas",
        options,
        Box::new(move |cc| {
            cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
            load_ui_font(&cc.egui_ctx);
            theme::configure(&cc.egui_ctx);
            let recent: Vec<PathBuf> = cc
                .storage
                .and_then(|s| eframe::get_value(s, RECENT_PROJECTS))
                .unwrap_or_default();
            let sidebar_projects = cc
                .storage
                .and_then(|s| eframe::get_value(s, SIDEBAR_PROJECTS))
                .unwrap_or_else(|| recent.clone());
            let clear_glass = cc
                .storage
                .and_then(|s| eframe::get_value(s, CLEAR_GLASS))
                .unwrap_or(true);
            let mut glass = cc.gl.as_deref().and_then(glass::Glass::new);
            if let Some(glass) = &mut glass {
                glass.set_clear(clear_glass);
            }
            let mut agents = cc
                .storage
                .and_then(|s| eframe::get_value(s, AGENTS))
                .unwrap_or_default();
            let mut settings_ui = agent_settings::State::default();
            settings_ui.sync_cli(&cc.egui_ctx, &mut agents, false);
            agents.clear_removed_defaults();
            let dir = eframe::storage_dir("GMCanvas").ok_or("无法定位 GMCanvas 的数据目录")?;
            let mut store = CanvasStore::new(dir.join("canvases"));
            let (mut canvases, mut project_error) = cc
                .storage
                .map(|s| store.migrate(s, &agents))
                .unwrap_or_default();
            for canvas in canvases.values_mut() {
                for node in &mut canvas.nodes {
                    node.move_config_warnings(&mut agents);
                }
            }
            agents.refresh_codex_warnings();
            let (active, settings_open): (Option<PathBuf>, bool) = if resume {
                cc.storage
                    .and_then(|s| eframe::get_value(s, LAST_VIEW))
                    .unwrap_or_else(|| (recent.first().cloned(), false))
            } else {
                (None, false)
            };
            let active = active.filter(|p| {
                if !p.is_dir() {
                    return false;
                }
                if let Err(error) = store.open(&mut canvases, p) {
                    project_error = Some(error);
                    return false;
                }
                true
            });
            if active.is_some() {
                cc.egui_ctx
                    .send_viewport_cmd(egui::ViewportCommand::Title(window_title(
                        active.as_deref(),
                    )));
            }
            #[cfg(windows)]
            restart::remove_previous_image();
            diagnostics::event(format_args!(
                "initialized project_open={} load_error={}",
                active.is_some(),
                project_error.is_some()
            ));
            Ok(Box::new(CanvasApp {
                #[cfg(windows)]
                restart,
                #[cfg(windows)]
                _drop_window: text_drop::Window::register(cc),
                glass,
                clear_glass,
                settings_open,
                settings_ui,
                agents,
                canvases,
                store,
                logo,
                active,
                recent,
                sidebar_projects,
                project_error,
            }))
        }),
    )?;
    // FileStorage has finished its final asynchronous write before the new window reads it.
    #[cfg(windows)]
    restart::resume_if_requested()?;
    Ok(())
}

fn load_ui_font(ctx: &egui::Context) {
    let windows_dir = std::env::var_os("WINDIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_default();
    let mut fonts = FontDefinitions::default();
    for (name, paths) in [
        (
            "cjk",
            vec![
                windows_dir.join("Fonts/msyh.ttc"),
                "/System/Library/Fonts/PingFang.ttc".into(),
                "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc".into(),
            ],
        ),
        (
            "system-ui",
            vec![
                windows_dir.join("Fonts/segoeui.ttf"),
                "/System/Library/Fonts/SFNS.ttf".into(),
            ],
        ),
    ] {
        if let Some(bytes) = paths.iter().find_map(|path| std::fs::read(path).ok()) {
            fonts
                .font_data
                .insert(name.into(), FontData::from_owned(bytes).into());
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, name.into());
            if name == "cjk" {
                fonts
                    .families
                    .entry(FontFamily::Monospace)
                    .or_default()
                    .push(name.into());
            }
        }
    }
    let mut titles = fonts.families[&FontFamily::Proportional].clone();
    for (name, paths) in [
        (
            "heading-cjk",
            vec![
                windows_dir.join("Fonts/msyhbd.ttc"),
                "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc".into(),
            ],
        ),
        (
            "heading-latin",
            vec![
                windows_dir.join("Fonts/seguisb.ttf"),
                "/System/Library/Fonts/Supplemental/Arial Bold.ttf".into(),
                "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf".into(),
            ],
        ),
    ] {
        if let Some(bytes) = paths.iter().find_map(|path| std::fs::read(path).ok()) {
            fonts
                .font_data
                .insert(name.into(), FontData::from_owned(bytes).into());
            titles.insert(0, name.into());
        }
    }
    // Keep the semibold Latin face in both themes. Light CJK headings use
    // the regular UI face, since the available YaHei heading is a full bold.
    let mut light_titles = titles.clone();
    light_titles.retain(|name| name != "heading-cjk");
    fonts
        .families
        .insert(theme::title_family(false), light_titles);
    fonts.families.insert(theme::title_family(true), titles);
    ctx.set_fonts(fonts);
}

struct CanvasApp {
    #[cfg(windows)]
    restart: restart::Restart,
    #[cfg(windows)]
    _drop_window: Option<text_drop::Window>,
    glass: Option<glass::Glass>,
    clear_glass: bool,
    settings_open: bool,
    settings_ui: agent_settings::State,
    agents: agents::Settings,
    logo: logo::SidebarLogo,
    active: Option<PathBuf>,
    recent: Vec<PathBuf>,
    sidebar_projects: Vec<PathBuf>,
    canvases: HashMap<PathBuf, ProjectCanvas>,
    store: CanvasStore,
    project_error: Option<String>,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct ProjectCanvas {
    view: Viewport,
    nodes: Vec<composer::Node>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    cards: Vec<composer::Card>,
    #[serde(skip)]
    history: composer::History,
    #[serde(skip)]
    box_selection: HashSet<uuid::Uuid>,
    #[serde(skip)]
    models: composer::ModelMenu,
    #[serde(skip)]
    hand: bool,
    #[serde(skip)]
    wheel_anchor: Option<egui::Pos2>,
}

impl ProjectCanvas {
    fn load(
        storage: &dyn eframe::Storage,
        settings: &agents::Settings,
    ) -> Option<HashMap<PathBuf, Self>> {
        if let Some(saved) = eframe::get_value(storage, CANVASES) {
            return Some(saved);
        }
        // Only fall back when the newer key is absent, never on a decode failure.
        if storage.get_string(CANVASES).is_some() {
            return None;
        }
        // The old composer created a blank conversation just by visiting a project.
        let chats: HashMap<PathBuf, agents::Conversation> =
            match eframe::get_value(storage, "project_conversations") {
                Some(chats) => chats,
                None if storage.get_string("project_conversations").is_some() => return None,
                None => return Some(HashMap::new()),
            };
        let default_agent = settings.default_agent();
        Some(
            chats
                .into_iter()
                .filter(|(_, chat)| {
                    !chat.turns.is_empty()
                        || !chat.draft.is_empty()
                        || chat.agent != default_agent
                        || chat.account_id.is_some()
                        || chat.provider.is_some()
                        || !chat.model.is_empty()
                        || !chat.effort.is_empty()
                        || chat.fast.is_some()
                })
                .map(|(root, chat)| {
                    (
                        root,
                        Self {
                            nodes: vec![composer::Node::new(chat)],
                            ..Default::default()
                        },
                    )
                })
                .collect(),
        )
    }

    fn apply(&mut self, action: Action, rect: Rect) {
        match action {
            Action::ZoomIn => self.view.zoom_step(1.25, rect.center(), rect),
            Action::ZoomOut => self.view.zoom_step(0.8, rect.center(), rect),
            Action::ResetZoom => self.view.zoom_to(1.0, rect.center(), rect),
            Action::Select => self.hand = false,
            Action::Hand => self.hand = true,
            Action::Home => self.view = Viewport::default(),
        }
    }

    fn interact_canvas(
        &mut self,
        ui: &mut egui::Ui,
    ) -> (Option<egui::Pos2>, Option<egui::Pos2>, bool, Option<Rect>) {
        let rect = ui.max_rect();
        let canvas = ui.allocate_rect(rect, Sense::click_and_drag());
        if canvas.drag_started() {
            ui.memory_mut(|m| m.close_popup());
            canvas.request_focus();
        }
        let canvas_keys = canvas.has_focus() || !ui.ctx().wants_keyboard_input();
        if canvas_keys {
            let delta = ui.input(|i| {
                let horizontal =
                    i.num_presses(Key::ArrowLeft) as f32 - i.num_presses(Key::ArrowRight) as f32;
                let vertical =
                    i.num_presses(Key::ArrowUp) as f32 - i.num_presses(Key::ArrowDown) as f32;
                vec2(horizontal, vertical) * 48.0
            });
            self.view.pan(delta);
        }
        let (space, scroll, zoom, pointer, origin) = ui.input(|i| {
            (
                i.key_down(Key::Space),
                i.smooth_scroll_delta,
                i.zoom_delta(),
                i.pointer.interact_pos(),
                i.pointer.press_origin(),
            )
        });
        let on_board = |pos| {
            ui.ctx()
                .layer_id_at(pos)
                .is_some_and(|layer| layer.order == egui::Order::Background)
        };
        let hand = self.hand || (space && canvas_keys);
        let middle_pan = ui.input(|i| i.pointer.middle_down()) && origin.is_some_and(on_board);
        let moving = middle_pan || (hand && canvas.dragged_by(PointerButton::Primary));
        if moving {
            let delta = if canvas.drag_started() {
                pointer
                    .zip(origin)
                    .map_or(egui::Vec2::ZERO, |(now, start)| now - start)
            } else {
                ui.input(|i| i.pointer.delta())
            };
            self.view.pan(delta);
        }
        if canvas.hovered() && scroll.x != 0.0 {
            self.view.pan(vec2(scroll.x, 0.0));
        }
        // egui spreads a wheel tick over several frames. Keep the original target
        // even if the pointer crosses between a scrollable node and the canvas.
        let wheel = ui.input(|i| i.raw_scroll_delta.y != 0.0);
        if scroll.y == 0.0 && zoom == 1.0 {
            self.wheel_anchor = None;
        } else if wheel {
            self.wheel_anchor = if zoom != 1.0 {
                pointer.filter(|p| on_board(*p))
            } else {
                canvas.hover_pos()
            };
        }
        if let Some(anchor) = self.wheel_anchor {
            let factor = if zoom != 1.0 {
                f64::from(zoom)
            } else {
                ui.input_mut(|i| i.smooth_scroll_delta.y = 0.0);
                let speed = ui.ctx().options(|o| o.scroll_zoom_speed);
                f64::from(scroll.y * speed).exp()
            };
            // At 100%, consume the rest of this tick until the next wheel event.
            if wheel || self.view.zoom() != 1.0 {
                self.view.zoom_step(factor, anchor, rect);
            }
        } else if let Some(anchor) = pointer.filter(|p| zoom != 1.0 && on_board(*p)) {
            self.view
                .zoom_to(self.view.zoom() * f64::from(zoom), anchor, rect);
        }
        if canvas.hovered() || moving {
            ui.ctx().set_cursor_icon(if middle_pan || !hand {
                CursorIcon::Default
            } else if moving {
                CursorIcon::Grabbing
            } else {
                CursorIcon::Grab
            });
        }
        let mut marquee = None;
        if !moving && canvas.dragged_by(PointerButton::Primary) {
            if let (Some(start), Some(end)) = (origin, pointer) {
                let selection = Rect::from_two_pos(start, end);
                marquee = Some(selection);
                let colors = theme::Palette::from_visuals(ui.visuals());
                ui.painter().rect(
                    selection,
                    2,
                    colors.accent.gamma_multiply(0.18),
                    Stroke::new(1.0_f32, colors.accent),
                    StrokeKind::Inside,
                );
            }
        }
        if marquee.is_some()
            || (!canvas.has_focus() && ui.ctx().wants_keyboard_input())
            || ui.input(|i| i.pointer.any_pressed() || i.key_pressed(Key::Escape))
        {
            self.box_selection.clear();
        }
        // Nodes also use the background order, but each has its own layer.
        let blank = |pos: &egui::Pos2| ui.ctx().layer_id_at(*pos) == Some(ui.layer_id());
        let click = pointer.filter(|_| canvas.secondary_clicked()).filter(blank);
        let paste = if canvas_keys
            && attachments::paste_requested(ui)
            && ui.input(|i| i.focused && !i.pointer.any_down())
            && !ui.memory(|m| m.any_popup_open())
        {
            canvas.hover_pos().filter(blank)
        } else {
            None
        };
        (click, paste, hand, marquee)
    }

    fn show_tools(
        &mut self,
        ui: &mut egui::Ui,
        layout: &shell::Layout,
        glass: Option<&glass::Glass>,
        settings_open: bool,
    ) {
        let rect = ui.max_rect();
        if let Some(action) = controls::show(
            ui,
            layout.content,
            self.view.zoom(),
            self.hand,
            glass,
            settings_open,
        ) {
            self.apply(action, rect);
            ui.ctx().request_repaint();
        }
    }
}

impl CanvasApp {
    fn flush_settings(&mut self, frame: &mut eframe::Frame) {
        if let Some(storage) = frame.storage_mut() {
            eframe::App::save(self, storage);
            storage.flush();
        }
    }

    fn open_project(&mut self, path: &Path, create: bool, frame: &mut eframe::Frame) {
        let project = project::open_folder(path, create).and_then(|root| {
            self.store.open(&mut self.canvases, &root)?;
            Ok(root)
        });
        match project {
            Ok(root) => {
                self.recent.retain(|path| path != &root);
                self.recent.insert(0, root.clone());
                if !self.sidebar_projects.contains(&root) {
                    self.sidebar_projects.insert(0, root.clone());
                }
                self.active = Some(root);
                self.project_error = None;
                self.flush_settings(frame);
            }
            Err(message) => self.project_error = Some(message),
        }
    }
}

impl eframe::App for CanvasApp {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        #[cfg(windows)]
        text_drop::input(ctx, raw);
        composer::preview_input(ctx, raw);
        attachments::prepare_paste(raw);
    }

    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        diagnostics::event("shutdown begin");
        while let Err(error) = self.store.finish(&self.canvases) {
            diagnostics::event("shutdown canvas save failed");
            let response = rfd::MessageDialog::new()
                .set_title("画布未保存")
                .set_description(format!(
                    "{error}\n请检查磁盘空间和目录权限。是否重试保存？选择“否”将放弃未保存的更改。"
                ))
                .set_level(rfd::MessageLevel::Error)
                .set_buttons(rfd::MessageButtons::YesNo)
                .show();
            if response == rfd::MessageDialogResult::No {
                break;
            }
        }
        if let (Some(glass), Some(gl)) = (&mut self.glass, gl) {
            glass.destroy(gl);
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, RECENT_PROJECTS, &self.recent);
        eframe::set_value(storage, SIDEBAR_PROJECTS, &self.sidebar_projects);
        eframe::set_value(storage, CLEAR_GLASS, &self.clear_glass);
        eframe::set_value(storage, AGENTS, &self.agents);
        eframe::set_value(storage, LAST_VIEW, &(&self.active, self.settings_open));
    }

    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        #[cfg(windows)]
        text_drop::reset_targets(ctx);
        let mut chat_action = composer::Interaction::default();
        let mut completed = false;
        let mut calls = Vec::new();
        for (root, canvas) in &mut self.canvases {
            for node in &mut canvas.nodes {
                if node.poll(&mut self.agents, root, &mut calls) {
                    self.store.mark(root);
                    completed |= !node.is_running();
                }
            }
        }
        let was_on_home = self.active.is_none();
        if self.active.is_some() {
            self.settings_ui.sync_cli(ctx, &mut self.agents, false);
        }
        let was_open = self.settings_open;
        let preview = ctx.memory(|m| m.top_modal_layer().is_some());
        let shortcut = !preview && ctx.input_mut(|i| i.consume_shortcut(&settings_shortcut()));
        if shortcut {
            self.settings_open = !self.settings_open;
            ctx.memory_mut(|m| m.close_popup());
        }
        let action = egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                let layout = shell::layout(ui);
                for (root, source, call) in calls {
                    self.handle_canvas_call(ui, &layout, frame, &root, source, call);
                }
                let board = layout.board;
                let colors = theme::Palette::from_visuals(ui.visuals());
                #[cfg(windows)]
                caption::sync(
                    ctx,
                    if self.active.is_some() {
                        colors.canvas
                    } else {
                        colors.app
                    },
                );
                ui.painter().rect_filled(ui.max_rect(), 0, colors.canvas);
                let action = if let Some(root) = &self.active {
                    let grid_slot = ui.painter().add(egui::Shape::Noop);
                    let mut board_ui =
                        ui.new_child(egui::UiBuilder::new().id_salt(root).max_rect(board));
                    board_ui.set_clip_rect(board);
                    let canvas = self
                        .canvases
                        .get_mut(root)
                        .expect("open project has a canvas");
                    let previous_view = canvas.view;
                    let settings_open = self.settings_open || was_open;
                    chat_action = canvas.show_chats(
                        &mut board_ui,
                        layout.content,
                        root,
                        &self.agents,
                        &mut self.settings_ui,
                        settings_open,
                    );
                    canvas.show_tools(&mut board_ui, &layout, self.glass.as_ref(), settings_open);
                    if chat_action.changed || previous_view != canvas.view {
                        self.store.mark(root);
                    }
                    let grid = canvas.view.grid(board, ctx.pixels_per_point(), colors.grid);
                    ui.painter().with_clip_rect(board).set(grid_slot, grid);
                    None
                } else {
                    home::show(ui, &layout, &self.recent, self.project_error.as_deref())
                };
                let sidebar = shell::workspace(
                    ui,
                    &layout,
                    self.glass.as_ref(),
                    self.logo.texture(ctx),
                    &mut self.active,
                    &mut self.sidebar_projects,
                    self.settings_open,
                );
                if sidebar.reordered {
                    self.flush_settings(frame);
                }
                if let Some(page) = chat_action.settings {
                    self.settings_ui.page = Some(page);
                    self.settings_open = true;
                } else if sidebar.settings {
                    self.settings_open = !self.settings_open;
                    ctx.memory_mut(|m| m.close_popup());
                }
                if self.settings_open {
                    let previous_theme = ctx.options(|o| o.theme_preference);
                    let previous_glass = self.clear_glass;
                    let busy: Vec<_> = self
                        .canvases
                        .values()
                        .flat_map(|canvas| &canvas.nodes)
                        .filter_map(composer::Node::running_account)
                        .collect();
                    self.settings_open = settings::show(
                        ui,
                        layout.sidebar,
                        !was_open,
                        self.glass.as_ref(),
                        &mut self.clear_glass,
                        &mut self.logo,
                        &mut self.settings_ui,
                        &mut self.agents,
                        &busy,
                    );
                    if previous_theme != ctx.options(|o| o.theme_preference) {
                        theme::sync_window_theme(ctx);
                        ctx.request_discard("settings theme changed");
                        ctx.request_repaint();
                    }
                    if previous_glass != self.clear_glass {
                        if let Some(glass) = &mut self.glass {
                            glass.set_clear(self.clear_glass);
                        }
                        self.settings_ui.changed = true;
                        ctx.request_discard("glass appearance changed");
                        ctx.request_repaint();
                    }
                }
                if was_open != self.settings_open {
                    if !self.settings_open {
                        self.settings_ui.dismiss_row_actions();
                    }
                    ctx.request_repaint();
                }
                sidebar.project.map(home::HomeAction::Open).or(action)
            })
            .inner;
        composer::preview(ctx);
        if let Some(error) = self.store.update(ctx, &self.canvases) {
            self.project_error = Some(error);
        }
        if let Some(storage) = frame.storage_mut() {
            self.store.retire_legacy(storage);
        }
        let settings_changed = std::mem::take(&mut self.settings_ui.changed);
        if settings_changed {
            self.agents.clear_removed_defaults();
        }
        if completed || settings_changed {
            self.flush_settings(frame);
        }
        #[cfg(windows)]
        if self.restart.requested(ctx, frame) {
            if self.settings_ui.has_pending_edits(self.settings_open)
                || self
                    .canvases
                    .values()
                    .any(|c| c.nodes.iter().any(composer::Node::is_running))
            {
                if ctx.input(|i| i.viewport().close_requested()) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                }
            } else {
                diagnostics::event("restart closing current window");
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
        }
        match action {
            Some(home::HomeAction::ChooseFolder) => {
                let folder = rfd::FileDialog::new()
                    .set_parent(frame)
                    .set_title("新建项目 · 选择或新建项目文件夹")
                    .set_can_create_directories(true)
                    .pick_folder();
                if let Some(path) = folder {
                    self.open_project(&path, true, frame);
                }
            }
            Some(home::HomeAction::Open(path)) => self.open_project(&path, false, frame),
            Some(home::HomeAction::Drop(files)) => match files.as_slice() {
                [file] => {
                    if let Some(path) = &file.path {
                        self.open_project(path, true, frame);
                    } else {
                        self.project_error = Some("请从文件管理器拖入本地文件夹。".into());
                    }
                }
                _ => self.project_error = Some("请一次拖入一个项目文件夹。".into()),
            },
            None if was_on_home == self.active.is_none() => return,
            None => {}
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(window_title(
            self.active.as_deref(),
        )));
        ctx.request_repaint();
    }
}
