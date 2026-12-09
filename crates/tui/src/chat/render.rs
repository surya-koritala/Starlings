//! Styled text, wrapping, a small Markdown renderer, the default theme and
//! the inline painter.
//!
//! The painter keeps finished output out of its redraws: committed lines are
//! written once above the live area and then belong to the terminal's own
//! scrollback, so a long answer costs the same per frame as a short one.

use std::borrow::Cow;
use std::io::{self, Write};

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Text from a model, a tool, a file or a paste made inert for the
/// terminal. Every character a terminal acts on (ESC and the rest of C0,
/// DEL, C1) is replaced by a visible stand-in (`␛` for ESC, `\u{FFFD}` for
/// C1), as are the bidirectional overrides that reorder what is shown, so no
/// escape sequence in the text reaches the terminal. Tabs become spaces;
/// line breaks become `␤` (the chat splits lines before it styles them).
pub fn sanitize(text: &str) -> Cow<'_, str> {
    inert(text, false)
}

/// [`sanitize`] keeping line breaks, for text printed line by line (the
/// line REPL). A carriage return is dropped.
pub fn sanitize_lines(text: &str) -> Cow<'_, str> {
    inert(text, true)
}

fn inert(text: &str, keep_newlines: bool) -> Cow<'_, str> {
    let acts = |character: char| {
        (character.is_control() && !(keep_newlines && character == '\n'))
            || matches!(character, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
    };
    if !text.chars().any(acts) {
        return Cow::Borrowed(text);
    }
    let mut clean = String::with_capacity(text.len() + 16);
    for character in text.chars() {
        match character {
            '\n' if keep_newlines => clean.push('\n'),
            '\r' if keep_newlines => {}
            '\t' => clean.push_str("    "),
            '\u{0}'..='\u{1f}' => {
                clean.push(char::from_u32(0x2400 + character as u32).unwrap_or('\u{FFFD}'))
            }
            '\u{7f}' => clean.push('\u{2421}'),
            character if acts(character) => clean.push('\u{FFFD}'),
            character => clean.push(character),
        }
    }
    Cow::Owned(clean)
}

/// What a piece of text is, for the theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tone {
    Plain,
    Dim,
    Accent,
    Strong,
    User,
    Heading,
    Code,
    Ok,
    Error,
    Warn,
    Tool,
    Italic,
}

/// A run of text in one tone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub tone: Tone,
}

/// One logical line: spans, and the indent of its wrapped continuation rows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StyledLine {
    pub spans: Vec<Span>,
    pub hang: usize,
}

impl StyledLine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn plain(text: impl Into<String>) -> Self {
        Self::new().push(text, Tone::Plain)
    }

    pub fn toned(text: impl Into<String>, tone: Tone) -> Self {
        Self::new().push(text, tone)
    }

    /// Append `text` in `tone`, made inert ([`sanitize`]): every span is
    /// built here or in [`inline`], and painted through
    /// [`Theme::write_line`], which scrubs again.
    pub fn push(mut self, text: impl Into<String>, tone: Tone) -> Self {
        let text = text.into();
        let text = match sanitize(&text) {
            Cow::Borrowed(_) => text,
            Cow::Owned(clean) => clean,
        };
        if !text.is_empty() {
            self.spans.push(Span { text, tone });
        }
        self
    }

    pub fn hang(mut self, hang: usize) -> Self {
        self.hang = hang;
        self
    }

    /// The text without styles.
    pub fn text(&self) -> String {
        self.spans.iter().map(|span| span.text.as_str()).collect()
    }

    pub fn width(&self) -> usize {
        self.spans.iter().map(|span| span.text.width()).sum()
    }
}

