use crate::theme::Palette;
use eframe::egui::{
    self,
    cache::{ComputerMut, FrameCache},
    text::LayoutJob,
    Color32, FontId, TextFormat,
};
use std::sync::LazyLock;
use syntect::{easy::HighlightLines, highlighting::ThemeSet, parsing::SyntaxSet};

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(SyntaxSet::load_defaults_newlines);
static THEMES: LazyLock<ThemeSet> = LazyLock::new(ThemeSet::load_defaults);

pub(super) fn code(ui: &egui::Ui, text: &str, lang: &str, colors: Palette) -> LayoutJob {
    let lang = lang.split_whitespace().next().unwrap_or_default();
    let key = (text, lang, ui.visuals().dark_mode, colors.text);
    ui.memory_mut(|m| {
        m.caches
            .cache::<FrameCache<LayoutJob, Highlight>>()
            .get(key)
    })
}

#[derive(Default)]
struct Highlight;

impl ComputerMut<(&str, &str, bool, Color32), LayoutJob> for Highlight {
    fn compute(&mut self, (text, lang, dark, ink): (&str, &str, bool, Color32)) -> LayoutJob {
        let format = TextFormat {
            font_id: FontId::monospace(12.5),
            line_height: Some(18.0),
            color: ink,
            ..Default::default()
        };
        let plain = || {
            let mut job = LayoutJob::default();
            job.append(text, 0.0, format.clone());
            job
        };
        let token = match lang {
            "shell" | "zsh" | "bash" => "sh",
            "csharp" => "cs",
            _ => lang,
        };
        let Some(syntax) = SYNTAXES.find_syntax_by_token(token) else {
            return plain();
        };
        let theme = &THEMES.themes[if dark {
            "base16-ocean.dark"
        } else {
            "InspiredGitHub"
        }];
        let mut lines = HighlightLines::new(syntax, theme);
        let mut job = LayoutJob::default();
        for line in text.split_inclusive('\n') {
            let Ok(spans) = lines.highlight_line(line, &SYNTAXES) else {
                return plain();
            };
            for (style, span) in spans {
                let fg = style.foreground;
                // Retain the app's normal text color and keep comments legible on glass.
                let color = if Some(fg) == theme.settings.foreground {
                    ink
                } else {
                    Color32::from_rgb(fg.r, fg.g, fg.b)
                        .lerp_to_gamma(ink, if dark { 0.16 } else { 0.30 })
                };
                job.append(
                    span,
                    0.0,
                    TextFormat {
                        color,
                        ..format.clone()
                    },
                );
            }
        }
        job
    }
}
