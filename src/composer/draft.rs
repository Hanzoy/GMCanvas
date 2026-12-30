use super::prose;
use eframe::egui::{self, text::CCursor, Key, TextBuffer};
use markdown::mdast::Node;
use std::ops::Range;

// Handle the newline at the actual insertion point, after earlier input events
// and selection deletion. TextEdit still owns layout, cursor movement and undo.
pub(super) struct Buffer<'a> {
    pub text: &'a mut String,
    pub ctx: egui::Context,
}

impl TextBuffer for Buffer<'_> {
    fn is_mutable(&self) -> bool {
        true
    }

    fn as_str(&self) -> &str {
        self.text
    }

    fn insert_text(&mut self, text: &str, index: usize) -> usize {
        self.text.insert_text(text, index)
    }

    fn delete_char_range(&mut self, range: Range<usize>) {
        self.text.delete_char_range(range);
    }

    fn insert_text_at(&mut self, cursor: &mut CCursor, value: &str, limit: usize) {
        if value == "\n" && self.ctx.input(|i| i.key_pressed(Key::Enter)) {
            let at = self.byte_index_from_char_index(cursor.index);
            if let Some((start, replacement)) = list_break(&self.ctx, self.text, at) {
                cursor.index -= self.text[start..at].chars().count();
                cursor.index += replacement.chars().count();
                self.text.replace_range(start..at, &replacement);
                return;
            }
        }
        self.text.insert_text_at(cursor, value, limit);
    }
}

fn list_break(ctx: &egui::Context, text: &str, at: usize) -> Option<(usize, String)> {
    let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let line = &text[start..at];
    let item = line.trim_start_matches([' ', '\t', '>']);
    let prefix = &line[..line.len() - item.len()];
    let (marker, rest) = item.split_once([' ', '\t'])?;
    if !matches!(marker, "-" | "*" | "+") && !marker.ends_with(['.', ')']) {
        return None;
    }
    let tree = prose::document(ctx, text)?;
    if !starts_item(&tree, start, start + prefix.len()) {
        return None;
    }

    let body = rest.trim_start_matches([' ', '\t']);
    let task = ["[ ]", "[x]", "[X]"].into_iter().find_map(|mark| {
        body.strip_prefix(mark)
            .filter(|s| s.starts_with([' ', '\t']))
    });
    if task.unwrap_or(body).trim().is_empty() && (at == text.len() || text[at..].starts_with('\n'))
    {
        // Exit an empty item without creating another blank line. Keep any enclosing quote.
        let keep = if prefix.contains('>') {
            prefix.len()
        } else {
            0
        };
        return Some((start + keep, String::new()));
    }

    let mut next = format!("\n{prefix}");
    if let Some(digits) = marker.strip_suffix(['.', ')']) {
        let number = digits.parse::<u32>().ok()? + 1;
        next.push_str(&format!("{number:0width$}", width = digits.len()));
        next.push_str(&marker[digits.len()..]);
    } else {
        next.push_str(marker);
    }
    next.push(' ');
    if task.is_some() {
        next.push_str("[ ] ");
    }
    Some((at, next))
}

// Match the marker against the same Markdown tree used for highlighting.
// A lookalike in a code block or on a continuation line is not a list item.
fn starts_item(node: &Node, line: usize, marker: usize) -> bool {
    let Some(pos) = node.position() else {
        return false;
    };
    if !(pos.start.offset..pos.end.offset).contains(&marker) {
        return false;
    }
    (matches!(node, Node::ListItem(_)) && pos.start.offset >= line)
        || node.children().is_some_and(|children| {
            children
                .iter()
                .any(|child| starts_item(child, line, marker))
        })
}