/// Wrap `line` to `width` columns at spaces, breaking words longer than a
/// row. Continuation rows start with `line.hang` spaces.
pub fn wrap(line: &StyledLine, width: usize) -> Vec<StyledLine> {
    let width = width.max(8);
    if line.width() <= width {
        return vec![line.clone()];
    }
    let hang = line.hang.min(width / 2);
    let mut rows = Vec::new();
    let mut row = StyledLine::new();
    let mut used = 0;
    // Split into words that keep their trailing spaces and their tone.
    for span in &line.spans {
        for word in span.text.split_inclusive(' ') {
            let mut word = word;
            loop {
                let word_width = word.trim_end_matches(' ').width();
                if used + word_width <= width {
                    row.spans.push(Span {
                        text: word.to_string(),
                        tone: span.tone,
                    });
                    used += word.width();
                    break;
                }
                if used > hang && word_width <= width - hang {
                    rows.push(std::mem::take(&mut row));
                    row.spans.push(Span {
                        text: " ".repeat(hang),
                        tone: Tone::Plain,
                    });
                    used = hang;
                    continue;
                }
                // Break the word at the row's end.
                let room = width.saturating_sub(used).max(1);
                let mut taken = 0;
                let mut split = word.len();
                for (index, character) in word.char_indices() {
                    let size = character.width().unwrap_or(0);
                    if taken + size > room {
                        split = index;
                        break;
                    }
                    taken += size;
                }
                if split == 0 {
                    split = word.chars().next().map_or(word.len(), char::len_utf8);
                }
                row.spans.push(Span {
                    text: word[..split].to_string(),
                    tone: span.tone,
                });
                rows.push(std::mem::take(&mut row));
                row.spans.push(Span {
                    text: " ".repeat(hang),
                    tone: Tone::Plain,
                });
                used = hang;
                word = &word[split..];
                if word.is_empty() {
                    break;
                }
            }
        }
    }
    if row.spans.iter().any(|span| !span.text.trim().is_empty()) || rows.is_empty() {
        rows.push(row);
    }
    for row in &mut rows {
        if let Some(last) = row.spans.last_mut() {
            let trimmed = last.text.trim_end().len();
            last.text.truncate(trimmed);
        }
    }
    rows
}

/// Inline Markdown: `code`, **strong**; everything else is `base`.
pub fn inline(text: &str, base: Tone) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut rest = text;
    let push = |spans: &mut Vec<Span>, text: &str, tone: Tone| {
        if !text.is_empty() {
            spans.push(Span {
                text: sanitize(text).into_owned(),
                tone,
            });
        }
    };
    while !rest.is_empty() {
        let code = rest.find('`');
        let strong = rest.find("**");
        match (code, strong) {
            (Some(start), strong) if strong.is_none_or(|strong| start < strong) => {
                match rest[start + 1..].find('`') {
                    Some(length) => {
                        push(&mut spans, &rest[..start], base);
                        push(&mut spans, &rest[start + 1..start + 1 + length], Tone::Code);
                        rest = &rest[start + length + 2..];
                    }
                    None => {
                        push(&mut spans, rest, base);
                        break;
                    }
                }
            }
            (_, Some(start)) => match rest[start + 2..].find("**") {
                Some(length) if length > 0 => {
                    push(&mut spans, &rest[..start], base);
                    push(
                        &mut spans,
                        &rest[start + 2..start + 2 + length],
                        Tone::Strong,
                    );
                    rest = &rest[start + length + 4..];
                }
                _ => {
                    push(&mut spans, rest, base);
                    break;
                }
            },
            _ => {
                push(&mut spans, rest, base);
                break;
            }
        }
    }
    spans
}

/// Line-at-a-time Markdown for agent text. The only state is whether a
/// fenced code block is open, so streamed lines render as they arrive.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Markdown {
    in_code: bool,
}

/// Indent of agent text under its marker.
pub const AGENT_INDENT: &str = "  ";

impl Markdown {
    /// Render one line of agent text; `first` marks the message's first.
    pub fn line(&mut self, raw: &str, first: bool) -> Option<StyledLine> {
        let rendered = self.peek(raw, first);
        if raw.trim_start().starts_with("```") {
            self.in_code = !self.in_code;
        }
        rendered
    }

