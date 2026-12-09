//! The multi-line input: cursor movement, word and line editing, input
//! history, and pastes (a long paste is held as one placeholder and expanded
//! when the input is sent).

use unicode_width::UnicodeWidthChar;

use super::render::{Cursor, StyledLine, Tone};

/// A paste longer than this many lines or bytes is held as a placeholder.
pub const PASTE_LINES: usize = 8;
pub const PASTE_BYTES: usize = 1_000;
/// Rows of input shown at most; the view scrolls to the cursor.
pub const MAX_ROWS: usize = 10;
/// Bytes the input holds at most.
pub const MAX_BYTES: usize = 1 << 20;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Editor {
    text: String,
    /// Byte offset of the cursor in `text`.
    cursor: usize,
    pastes: Vec<String>,
    history: Vec<String>,
    /// Position while walking the history, and the draft it replaced.
    walking: Option<(usize, String)>,
}

fn previous_boundary(text: &str, index: usize) -> usize {
    text[..index]
        .char_indices()
        .next_back()
        .map_or(0, |(position, _)| position)
}

fn next_boundary(text: &str, index: usize) -> usize {
    text[index..]
        .chars()
        .next()
        .map_or(index, |character| index + character.len_utf8())
}

impl Editor {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn set(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.cursor = self.text.len();
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
        self.pastes.clear();
        self.walking = None;
    }

    /// The input with pastes expanded; the editor is left empty.
    pub fn take(&mut self) -> String {
        let mut text = std::mem::take(&mut self.text);
        for (index, paste) in self.pastes.iter().enumerate() {
            text = text.replace(&placeholder(index, paste), paste);
        }
        self.clear();
        text
    }

    pub fn insert(&mut self, text: &str) {
        let text = &*super::render::sanitize_lines(text);
        if self.text.len() + text.len() > MAX_BYTES {
            return;
        }
        self.text.insert_str(self.cursor, text);
        self.cursor += text.len();
        self.walking = None;
    }

    /// A paste: line endings normalised, a long one held as a placeholder.
    pub fn paste(&mut self, text: &str) {
        let text = text
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .replace('\t', "    ");
        if text.lines().count() > PASTE_LINES || text.len() > PASTE_BYTES {
            let index = self.pastes.len();
            let marker = placeholder(index, &text);
            self.pastes.push(text);
            self.insert(&marker);
        } else {
            self.insert(&text);
        }
    }

    pub fn newline(&mut self) {
        self.insert("\n");
    }

    pub fn backspace(&mut self) {
        if self.cursor > 0 {
            let start = previous_boundary(&self.text, self.cursor);
            self.text.drain(start..self.cursor);
            self.cursor = start;
        }
    }

    pub fn delete(&mut self) {
        if self.cursor < self.text.len() {
            let end = next_boundary(&self.text, self.cursor);
            self.text.drain(self.cursor..end);
        }
    }

    pub fn left(&mut self) {
        self.cursor = previous_boundary(&self.text, self.cursor);
    }

    pub fn right(&mut self) {
        self.cursor = next_boundary(&self.text, self.cursor);
    }

    fn line_start(&self) -> usize {
        self.text[..self.cursor]
            .rfind('\n')
            .map_or(0, |index| index + 1)
    }

    fn line_end(&self) -> usize {
        self.text[self.cursor..]
            .find('\n')
            .map_or(self.text.len(), |index| self.cursor + index)
    }

    pub fn home(&mut self) {
        self.cursor = self.line_start();
    }

    pub fn end(&mut self) {
        self.cursor = self.line_end();
    }

    pub fn word_left(&mut self) {
        let before = &self.text[..self.cursor];
        let trimmed = before.trim_end();
        self.cursor = trimmed
            .rfind(|character: char| character.is_whitespace())
            .map_or(0, |index| index + 1);
    }

    pub fn word_right(&mut self) {
        let after = &self.text[self.cursor..];
        let skipped = after.len() - after.trim_start().len();
        self.cursor += after[skipped..]
            .find(|character: char| character.is_whitespace())
            .map_or(after.len(), |index| index + skipped);
    }

