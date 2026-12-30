use super::{activity, images, theme, widgets, Palette, Symbol};
use eframe::egui::emath::GuiRounding;
use eframe::egui::{
    self, pos2, text::LayoutJob, vec2, Align, Align2, FontId, Layout, Rect, Shape, Stroke,
    StrokeKind, TextFormat, Ui,
};
use markdown::{
    mdast::{AlignKind, List, Node, Table},
    ParseOptions,
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

pub(super) const BODY: f32 = 13.0;
pub(super) const LINE: f32 = 20.0;
const SPACE: f32 = BODY / 4.0;

#[derive(Default)]
struct Parser;

// Keep the parsed tree across frames, independent of the canvas zoom, width and theme.
impl egui::cache::ComputerMut<&str, Option<Arc<Node>>> for Parser {
    fn compute(&mut self, text: &str) -> Option<Arc<Node>> {
        let mut options = ParseOptions::gfm();
        options.gfm_strikethrough_single_tilde = false;
        options.constructs.gfm_footnote_definition = false;
        options.constructs.gfm_label_start_footnote = false;
        markdown::to_mdast(text, &options).ok().map(Arc::new)
    }
}

pub(super) fn document(ctx: &egui::Context, text: &str) -> Option<Arc<Node>> {
    type Documents = egui::cache::FrameCache<Option<Arc<Node>>, Parser>;
    ctx.memory_mut(|m| m.caches.cache::<Documents>().get(text))
}

fn prompt_document(ui: &Ui, text: &str) -> Option<Arc<Node>> {
    // Most prompts are plain text. Keep their original line breaks and spacing.
    if !text.contains([
        '*', '_', '~', '`', '[', '#', '>', '-', '+', '.', ')', '|', ':', '=',
    ]) {
        return None;
    }
    let tree = document(ui.ctx(), text)?;
    let formatted = tree.children()?.iter().any(|block| match block {
        Node::Paragraph(p) => p
            .children
            .iter()
            .any(|n| !matches!(n, Node::Text(_) | Node::Break(_) | Node::Html(_))),
        Node::Definition(_) | Node::Html(_) => false,
        _ => true,
    });
    formatted.then_some(tree)
}

// Keep the editor's character indices identical to the source, including every
// delimiter, escape and URL. Only the text styles change while typing.
pub(super) fn draft(ui: &Ui, text: &str, width: f32) -> Arc<egui::Galley> {
    let colors = Palette::from_visuals(ui.visuals());
    let font = egui::TextStyle::Body.resolve(ui.style());
    let Some(tree) = prompt_document(ui, text) else {
        return ui
            .painter()
            .layout(text.to_owned(), font, colors.text, width);
    };
    let mut job = LayoutJob::default();
    job.wrap.max_width = width;
    let normal = TextFormat::simple(font, colors.text);
    draft_spans(&mut job, text, &tree, normal.clone(), colors);
    if job.text.len() < text.len() {
        job.append(&text[job.text.len()..], 0.0, normal);
    }
    ui.painter().layout_job(job)
}

fn draft_spans(
    job: &mut LayoutJob,
    text: &str,
    node: &Node,
    mut style: TextFormat,
    colors: Palette,
) {
    let Some(range) = node.position() else { return };
    match node {
        Node::Heading(_) | Node::Strong(_) => style.font_id.family = theme::title_family(true),
        Node::Emphasis(_) => style.italics = true,
        Node::Delete(_) => style.strikethrough = Stroke::new(1.0_f32, style.color),
        Node::Link(_) | Node::LinkReference(_) | Node::Image(_) | Node::ImageReference(_) => {
            style.color = colors.accent;
        }
        Node::Blockquote(_) => style.color = colors.secondary,
        Node::InlineCode(_) | Node::Code(_) => {
            style.font_id = FontId::monospace(13.0);
            style.background = colors.selection;
        }
        _ => {}
    }
    // Gaps between the spans of a parent and its children are Markdown syntax.
    let mut marker = style.clone();
    if let Some(children) = node.children() {
        marker.color = colors.muted;
        for child in children {
            let Some(pos) = child.position() else {
                continue;
            };
            if job.text.len() < pos.start.offset {
                job.append(&text[job.text.len()..pos.start.offset], 0.0, marker.clone());
            }
            draft_spans(job, text, child, style.clone(), colors);
        }
    }
    if job.text.len() < range.end.offset {
        job.append(&text[job.text.len()..range.end.offset], 0.0, marker);
    }
}

pub(super) fn show(ui: &mut Ui, text: &str, root: &Path, colors: Palette) {
    render(ui, text, root, colors, false);
}

pub(super) fn prompt(ui: &mut Ui, text: &str, root: &Path, colors: Palette) -> bool {
    render(ui, text, root, colors, true)
}

fn render(ui: &mut Ui, text: &str, root: &Path, colors: Palette, prompt: bool) -> bool {
    let tree = if prompt {
        prompt_document(ui, text)
    } else {
        document(ui.ctx(), text)
    };
    let Some(Node::Root(doc)) = tree.as_deref() else {
        let (size, line) = if prompt {
            (14.0, super::LINE_HEIGHT)
        } else {
            (BODY, LINE)
        };
        ui.add(
            egui::Label::new(egui::RichText::new(text).size(size).line_height(Some(line)))
                .halign(Align::LEFT)
                .wrap()
                .selectable(true),
        );
        return false;
    };
    let references = doc
        .children
        .iter()
        .filter_map(|node| match node {
            Node::Definition(def) => Some((def.identifier.as_str(), def.url.as_str())),
            _ => None,
        })
        .collect();
    ui.spacing_mut().item_spacing.y = 0.0;
    let renderer = Renderer {
        colors,
        root,
        references,
    };
    if prompt {
        // A single paragraph can shrink to fit the bubble. Blocks share a left margin.
        if let [Node::Paragraph(p)] = doc.children.as_slice() {
            renderer.paragraph(
                ui,
                &p.children,
                FontId::proportional(14.0),
                super::LINE_HEIGHT,
            );
        } else {
            // Measure short lists and quotes once so the whole block can sit on
            // the right without right-aligning its individual paragraphs.
            let available = ui.available_width();
            let key = egui::Id::new((text, available.to_bits(), ui.visuals().dark_mode));
            let id = ui.id().with("prompt_width");
            let cached = ui
                .data(|d| d.get_temp::<(egui::Id, f32)>(id))
                .filter(|(source, _)| *source == key);
            let width = cached.map_or(available, |(_, width)| width);
            let used = ui
                .allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
                    renderer.blocks(ui, &doc.children, 0);
                    ui.min_size().x
                })
                .inner;
            if cached.is_none() {
                let fit = used.ceil().min(available);
                ui.data_mut(|d| d.insert_temp(id, (key, fit)));
                if fit < available {
                    ui.ctx()
                        .request_discard("Align the Markdown bubble to its measured width");
                }
            }
        }
    } else {
        renderer.blocks(ui, &doc.children, 0);
    }
    true
}