    /// Render a line without changing the state (the partial line of a
    /// stream). `None` hides it (a closing fence).
    pub fn peek(&self, raw: &str, first: bool) -> Option<StyledLine> {
        let lead = if first {
            StyledLine::new().push("● ", Tone::Accent)
        } else {
            StyledLine::plain(AGENT_INDENT)
        };
        let trimmed = raw.trim_start();
        if let Some(language) = trimmed.strip_prefix("```") {
            if self.in_code {
                return None;
            }
            let label = language.trim();
            return Some(
                lead.push("┌─", Tone::Dim)
                    .push(if label.is_empty() { "" } else { " " }, Tone::Dim)
                    .push(label, Tone::Dim),
            );
        }
        if self.in_code {
            return Some(lead.push("│ ", Tone::Dim).push(raw, Tone::Code).hang(4));
        }
        if let Some(heading) = ["### ", "## ", "# "]
            .iter()
            .find_map(|marker| trimmed.strip_prefix(marker))
        {
            return Some(lead.push(heading, Tone::Heading).hang(2));
        }
        let indent = raw.len() - trimmed.len();
        if let Some(item) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            let mut line = lead
                .push(" ".repeat(indent), Tone::Plain)
                .push("• ", Tone::Accent);
            line.spans.extend(inline(item, Tone::Plain));
            return Some(line.hang(4 + indent));
        }
        if let Some(quote) = trimmed.strip_prefix("> ") {
            let mut line = lead.push("▎ ", Tone::Dim);
            line.spans.extend(inline(quote, Tone::Italic));
            return Some(line.hang(4));
        }
        let mut line = lead;
        line.spans.extend(inline(raw, Tone::Plain));
        Some(line.hang(2 + indent.min(8)))
    }
}

/// The SGR parameters of each [`Tone`], in the order the tones are declared.
pub type Palette = [&'static str; 12];

const DEFAULT_PALETTE: Palette = [
    "",
    "38;5;245",
    "38;5;80",
    "1",
    "1;38;5;255",
    "1;38;5;117",
    "38;5;180",
    "38;5;114",
    "38;5;203",
    "38;5;221",
    "1;38;5;110",
    "3;38;5;250",
];

/// The built-in skins: name, what it is for, palette.
pub const SKINS: &[(&str, &str, Palette)] = &[
    (
        "default",
        "cyan accents on a dark terminal",
        DEFAULT_PALETTE,
    ),
    (
        "light",
        "darker colours for a light terminal",
        [
            "",
            "38;5;242",
            "38;5;25",
            "1",
            "1;38;5;232",
            "1;38;5;19",
            "38;5;94",
            "38;5;28",
            "38;5;124",
            "38;5;130",
            "1;38;5;54",
            "3;38;5;240",
        ],
    ),
    (
        "mono",
        "bold, dim and italic only",
        ["", "2", "1", "1", "1", "1;4", "", "", "1", "1", "1", "3"],
    ),
    (
        "ocean",
        "blues and greens",
        [
            "",
            "38;5;244",
            "38;5;39",
            "1",
            "1;38;5;195",
            "1;38;5;45",
            "38;5;151",
            "38;5;79",
            "38;5;204",
            "38;5;222",
            "1;38;5;75",
            "3;38;5;110",
        ],
    ),
    (
        "sunset",
        "warm oranges and pinks",
        [
            "",
            "38;5;245",
            "38;5;209",
            "1",
            "1;38;5;230",
            "1;38;5;216",
            "38;5;222",
            "38;5;150",
            "38;5;197",
            "38;5;220",
            "1;38;5;175",
            "3;38;5;181",
        ],
    ),
    (
        "contrast",
        "the 16 basic colours at full strength",
        [
            "", "37", "1;96", "1", "1;97", "1;4;97", "93", "1;92", "1;91", "1;93", "1;95", "3;97",
        ],
    ),
];

impl Tone {
    /// Every tone, in declaration order (the order of a [`Palette`]).
    pub const ALL: [(Tone, &'static str); 12] = [
        (Tone::Plain, "plain"),
        (Tone::Dim, "dim"),
        (Tone::Accent, "accent"),
        (Tone::Strong, "strong"),
        (Tone::User, "user"),
        (Tone::Heading, "heading"),
        (Tone::Code, "code"),
        (Tone::Ok, "ok"),
        (Tone::Error, "error"),
        (Tone::Warn, "warn"),
        (Tone::Tool, "tool"),
        (Tone::Italic, "italic"),
    ];

    /// The tone a skin file calls `name`.
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .find(|(_, known)| *known == name)
            .map(|(tone, _)| *tone)
    }
}

/// Colours of each tone: a skin. The default skin uses the 256-colour
/// palette; no skin colours anything when `NO_COLOR` is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    pub color: bool,
    palette: &'static Palette,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            color: std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty()),
            palette: &DEFAULT_PALETTE,
        }
    }
}

impl Theme {
    pub const PLAIN: Self = Self {
        color: false,
        palette: &DEFAULT_PALETTE,
    };