    /// Ctrl+W: delete the word before the cursor.
    pub fn kill_word(&mut self) {
        let end = self.cursor;
        self.word_left();
        self.text.drain(self.cursor..end);
    }

    /// Ctrl+U: delete to the start of the line.
    pub fn kill_to_start(&mut self) {
        let start = self.line_start();
        self.text.drain(start..self.cursor);
        self.cursor = start;
    }

    /// Ctrl+K: delete to the end of the line.
    pub fn kill_to_end(&mut self) {
        let end = self.line_end();
        self.text.drain(self.cursor..end);
    }

    fn on_first_line(&self) -> bool {
        !self.text[..self.cursor].contains('\n')
    }

    fn on_last_line(&self) -> bool {
        !self.text[self.cursor..].contains('\n')
    }

    fn column(&self) -> usize {
        self.text[self.line_start()..self.cursor].chars().count()
    }

    fn move_to_column(&mut self, start: usize, column: usize) {
        let line = &self.text[start..];
        let line = &line[..line.find('\n').unwrap_or(line.len())];
        self.cursor = start
            + line
                .char_indices()
                .nth(column)
                .map_or(line.len(), |(index, _)| index);
    }

    /// Up: the line above, or the previous history entry on the first line.
    pub fn up(&mut self) {
        if self.on_first_line() {
            self.history_back();
            return;
        }
        let column = self.column();
        let start = self.line_start();
        let above = self.text[..start - 1]
            .rfind('\n')
            .map_or(0, |index| index + 1);
        self.move_to_column(above, column);
    }

    /// Down: the line below, or the next history entry on the last line.
    pub fn down(&mut self) {
        if self.on_last_line() {
            self.history_forward();
            return;
        }
        let column = self.column();
        let below = self.line_end() + 1;
        self.move_to_column(below, column);
    }

    pub fn remember(&mut self, entry: &str) {
        if !entry.trim().is_empty() && self.history.last().map(String::as_str) != Some(entry) {
            self.history.push(entry.to_string());
        }
        self.walking = None;
    }

    pub fn history(&self) -> &[String] {
        &self.history
    }

    fn history_back(&mut self) {
        let position = match &self.walking {
            Some((0, _)) => return,
            Some((position, _)) => position - 1,
            None if self.history.is_empty() => return,
            None => {
                self.walking = Some((self.history.len(), self.text.clone()));
                self.history.len() - 1
            }
        };
        let draft = self
            .walking
            .take()
            .map(|(_, draft)| draft)
            .unwrap_or_default();
        self.text = self.history[position].clone();
        self.cursor = self.text.len();
        self.walking = Some((position, draft));
    }

    fn history_forward(&mut self) {
        let Some((position, draft)) = self.walking.take() else {
            return;
        };
        if position + 1 < self.history.len() {
            self.text = self.history[position + 1].clone();
            self.walking = Some((position + 1, draft));
        } else {
            self.text = draft;
        }
        self.cursor = self.text.len();
    }

    /// The input as rows `width` columns wide after `prompt`, and the
    /// cursor's row and column. At most [`MAX_ROWS`] rows, around the cursor.
    pub fn render(&self, prompt: &StyledLine, width: usize) -> (Vec<StyledLine>, Cursor) {
        let indent = prompt.width();
        let width = width.max(indent + 8);
        let mut rows: Vec<StyledLine> = Vec::new();
        let mut cursor = Cursor::default();
        let mut row = String::new();
        let mut used = 0;
        let mut offset = 0;
        let flush = |rows: &mut Vec<StyledLine>, row: &mut String| {
            let lead = if rows.is_empty() {
                prompt.clone()
            } else {
                StyledLine::plain(" ".repeat(indent))
            };
            rows.push(lead.push(std::mem::take(row), Tone::Plain));
        };
        for character in self.text.chars() {
            if offset == self.cursor {
                cursor = Cursor {
                    row: rows.len(),
                    column: indent + used,
                };
            }
            offset += character.len_utf8();
            if character == '\n' {
                flush(&mut rows, &mut row);
                used = 0;
                continue;
            }
            let size = character.width().unwrap_or(0);
            if used + size > width - indent {
                flush(&mut rows, &mut row);
                used = 0;
            }
            row.push(character);
            used += size;
        }
        if offset == self.cursor {
            if used >= width - indent {
                flush(&mut rows, &mut row);
                used = 0;
            }
            cursor = Cursor {
                row: rows.len(),
                column: indent + used,
            };
        }
        flush(&mut rows, &mut row);
        if rows.len() > MAX_ROWS {
            let first = cursor.row.saturating_sub(MAX_ROWS - 1);
            rows = rows.split_off(first);
            rows.truncate(MAX_ROWS);
            cursor.row -= first;
        }
        (rows, cursor)
    }
}