struct Renderer<'a> {
    colors: Palette,
    root: &'a Path,
    references: HashMap<&'a str, &'a str>,
}

impl<'a> Renderer<'a> {
    fn blocks(&self, ui: &mut Ui, nodes: &'a [Node], depth: usize) {
        let mut last: Option<&Node> = None;
        for (index, node) in nodes.iter().enumerate() {
            if matches!(node, Node::Definition(_)) {
                continue;
            }
            let gap = match (last, node) {
                (None, _) => 0.0,
                (_, Node::Heading(_)) => BODY,
                (_, Node::List(_)) if depth > 0 => 0.0,
                (Some(Node::Heading(h)), _) if h.depth == 1 => 2.0 * SPACE,
                (Some(Node::Heading(h)), _) if h.depth >= 4 => 0.0,
                (Some(Node::Heading(_)), _) | (_, Node::List(_)) => SPACE,
                (Some(Node::Paragraph(_)), Node::Paragraph(_)) if depth == 0 => BODY,
                _ => 2.0 * SPACE,
            };
            ui.add_space(gap);
            last = Some(node);
            ui.push_id(index, |ui| match node {
                Node::Heading(heading) => {
                    let (size, line) = match heading.depth {
                        1 => (BODY * 1.5, 8.0 * SPACE),
                        2 => (BODY * 1.25, 7.0 * SPACE),
                        3 => (BODY * 1.125, 7.0 * SPACE),
                        _ => (BODY, LINE),
                    };
                    self.paragraph(ui, &heading.children, theme::title_font(ui, size), line);
                }
                Node::Paragraph(p) => {
                    self.paragraph(ui, &p.children, FontId::proportional(BODY), LINE);
                }
                Node::List(list) => self.list(ui, list, depth),
                Node::Blockquote(quote) => {
                    let rect = egui::Frame::NONE
                        .inner_margin(egui::Margin {
                            left: 20,
                            top: 6,
                            bottom: 6,
                            right: 0,
                        })
                        .show(ui, |ui| self.blocks(ui, &quote.children, depth))
                        .response
                        .rect;
                    ui.painter().rect_filled(
                        rect.with_max_x(rect.left() + 3.0),
                        2,
                        self.colors.quota_track,
                    );
                }
                Node::ThematicBreak(_) => {
                    let (_, line) = ui.allocate_space(vec2(ui.available_width(), 5.0));
                    ui.painter().hline(
                        line.x_range(),
                        line.center().y,
                        (1.0, self.colors.glass_divider),
                    );
                }
                Node::Code(code) => {
                    let lang = code.lang.as_deref().unwrap_or("代码");
                    let content = super::highlight::code(ui, &code.value, lang, self.colors);
                    activity::block(ui, &code.value, lang, content, self.colors);
                }
                Node::Table(table) => self.table(ui, table),
                // Preserve HTML as inert, selectable text.
                _ => self.paragraph(
                    ui,
                    std::slice::from_ref(node),
                    FontId::proportional(BODY),
                    LINE,
                ),
            });
        }
    }