    /// The built-in skin `name`, coloured unless `NO_COLOR` is set.
    pub fn skin(name: &str) -> Option<Self> {
        let (_, _, palette) = SKINS.iter().find(|(known, _, _)| *known == name)?;
        Some(Self {
            palette,
            ..Self::default()
        })
    }

    /// This skin with `tones` replaced: each is a tone name ([`Tone::ALL`])
    /// and its SGR parameters (`1;38;5;80`). Parameters are digits and
    /// semicolons only, so a skin can colour text and do nothing else.
    pub fn with_tones<'a>(
        self,
        tones: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Result<Self, String> {
        let mut palette = *self.palette;
        let mut changed = false;
        for (name, sgr) in tones {
            let tone = Tone::named(name).ok_or_else(|| {
                format!(
                    "unknown tone `{}`; the tones are {}",
                    sanitize(name),
                    Tone::ALL.map(|(_, name)| name).join(", ")
                )
            })?;
            if sgr.len() > 32 || !sgr.chars().all(|c| c.is_ascii_digit() || c == ';') {
                return Err(format!(
                    "tone `{name}`: colour parameters are digits and semicolons, such as 1;38;5;80"
                ));
            }
            // A few short strings per skin, kept for the life of the process.
            palette[tone as usize] = Box::leak(sgr.to_string().into_boxed_str());
            changed = true;
        }
        Ok(if changed {
            Self {
                palette: Box::leak(Box::new(palette)),
                ..self
            }
        } else {
            self
        })
    }

    /// The SGR parameters of `tone`, empty for plain text.
    pub fn sgr(&self, tone: Tone) -> &'static str {
        if !self.color {
            return match tone {
                Tone::Strong | Tone::Heading | Tone::User => "1",
                Tone::Dim => "2",
                Tone::Italic => "3",
                _ => "",
            };
        }
        self.palette[tone as usize]
    }

    /// Write `line` with its styles (no line break).
    pub fn write_line(&self, out: &mut impl Write, line: &StyledLine) -> io::Result<()> {
        for span in &line.spans {
            // Spans are inert when built; this holds it for any built by hand.
            let text = sanitize(&span.text);
            let sgr = self.sgr(span.tone);
            if sgr.is_empty() {
                out.write_all(text.as_bytes())?;
            } else {
                write!(out, "\x1b[{sgr}m{text}\x1b[0m")?;
            }
        }
        Ok(())
    }
}

/// Where the terminal cursor goes in the live area.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Cursor {
    pub row: usize,
    pub column: usize,
}

/// A frame: lines to commit above the live area, the live area, and where
/// the cursor is in it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Frame {
    pub commit: Vec<StyledLine>,
    pub live: Vec<StyledLine>,
    pub cursor: Option<Cursor>,
}

/// Draws frames inline at the bottom of the terminal.
#[derive(Debug, Default)]
pub struct Painter {
    /// Display width of each live row on screen.
    drawn: Vec<usize>,
    /// The row of the live area the cursor is on.
    cursor_row: usize,
    width: usize,
    height: usize,
    /// Bytes written, for the measurements.
    pub bytes: u64,
    pub frames: u64,
}

impl Painter {
    pub fn new(width: u16, height: u16) -> Self {
        Self {
            width: usize::from(width.max(8)),
            height: usize::from(height.max(4)),
            ..Self::default()
        }
    }

    pub fn width(&self) -> usize {
        self.width
    }

    /// The terminal was resized: the rows already drawn are reflowed by the
    /// terminal, so count them again at the new width before clearing.
    pub fn resize(&mut self, width: u16, height: u16) {
        let width = usize::from(width.max(8));
        let rows = |widths: &[usize]| -> usize {
            widths
                .iter()
                .map(|drawn| drawn.div_ceil(width).max(1))
                .sum::<usize>()
        };
        if width != self.width {
            self.cursor_row = rows(&self.drawn[..self.cursor_row.min(self.drawn.len())]);
            let total = rows(&self.drawn);
            self.drawn = vec![0; total];
        }
        self.width = width;
        self.height = usize::from(height.max(4));
    }

