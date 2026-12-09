//! Text prepared for speech: markup removed, cut into sentence-sized pieces.

/// `text` as it should be spoken: code blocks left out, links reduced to
/// their label, emphasis and heading marks removed.
pub fn speakable(text: &str) -> String {
    let mut spoken = String::new();
    let mut in_code = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            continue;
        }
        let line = trimmed
            .trim_start_matches('#')
            .trim_start_matches(['>', ' ']);
        let line = ["- ", "* ", "+ "]
            .iter()
            .find_map(|mark| line.strip_prefix(mark))
            .unwrap_or(line);
        let mut cleaned = String::new();
        let mut rest = line;
        // `[label](address)` is spoken as its label.
        while let Some(open) = rest.find('[') {
            let Some(close) = rest[open..].find("](").map(|at| open + at) else {
                break;
            };
            let Some(end) = rest[close..].find(')').map(|at| close + at) else {
                break;
            };
            cleaned.push_str(&rest[..open]);
            cleaned.push_str(rest[open + 1..close].trim_start_matches('!'));
            rest = &rest[end + 1..];
        }
        cleaned.push_str(rest);
        let cleaned: String = cleaned
            .chars()
            .filter(|c| !matches!(c, '*' | '`' | '_' | '|'))
            .collect();
        let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
        if !cleaned.is_empty() {
            if !spoken.is_empty() {
                spoken.push('\n');
            }
            spoken.push_str(&cleaned);
        }
    }
    spoken
}

/// Sentences of `text`, each with its closing punctuation.
pub fn sentences(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut current = String::new();
    let mut characters = text.chars().peekable();
    while let Some(c) = characters.next() {
        if c == '\n' {
            if !current.trim().is_empty() {
                found.push(current.trim().to_string());
            }
            current.clear();
            continue;
        }
        current.push(c);
        let closes = matches!(c, '。' | '！' | '？')
            || (matches!(c, '.' | '!' | '?' | ';' | ':')
                && characters.peek().is_none_or(|next| next.is_whitespace()));
        if closes && !current.trim().is_empty() {
            found.push(current.trim().to_string());
            current.clear();
        }
    }
    if !current.trim().is_empty() {
        found.push(current.trim().to_string());
    }
    found
}

/// `text` in pieces of at most `max` characters, cut at sentence ends where
/// possible and at spaces otherwise.
pub fn chunks(text: &str, max: usize) -> Vec<String> {
    let max = max.max(1);
    let mut pieces: Vec<String> = Vec::new();
    let mut current = String::new();
    let flush = |current: &mut String, pieces: &mut Vec<String>| {
        if !current.trim().is_empty() {
            pieces.push(current.trim().to_string());
        }
        current.clear();
    };
    for sentence in sentences(text) {
        let length = sentence.chars().count();
        if current.chars().count() + length + 1 > max {
            flush(&mut current, &mut pieces);
        }
        if length <= max {
            if !current.is_empty() {
                current.push(' ');
            }
            current.push_str(&sentence);
            continue;
        }
        for word in sentence.split_whitespace() {
            if current.chars().count() + word.chars().count() + 1 > max {
                flush(&mut current, &mut pieces);
            }
            if word.chars().count() > max {
                let letters: Vec<char> = word.chars().collect();
                pieces.extend(
                    letters
                        .chunks(max)
                        .map(|part| part.iter().collect::<String>()),
                );
                continue;
            }
            if !current.is_empty() {
                current.push(' ');
            }
            current.push_str(word);
        }
    }
    flush(&mut current, &mut pieces);
    pieces
}

/// Pieces for streamed speech: the first sentence alone, so audio starts
/// early, then pieces of at most `max` characters.
pub fn stream_chunks(text: &str, max: usize) -> Vec<String> {
    let all = sentences(text);
    let Some((first, rest)) = all.split_first() else {
        return Vec::new();
    };
    let mut pieces = chunks(first, max);
    pieces.extend(chunks(&rest.join("\n"), max));
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_is_not_spoken() {
        let spoken = speakable("# Result\n\nSee **the** [guide](https://example.com/a) and `run`:\n```sh\nrm -rf /\n```\n- done");
        assert_eq!(spoken, "Result\nSee the guide and run:\ndone");
        assert_eq!(speakable("```\nonly code\n```"), "");
    }

    #[test]
    fn text_is_cut_at_sentence_ends_within_the_limit() {
        assert_eq!(
            sentences("One. Two! Is 3.5 ok? Yes"),
            ["One.", "Two!", "Is 3.5 ok?", "Yes"]
        );
        assert_eq!(sentences("你好。再见！"), ["你好。", "再见！"]);
        let pieces = chunks("One two. Three four. Five six.", 20);
        assert_eq!(pieces, ["One two. Three four.", "Five six."]);
        assert!(chunks(&"word ".repeat(50), 30)
            .iter()
            .all(|piece| piece.chars().count() <= 30));
        assert_eq!(chunks(&"x".repeat(25), 10).len(), 3);
        assert!(chunks("  ", 10).is_empty());
        assert_eq!(
            stream_chunks("Hi. This is more. And more.", 100),
            ["Hi.", "This is more. And more."]
        );
    }
}