    fn list(&self, ui: &mut Ui, list: &'a List, depth: usize) {
        let start = list.start.unwrap_or(1) as usize;
        let indent = if list.ordered {
            let end = format!("{}.", start + list.children.len().saturating_sub(1));
            ui.painter()
                .layout_no_wrap(end, theme::title_font(ui, BODY), self.colors.text)
                .size()
                .x
                + 10.0
        } else {
            LINE
        };
        for (number, item) in list.children.iter().enumerate() {
            let Node::ListItem(item) = item else { continue };
            if number > 0 && list.spread {
                ui.add_space(4.0);
            }
            let center = ui.next_widget_position() + vec2(7.0, LINE * 0.5);
            let painter = ui.painter();
            let ink = self.colors.text;
            if let Some(checked) = item.checked {
                let rect = Rect::from_center_size(center, vec2(13.0, 13.0));
                if checked {
                    painter.rect_filled(rect, 4, self.colors.switch_on);
                    widgets::glyph(painter, Symbol::Check, center, 0.83, self.colors.on_accent);
                } else {
                    painter.rect_stroke(rect, 4, (1.0, self.colors.muted), StrokeKind::Inside);
                }
            } else if list.ordered {
                painter.text(
                    center + vec2(indent - 15.0, 0.0),
                    Align2::RIGHT_CENTER,
                    format!("{}.", start + number),
                    theme::title_font(ui, BODY),
                    ink,
                );
            } else {
                match depth {
                    0 => painter.circle_filled(center, 2.0, ink),
                    1 => painter.circle_stroke(center, 2.1, (1.0, ink)),
                    _ => {
                        painter.rect_filled(Rect::from_center_size(center, vec2(3.5, 3.5)), 0, ink)
                    }
                };
            }
            egui::Frame::NONE
                .inner_margin(egui::Margin {
                    left: indent.ceil() as i8,
                    ..Default::default()
                })
                .show(ui, |ui| {
                    ui.set_min_height(LINE);
                    self.blocks(ui, &item.children, depth + 1);
                });
        }
    }