    /// Draw `frame`: committed lines are written once above the live area,
    /// which is redrawn in place.
    pub fn paint(&mut self, out: &mut impl Write, theme: &Theme, frame: &Frame) -> io::Result<()> {
        let mut buffer = Vec::with_capacity(4096);
        // Synchronized output: the terminal shows the frame whole.
        buffer.extend_from_slice(b"\x1b[?2026h\x1b[?25l\r");
        if self.cursor_row > 0 {
            write!(buffer, "\x1b[{}A", self.cursor_row)?;
        }
        buffer.extend_from_slice(b"\x1b[J");
        for line in &frame.commit {
            for row in wrap(line, self.width) {
                theme.write_line(&mut buffer, &row)?;
                buffer.extend_from_slice(b"\r\n");
            }
        }
        let mut rows: Vec<StyledLine> = Vec::new();
        let mut cursor_row = 0;
        let mut cursor_column = 0;
        for (index, line) in frame.live.iter().enumerate() {
            let wrapped = wrap(line, self.width);
            if let Some(cursor) = frame.cursor.filter(|cursor| cursor.row == index) {
                // The editor pre-wraps its rows, so the cursor's row is one.
                cursor_row = rows.len();
                cursor_column = cursor.column.min(self.width - 1);
            }
            rows.extend(wrapped);
        }
        // Never taller than the screen: keep the bottom rows, where the
        // input and status line are.
        let limit = self.height.saturating_sub(1).max(1);
        if rows.len() > limit {
            let cut = rows.len() - limit;
            rows.drain(..cut);
            cursor_row = cursor_row.saturating_sub(cut);
        }
        self.drawn.clear();
        for (index, row) in rows.iter().enumerate() {
            if index > 0 {
                buffer.extend_from_slice(b"\r\n");
            }
            theme.write_line(&mut buffer, row)?;
            self.drawn.push(row.width());
        }
        let last = rows.len().saturating_sub(1);
        match frame.cursor {
            Some(_) => {
                if last > cursor_row {
                    write!(buffer, "\x1b[{}A", last - cursor_row)?;
                }
                write!(buffer, "\r")?;
                if cursor_column > 0 {
                    write!(buffer, "\x1b[{cursor_column}C")?;
                }
                self.cursor_row = cursor_row;
                buffer.extend_from_slice(b"\x1b[?25h");
            }
            None => self.cursor_row = last,
        }
        buffer.extend_from_slice(b"\x1b[?2026l");
        out.write_all(&buffer)?;
        out.flush()?;
        self.bytes += buffer.len() as u64;
        self.frames += 1;
        Ok(())
    }

    /// Leave the live area: the cursor goes below it, so the shell prompt
    /// starts on a fresh line.
    pub fn finish(&mut self, out: &mut impl Write) -> io::Result<()> {
        let below = self.drawn.len().saturating_sub(1 + self.cursor_row);
        if below > 0 {
            write!(out, "\x1b[{below}B")?;
        }
        out.write_all(b"\r\n\x1b[?25h")?;
        self.drawn.clear();
        self.cursor_row = 0;
        out.flush()
    }

    /// Write `bytes` above the live area as they are, followed by a line
    /// break: an inline image in a terminal's own image protocol
    /// ([`super::image`]). The caller builds the bytes; nothing from a model
    /// or a tool goes through here.
    pub fn commit_raw(&mut self, out: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
        out.write_all(b"\r")?;
        if self.cursor_row > 0 {
            write!(out, "\x1b[{}A", self.cursor_row)?;
        }
        out.write_all(b"\x1b[J")?;
        out.write_all(bytes)?;
        out.write_all(b"\r\n")?;
        self.drawn.clear();
        self.cursor_row = 0;
        out.flush()
    }

    /// Clear the screen and start the live area at the top.
    pub fn clear_screen(&mut self, out: &mut impl Write) -> io::Result<()> {
        out.write_all(b"\x1b[2J\x1b[3J\x1b[H")?;
        self.drawn.clear();
        self.cursor_row = 0;
        out.flush()
    }
}

/// A small virtual terminal that understands what the [`Painter`] writes
/// (text, line breaks, cursor moves, clears), for snapshot tests: the
/// screen's text rows after a session, including what scrolled off.
#[derive(Debug, Clone)]
pub struct Screen {
    width: usize,
    height: usize,
    /// Every row ever shown, oldest first; the last `height` are on screen.
    rows: Vec<Vec<char>>,
    /// Cursor row (index into the visible window) and column.
    row: usize,
    column: usize,
}