fn placeholder(index: usize, text: &str) -> String {
    starlings_i18n::t!(
        "[pasted text #{number} · {lines} lines]",
        number = index + 1,
        lines = text.lines().count().max(1)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(text: &str) -> Editor {
        let mut editor = Editor::default();
        editor.insert(text);
        editor
    }

    #[test]
    fn lines_words_and_cursor_moves() {
        let mut editor = typed("first line\nsecond");
        editor.up();
        assert_eq!(&editor.text()[editor.cursor..], "line\nsecond");
        editor.end();
        editor.newline();
        editor.insert("middle");
        assert_eq!(editor.text(), "first line\nmiddle\nsecond");
        editor.kill_word();
        assert_eq!(editor.text(), "first line\n\nsecond");
        editor.home();
        editor.backspace();
        assert_eq!(editor.text(), "first line\nsecond");
        editor.word_left();
        editor.kill_to_end();
        assert_eq!(editor.text(), "first \nsecond");
        editor.kill_to_start();
        assert_eq!(editor.text(), "\nsecond");
        let mut wide = typed("héllo");
        wide.left();
        wide.backspace();
        assert_eq!(wide.text(), "hélo");
    }

    #[test]
    fn history_walks_back_and_restores_the_draft() {
        let mut editor = Editor::default();
        editor.remember("one");
        editor.remember("two");
        editor.insert("draft");
        editor.up();
        assert_eq!(editor.text(), "two");
        editor.up();
        assert_eq!(editor.text(), "one");
        editor.up();
        assert_eq!(editor.text(), "one");
        editor.down();
        assert_eq!(editor.text(), "two");
        editor.down();
        assert_eq!(editor.text(), "draft");
    }

    #[test]
    fn a_long_paste_is_one_placeholder_until_it_is_sent() {
        let mut editor = Editor::default();
        editor.insert("look: ");
        let body: String = (0..40).map(|line| format!("line {line}\r\n")).collect();
        editor.paste(&body);
        assert_eq!(editor.text(), "look: [pasted text #1 · 40 lines]");
        let sent = editor.take();
        assert!(sent.starts_with("look: line 0\nline 1\n"), "{sent}");
        assert!(!sent.contains('\r'));
        assert!(editor.is_empty());
        // A short paste goes in as typed, newlines and all.
        editor.paste("a\nb");
        assert_eq!(editor.text(), "a\nb");
    }

    #[test]
    fn rendering_wraps_and_places_the_cursor() {
        let prompt = StyledLine::plain("› ");
        let editor = typed("0123456789abcdefghij\nxy");
        let (rows, cursor) = editor.render(&prompt, 12);
        let texts: Vec<String> = rows.iter().map(StyledLine::text).collect();
        assert_eq!(texts, ["› 0123456789", "  abcdefghij", "  xy"]);
        assert_eq!(cursor, Cursor { row: 2, column: 4 });
        let (rows, cursor) = Editor::default().render(&prompt, 12);
        assert_eq!(rows.len(), 1);
        assert_eq!(cursor, Cursor { row: 0, column: 2 });
    }
}