    fn table(&self, ui: &mut Ui, table: &'a Table) {
        // Short columns should leave room for longer values before the table needs to scroll.
        let minimum = 54.0_f32;
        let mut widths = vec![minimum; table.align.len()];
        let font = FontId::proportional(12.0);
        for row in &table.children {
            let Node::TableRow(row) = row else { continue };
            for (width, cell) in widths.iter_mut().zip(&row.children) {
                let (face, padding) = if matches!(
                    cell.children().map(Vec::as_slice),
                    Some([Node::InlineCode(_)])
                ) {
                    (FontId::monospace(font.size * 0.92), 24.0)
                } else {
                    (font.clone(), 12.0)
                };
                let size = ui
                    .painter()
                    .layout_no_wrap(cell.to_string(), face, self.colors.text)
                    .size();
                *width = width.max((size.x + padding).min(300.0));
            }
        }
        let columns = widths.len() as f32;
        let total = widths.iter().sum::<f32>();
        let extra = ui.available_width() - total;
        for width in &mut widths {
            *width = if extra >= 0.0 {
                *width + extra / columns
            } else {
                minimum + (ui.available_width() - columns * minimum).max(0.0) * *width / total
            };
        }
        egui::ScrollArea::horizontal()
            .min_scrolled_width(0.0)
            .show(ui, |ui| {
                for (i, row) in table.children.iter().enumerate() {
                    let Node::TableRow(row) = row else { continue };
                    ui.add_space(5.0);
                    let cells = ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        for (col, align) in table.align.iter().enumerate() {
                            let width = widths[col];
                            let align = match align {
                                AlignKind::Center => Align::Center,
                                AlignKind::Right => Align::Max,
                                _ => Align::Min,
                            };
                            ui.allocate_ui_with_layout(
                                vec2(width, LINE),
                                Layout::top_down(align),
                                |ui| {
                                    ui.set_width(width);
                                    if let Some(Node::TableCell(cell)) = row.children.get(col) {
                                        let font = if i == 0 {
                                            theme::title_font(ui, font.size)
                                        } else {
                                            font.clone()
                                        };
                                        egui::Frame::NONE
                                            .inner_margin(egui::Margin::symmetric(6, 0))
                                            .show(ui, |ui| {
                                                self.paragraph(ui, &cell.children, font, LINE);
                                            });
                                    }
                                },
                            );
                        }
                    });
                    ui.add_space(5.0);
                    if i + 1 < table.children.len() {
                        let line = if i == 0 {
                            self.colors.quota_track
                        } else {
                            self.colors.glass_divider
                        };
                        ui.painter().hline(
                            cells.response.rect.x_range(),
                            ui.cursor().top(),
                            (1.0, line),
                        );
                    }
                }
            });
    }

    fn paragraph(&self, ui: &mut Ui, nodes: &'a [Node], font_id: FontId, line: f32) {
        let format = TextFormat {
            font_id,
            color: self.colors.text,
            line_height: Some(line),
            valign: Align::Center,
            ..Default::default()
        };
        let mut spans = Spans::default();
        spans.job.first_row_min_height = line;
        for node in nodes {
            self.inline(&mut spans, node, format.clone(), None);
        }
        let pictures = std::mem::take(&mut spans.pictures);
        let captions = !spans.has_prose;
        if pictures.is_empty() || !captions {
            spans.show(ui, self);
        }
        if !pictures.is_empty() {
            if !captions {
                ui.add_space(2.0 * SPACE);
            }
            images::reply(ui, &pictures, captions);
        }
    }

    fn inline(
        &self,
        spans: &mut Spans<'a>,
        node: &'a Node,
        mut style: TextFormat,
        parent_url: Option<&'a str>,
    ) {
        let target = match node {
            Node::Link(link) => Some(link.url.as_str()),
            Node::LinkReference(link) => self.references.get(link.identifier.as_str()).copied(),
            Node::Image(img) => Some(img.url.as_str()),
            Node::ImageReference(img) => self.references.get(img.identifier.as_str()).copied(),
            _ => None,
        };
        if let Some(path) = target.and_then(|url| self.local_path(url)).filter(|p| {
            image::ImageFormat::from_path(p).is_ok_and(|format| format.reading_enabled())
        }) {
            let title = match node {
                Node::Image(img) => img.alt.clone(),
                Node::ImageReference(img) => img.alt.clone(),
                _ => node.to_string(),
            };
            // Keep the wording of a sentence. For a gallery the titles go under the images.
            spans.job.append(&title, spans.after_code, style);
            spans.after_code = 0.0;
            spans.links.push(None);
            spans.pictures.push((path, title));
            return;
        }
        let url = target.or(parent_url);
        match node {
            // Explicit emphasis needs the bold CJK face even with light window chrome.
            Node::Strong(_) => style.font_id.family = theme::title_family(true),
            Node::Emphasis(_) => style.italics = true,
            Node::Delete(_) => style.strikethrough = Stroke::new(1.0_f32, style.color),
            Node::InlineCode(_) => {
                style.font_id = FontId::monospace(style.font_id.size * 0.92);
                // Center the smaller font in the line, with room for padding on wrapped rows.
                style.line_height = Some(style.font_id.size + 4.0);
            }
            _ => {}
        }
        if url.is_some() {
            style.color = self.colors.accent;
        }
        if let Some(children) = node.children() {
            for child in children {
                self.inline(spans, child, style.clone(), url);
            }
            return;
        }
        let value = match node {
            Node::Text(text) => &text.value,
            Node::InlineCode(code) => &code.value,
            Node::Break(_) => "\n",
            Node::Html(html) if matches!(html.value.as_str(), "<br>" | "<br/>" | "<br />") => "\n",
            Node::Html(html) => &html.value,
            Node::Image(img) => &img.alt,
            Node::ImageReference(img) => &img.alt,
            _ => return,
        };
        let value = if value.is_empty() && matches!(node, Node::Image(_) | Node::ImageReference(_))
        {
            "图片"
        } else {
            value
        };
        let code = matches!(node, Node::InlineCode(_));
        spans.has_prose |= code || url.is_some() || !matches!(value.trim(), "" | "·" | "、" | "|");
        let padding = if code { 6.0 } else { 0.0 };
        spans.job.append(value, spans.after_code + padding, style);
        spans.after_code = padding;
        spans.links.push(url);
    }

    fn local_path(&self, url: &str) -> Option<PathBuf> {
        let path = url.split(['#', '?']).next()?;
        if path.is_empty() || path.starts_with("//") || path.starts_with(r"\\") {
            return None;
        }
        let path = path
            .rsplit_once(':')
            .filter(|(_, s)| s.parse::<u32>().is_ok())
            .map_or(path, |(p, _)| p);
        let target = if Path::new(path).is_absolute() {
            // Decode escaped spaces in absolute Markdown destinations as well.
            reqwest::Url::parse(&format!("file:///{}", path.trim_start_matches('/'))).ok()?
        } else {
            let base = reqwest::Url::from_directory_path(self.root).ok()?;
            base.join(path).ok()?
        };
        if target.scheme() != "file" || target.host().is_some() {
            return None;
        }
        target.to_file_path().ok()
    }

    fn link(&self, response: egui::Response, url: &str) {
        let response = response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(url);
        if !response.clicked() {
            return;
        }
        if url.starts_with("https://") || url.starts_with("http://") || url.starts_with("mailto:") {
            response.ctx.open_url(egui::OpenUrl::new_tab(url));
        } else if let Some(path) = self.local_path(url) {
            images::reveal_file(&path);
        }
    }
}