impl Screen {
    pub fn new(width: u16, height: u16) -> Self {
        let height = usize::from(height.max(1));
        Self {
            width: usize::from(width.max(1)),
            height,
            rows: vec![Vec::new(); height],
            row: 0,
            column: 0,
        }
    }

    fn top(&self) -> usize {
        self.rows.len() - self.height
    }

    fn line_feed(&mut self) {
        if self.row + 1 == self.height {
            self.rows.push(Vec::new());
        } else {
            self.row += 1;
        }
    }

    fn put(&mut self, character: char) {
        let size = character.width().unwrap_or(0).max(1);
        if self.column + size > self.width {
            self.column = 0;
            self.line_feed();
        }
        let index = self.top() + self.row;
        let row = &mut self.rows[index];
        while row.len() < self.column + size {
            row.push(' ');
        }
        row[self.column] = character;
        for offset in 1..size {
            // The second cell of a wide character.
            row[self.column + offset] = '\0';
        }
        self.column += size;
    }

    /// Feed bytes the terminal would receive.
    pub fn feed(&mut self, bytes: &[u8]) {
        let text = String::from_utf8_lossy(bytes);
        let mut characters = text.chars().peekable();
        while let Some(character) = characters.next() {
            match character {
                '\r' => self.column = 0,
                '\n' => self.line_feed(),
                '\x1b' => {
                    if matches!(characters.peek(), Some(']' | '_')) {
                        // An OSC or APC string (title, clipboard, notification,
                        // image): shown nowhere; ends at BEL or ESC \.
                        while let Some(next) = characters.next() {
                            if next == '\x07' {
                                break;
                            }
                            if next == '\x1b' {
                                characters.next();
                                break;
                            }
                        }
                        continue;
                    }
                    if characters.peek() != Some(&'[') {
                        continue;
                    }
                    characters.next();
                    let mut parameters = String::new();
                    let mut command = ' ';
                    for next in characters.by_ref() {
                        if next.is_ascii_alphabetic() {
                            command = next;
                            break;
                        }
                        parameters.push(next);
                    }
                    let count = parameters.parse::<usize>().unwrap_or(1).max(1);
                    match command {
                        'A' => self.row = self.row.saturating_sub(count),
                        'B' => self.row = (self.row + count).min(self.height - 1),
                        'C' => self.column = (self.column + count).min(self.width - 1),
                        'H' => {
                            self.row = 0;
                            self.column = 0;
                        }
                        'J' if parameters == "2" || parameters == "3" => {
                            let top = self.top();
                            for row in &mut self.rows[top..] {
                                row.clear();
                            }
                        }
                        'J' => {
                            let index = self.top() + self.row;
                            self.rows[index].truncate(self.column);
                            for row in &mut self.rows[index + 1..] {
                                row.clear();
                            }
                        }
                        'K' => {
                            let index = self.top() + self.row;
                            self.rows[index].truncate(self.column);
                        }
                        _ => {}
                    }
                }
                character if !character.is_control() => self.put(character),
                _ => {}
            }
        }
    }

