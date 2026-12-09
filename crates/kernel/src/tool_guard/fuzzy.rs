//! Fuzzy matching for `edit_file` and `apply_patch`: used only after the
//! exact search found nothing.
//!
//! The search text is compared with the file line by line under three
//! normalisations, tried in order: trailing whitespace and line endings,
//! then indentation, then typographic quotes, dashes and spaces. A strategy
//! applies only when exactly one run of whole lines matches.

/// A fuzzy replacement that was applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuzzyEdit {
    /// The file's new content.
    pub content: String,
    /// The strategy that matched.
    pub strategy: &'static str,
}

/// Why no fuzzy replacement was made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FuzzyMiss {
    /// No strategy matched anything.
    NotFound,
    /// A strategy matched several regions.
    Ambiguous {
        /// The strategy that matched.
        strategy: &'static str,
        /// How many regions it matched.
        matches: usize,
    },
}

fn plain(character: char) -> char {
    match character {
        '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' | '\u{2032}' => '\'',
        '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{201F}' | '\u{2033}' => '"',
        '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2013}' | '\u{2014}' | '\u{2212}' => '-',
        '\u{00A0}' | '\u{2007}' | '\u{202F}' => ' ',
        other => other,
    }
}

fn trailing(line: &str) -> String {
    line.trim_end().to_string()
}

fn indentation(line: &str) -> String {
    line.trim().to_string()
}

fn typographic(line: &str) -> String {
    line.chars()
        .map(plain)
        .collect::<String>()
        .replace('\u{2026}', "...")
        .trim()
        .to_string()
}

type Normalise = fn(&str) -> String;

const STRATEGIES: [(&str, Normalise); 3] = [
    ("trailing_whitespace", trailing),
    ("indentation", indentation),
    ("typographic", typographic),
];

fn indent_of(line: &str) -> &str {
    &line[..line.len() - line.trim_start().len()]
}

/// Move `replace` from the indentation the search text was written with to
/// the indentation the file has.
fn reindent(replace: &str, written: &str, actual: &str) -> String {
    if written == actual {
        return replace.to_string();
    }
    replace
        .split_inclusive('\n')
        .map(|line| match line.strip_prefix(written) {
            Some(rest) if !line.trim().is_empty() => format!("{actual}{rest}"),
            _ => line.to_string(),
        })
        .collect()
}

/// Replace the one region of `content` that matches `search` under the first
/// strategy that matches anything.
pub fn replace(content: &str, search: &str, replace: &str) -> Result<FuzzyEdit, FuzzyMiss> {
    let whole_lines = search.ends_with('\n');
    let wanted: Vec<&str> = search
        .strip_suffix('\n')
        .unwrap_or(search)
        .split('\n')
        .collect();
    let lines: Vec<&str> = content.split_inclusive('\n').collect();
    if wanted.len() > lines.len() {
        return Err(FuzzyMiss::NotFound);
    }
    for (strategy, normalise) in STRATEGIES {
        let wanted: Vec<String> = wanted.iter().map(|line| normalise(line)).collect();
        if wanted.iter().all(String::is_empty) {
            continue;
        }
        let have: Vec<String> = lines.iter().map(|line| normalise(line)).collect();
        let starts: Vec<usize> = (0..=lines.len() - wanted.len())
            .filter(|start| have[*start..*start + wanted.len()] == wanted[..])
            .collect();
        match starts.len() {
            0 => continue,
            1 => {}
            matches => return Err(FuzzyMiss::Ambiguous { strategy, matches }),
        }
        let first = starts[0];
        let last = first + wanted.len() - 1;
        let begin: usize = lines[..first].iter().map(|line| line.len()).sum();
        let mut end: usize = begin
            + lines[first..=last]
                .iter()
                .map(|line| line.len())
                .sum::<usize>();
        let crlf = lines[first].ends_with("\r\n");
        if !whole_lines {
            // The search named the line without its ending: keep the file's.
            let last_line = lines[last];
            end -= last_line.len() - last_line.trim_end_matches(['\n', '\r']).len();
        }
        let mut replacement = if strategy == "trailing_whitespace" {
            replace.to_string()
        } else {
            reindent(
                replace,
                indent_of(search.split('\n').next().unwrap_or("")),
                indent_of(lines[first]),
            )
        };
        if crlf {
            replacement = replacement.replace("\r\n", "\n").replace('\n', "\r\n");
        }
        let mut updated = String::with_capacity(content.len() + replacement.len());
        updated.push_str(&content[..begin]);
        updated.push_str(&replacement);
        updated.push_str(&content[end..]);
        return Ok(FuzzyEdit {
            content: updated,
            strategy,
        });
    }
    Err(FuzzyMiss::NotFound)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trailing_whitespace_and_line_endings_are_ignored() {
        let content = "fn a() {  \r\n    one();\r\n}\r\nfn b() {}\r\n";
        let edit = replace(
            content,
            "fn a() {\n    one();\n}",
            "fn a() {\n    two();\n}",
        )
        .unwrap();
        assert_eq!(edit.strategy, "trailing_whitespace");
        assert_eq!(edit.content, "fn a() {\r\n    two();\r\n}\r\nfn b() {}\r\n");
    }

    #[test]
    fn indentation_is_ignored_and_the_files_indentation_is_kept() {
        let content = "impl X {\n    fn a() {\n        one();\n    }\n}\n";
        let edit = replace(
            content,
            "fn a() {\n    one();\n}",
            "fn a() {\n    one();\n    two();\n}",
        )
        .unwrap();
        assert_eq!(edit.strategy, "indentation");
        assert_eq!(
            edit.content,
            "impl X {\n    fn a() {\n        one();\n        two();\n    }\n}\n"
        );

        // The search was written deeper than the file.
        let edit = replace("a:\n  b: 1\n", "      b: 1", "      b: 2\n      c: 3").unwrap();
        assert_eq!(edit.content, "a:\n  b: 2\n  c: 3\n");
    }

    #[test]
    fn typographic_quotes_and_dashes_match_their_ascii_forms() {
        let content = "say(\u{201C}hi\u{201D}) \u{2014} it\u{2019}s fine\nnext\n";
        let edit = replace(content, "say(\"hi\") - it's fine", "say(\"bye\")").unwrap();
        assert_eq!(edit.strategy, "typographic");
        assert_eq!(edit.content, "say(\"bye\")\nnext\n");
    }

    #[test]
    fn several_matching_regions_are_refused_and_nothing_matches_nothing() {
        let content = "  x = 1\nother\n    x = 1\n";
        assert_eq!(
            replace(content, "x = 1", "x = 2"),
            Err(FuzzyMiss::Ambiguous {
                strategy: "indentation",
                matches: 2
            })
        );
        assert_eq!(replace(content, "y = 1", "y = 2"), Err(FuzzyMiss::NotFound));
        assert_eq!(replace(content, "\n\n", "x"), Err(FuzzyMiss::NotFound));
        assert_eq!(replace("a\n", "a\nb\nc\n", "x"), Err(FuzzyMiss::NotFound));
    }

    #[test]
    fn a_search_that_ends_a_line_replaces_the_line_ending_too() {
        let edit = replace("a  \nb\nc\n", "a\nb\n", "").unwrap();
        assert_eq!(edit.content, "c\n");
    }
}