#[derive(Default)]
struct Spans<'a> {
    job: LayoutJob,
    links: Vec<Option<&'a str>>,
    after_code: f32,
    pictures: Vec<(PathBuf, String)>,
    has_prose: bool,
}

impl Spans<'_> {
    fn show(mut self, ui: &mut Ui, renderer: &Renderer<'_>) {
        if self.job.is_empty() {
            return;
        }
        if ui.layout().horizontal_placement() != Align::Max
            && self.links.iter().all(Option::is_none)
            && self
                .job
                .sections
                .iter()
                .all(|s| s.format.font_id.family != egui::FontFamily::Monospace)
        {
            ui.add(egui::Label::new(self.job).wrap().selectable(true));
            return;
        }
        // egui treats leading_space on the first glyph as an indent and may insert a blank
        // row before long words. Keep the outer padding separate from the text layout.
        let left = std::mem::take(&mut self.job.sections[0].leading_space);
        self.job.wrap.max_width = (ui.available_width() - left - self.after_code).max(1.0);
        let galley = ui.painter().layout_job(self.job);
        let behind = ui.painter().add(Shape::Noop);
        let response = egui::Frame::NONE
            .inner_margin(egui::Margin {
                left: left as i8,
                right: self.after_code as i8,
                ..Default::default()
            })
            .show(ui, |ui| {
                ui.add(egui::Label::new(galley.clone()).selectable(true))
            })
            .inner;
        if !ui.is_rect_visible(response.rect) {
            return;
        }
        // Use the actual wrapped glyph positions so a link can span lines and contain emphasis.
        let pointer = response.hover_pos();
        let pixels_per_point = ui.painter().pixels_per_point();
        let mut backgrounds = Vec::new();
        let mut hovered = None;
        for row in &galley.rows {
            for run in row
                .glyphs
                .chunk_by(|a, b| a.section_index == b.section_index)
            {
                let section = run[0].section_index as usize;
                let rect = Rect::from_min_max(
                    pos2(run[0].pos.x, row.rect.top()),
                    pos2(run.last().unwrap().max_x(), row.rect.bottom()),
                )
                .translate(response.rect.min.to_vec2());
                if galley.job.sections[section].format.font_id.family == egui::FontFamily::Monospace
                {
                    // The visible glyphs need not be centered in the font's line box.
                    let mut ink = Rect::NOTHING;
                    for glyph in run {
                        let uv = glyph.uv_rect;
                        if !uv.is_nothing() {
                            let pos = (glyph.pos + uv.offset).round_to_pixels(pixels_per_point);
                            ink = ink.union(Rect::from_min_size(pos, uv.size));
                        }
                    }
                    let mut background = rect.expand2(vec2(5.0, -1.0));
                    if ink.is_positive() {
                        background.set_center(ink.center() + response.rect.min.to_vec2());
                    }
                    backgrounds.push(Shape::rect_filled(background, 6, renderer.colors.selection));
                }
                if pointer.is_some_and(|p| rect.contains(p)) {
                    hovered = self.links[section];
                }
            }
        }
        if !backgrounds.is_empty() {
            // A code span can wrap to the very left edge of the history viewport.
            let mut painter = ui.painter().clone();
            if response.rect.left() >= ui.clip_rect().left() {
                painter.set_clip_rect(ui.clip_rect().expand2(vec2(6.0, 0.0)));
            }
            painter.set(behind, Shape::Vec(backgrounds));
        }
        if let Some(url) = hovered {
            renderer.link(response, url);
        }
    }
}