    /// The text of every row, trailing spaces and empty trailing rows cut.
    pub fn text(&self) -> String {
        let mut rows: Vec<String> = self
            .rows
            .iter()
            .map(|row| {
                row.iter()
                    .filter(|cell| **cell != '\0')
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect();
        while rows.last().is_some_and(String::is_empty) {
            rows.pop();
        }
        rows.join("\n")
    }

    /// The visible rows only.
    pub fn visible(&self) -> String {
        self.rows[self.top()..]
            .iter()
            .map(|row| {
                row.iter()
                    .filter(|cell| **cell != '\0')
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(rows: &[StyledLine]) -> Vec<String> {
        rows.iter().map(StyledLine::text).collect()
    }

    #[test]
    fn wrapping_breaks_at_spaces_with_a_hanging_indent() {
        let line = StyledLine::plain("  alpha beta gamma delta epsilon").hang(2);
        assert_eq!(
            texts(&wrap(&line, 14)),
            ["  alpha beta", "  gamma delta", "  epsilon"]
        );
        let long = StyledLine::plain("x".repeat(25));
        let rows = wrap(&long, 10);
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|row| row.width() <= 10));
        // Wide characters count as two columns.
        let wide = StyledLine::plain("日本語の文章です。日本語");
        assert!(wrap(&wide, 10).iter().all(|row| row.width() <= 10));
    }

    #[test]
    fn markdown_lines_render_with_their_markers() {
        let mut markdown = Markdown::default();
        let render = |markdown: &mut Markdown, line: &str, first: bool| {
            markdown.line(line, first).map(|line| line.text())
        };
        assert_eq!(
            render(&mut markdown, "Hello `x` **y**", true).unwrap(),
            "● Hello x y"
        );
        assert_eq!(render(&mut markdown, "# Title", false).unwrap(), "  Title");
        assert_eq!(render(&mut markdown, "- item", false).unwrap(), "  • item");
        assert_eq!(
            render(&mut markdown, "```rust", false).unwrap(),
            "  ┌─ rust"
        );
        assert_eq!(
            render(&mut markdown, "let a = 1;", false).unwrap(),
            "  │ let a = 1;"
        );
        assert_eq!(render(&mut markdown, "```", false), None);
        assert_eq!(render(&mut markdown, "after", false).unwrap(), "  after");
        let spans = inline("a `b` **c** d", Tone::Plain);
        assert_eq!(
            spans.iter().map(|span| span.tone).collect::<Vec<_>>(),
            [
                Tone::Plain,
                Tone::Code,
                Tone::Plain,
                Tone::Strong,
                Tone::Plain
            ]
        );
        // Unbalanced markers are text.
        assert_eq!(inline("a `b", Tone::Plain).len(), 1);
        assert_eq!(inline("2 ** 3", Tone::Plain).len(), 1);
    }

    #[test]
    fn control_characters_are_made_visible_and_inert() {
        assert_eq!(sanitize("plain text"), "plain text");
        assert!(matches!(sanitize("plain text"), Cow::Borrowed(_)));
        assert_eq!(sanitize("\x1b[2J\x1b[H"), "␛[2J␛[H");
        assert_eq!(sanitize("\x1b]0;title\x07"), "␛]0;title␇");
        assert_eq!(sanitize("a\u{9b}b\u{7f}c"), "a\u{FFFD}b␡c");
        assert_eq!(sanitize("left\u{202E}right"), "left\u{FFFD}right");
        assert_eq!(sanitize("tab\there"), "tab    here");
        assert_eq!(sanitize("two\nlines"), "two␊lines");
        assert_eq!(sanitize_lines("one\r\ntwo\x1b[A\n"), "one\ntwo␛[A\n");
        // Every span is inert, however it was built.
        let line = StyledLine::plain("\x1b[31mred");
        assert_eq!(line.text(), "␛[31mred");
        assert!(inline("`\x1b[1m`", Tone::Plain)
            .iter()
            .all(|span| !span.text.contains('\x1b')));
        let mut out = Vec::new();
        let forged = StyledLine {
            spans: vec![Span {
                text: "\x1b]8;;http://x\x1b\\link".into(),
                tone: Tone::Plain,
            }],
            hang: 0,
        };
        Theme::PLAIN.write_line(&mut out, &forged).unwrap();
        assert!(!out.contains(&0x1b), "{:?}", String::from_utf8_lossy(&out));
    }

    #[test]
    fn the_painter_redraws_only_the_live_area() {
        let mut painter = Painter::new(40, 20);
        let theme = Theme::PLAIN;
        let mut out = Vec::new();
        let frame = Frame {
            commit: vec![StyledLine::plain("committed")],
            live: vec![StyledLine::plain("live 1"), StyledLine::plain("› input")],
            cursor: Some(Cursor { row: 1, column: 7 }),
        };
        painter.paint(&mut out, &theme, &frame).unwrap();
        let first = String::from_utf8(out.clone()).unwrap();
        assert!(
            first.contains("committed\r\nlive 1\r\n› input"),
            "{first:?}"
        );
        out.clear();
        painter
            .paint(
                &mut out,
                &theme,
                &Frame {
                    commit: Vec::new(),
                    live: vec![StyledLine::plain("live 2"), StyledLine::plain("› input")],
                    cursor: Some(Cursor { row: 1, column: 7 }),
                },
            )
            .unwrap();
        let second = String::from_utf8(out).unwrap();
        // Back to the live area's top row, clear it, redraw: the committed
        // line is not written again.
        assert!(
            second.starts_with("\x1b[?2026h\x1b[?25l\r\x1b[1A\x1b[J"),
            "{second:?}"
        );
        assert!(!second.contains("committed"));
    }
}
