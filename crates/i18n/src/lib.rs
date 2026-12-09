//! Translations of the terminal clients (`starlings`, its full-screen chat
//! and `starlings-tui`). A message is looked up by its English text in the
//! chosen language's catalog (`locales/<code>.json`), and is the English
//! text itself when the catalog lacks it. `{name}` in a message is replaced
//! by the argument of that name.
//!
//! The language is, in order: `STARLINGS_LANGUAGE`, the configuration's
//! top-level `language` key (given with [`set_language`]), then `LC_ALL`,
//! `LC_MESSAGES` and `LANG`. Catalogs other than English are machine drafts
//! awaiting review by native speakers.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::{OnceLock, RwLock};

/// Shipped languages: code and name in the language itself.
pub const LANGUAGES: &[(&str, &str)] = &[
    ("en", "English"),
    ("af", "Afrikaans"),
    ("ar", "العربية"),
    ("de", "Deutsch"),
    ("es", "Español"),
    ("fr", "Français"),
    ("ga", "Gaeilge"),
    ("hu", "Magyar"),
    ("it", "Italiano"),
    ("ja", "日本語"),
    ("ko", "한국어"),
    ("pt", "Português"),
    ("ru", "Русский"),
    ("tr", "Türkçe"),
    ("uk", "Українська"),
    ("zh", "简体中文"),
    ("zh-hant", "繁體中文"),
];

const SOURCES: [&str; 17] = [
    include_str!("../locales/en.json"),
    include_str!("../locales/af.json"),
    include_str!("../locales/ar.json"),
    include_str!("../locales/de.json"),
    include_str!("../locales/es.json"),
    include_str!("../locales/fr.json"),
    include_str!("../locales/ga.json"),
    include_str!("../locales/hu.json"),
    include_str!("../locales/it.json"),
    include_str!("../locales/ja.json"),
    include_str!("../locales/ko.json"),
    include_str!("../locales/pt.json"),
    include_str!("../locales/ru.json"),
    include_str!("../locales/tr.json"),
    include_str!("../locales/uk.json"),
    include_str!("../locales/zh.json"),
    include_str!("../locales/zh-hant.json"),
];

type Catalog = HashMap<String, &'static str>;
static CATALOGS: [OnceLock<Catalog>; 17] = [const { OnceLock::new() }; 17];
static CONFIGURED: RwLock<Option<usize>> = RwLock::new(None);
static CHOSEN: OnceLock<RwLock<usize>> = OnceLock::new();

fn catalog(index: usize) -> &'static Catalog {
    CATALOGS[index].get_or_init(|| {
        let parsed: HashMap<String, String> =
            serde_json::from_str(SOURCES[index]).unwrap_or_default();
        parsed
            .into_iter()
            .map(|(key, text)| (key, &*Box::leak(text.into_boxed_str())))
            .collect()
    })
}

/// `pt_BR.UTF-8`, `zh-TW`, `DE` → a shipped language code.
pub fn normalize(code: &str) -> Option<&'static str> {
    let code = code
        .split('.')
        .next()?
        .to_ascii_lowercase()
        .replace('_', "-");
    let mut parts = code.split('-');
    let first = parts.next()?;
    if first == "zh" {
        let traditional = parts.any(|part| matches!(part, "tw" | "hk" | "mo" | "hant"));
        return Some(if traditional { "zh-hant" } else { "zh" });
    }
    LANGUAGES
        .iter()
        .find(|(known, _)| *known == first)
        .map(|(known, _)| *known)
}

fn index_of(code: &str) -> Option<usize> {
    let code = normalize(code)?;
    LANGUAGES.iter().position(|(known, _)| *known == code)
}

fn detect() -> usize {
    let env = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
    if let Some(index) = env("STARLINGS_LANGUAGE").and_then(|code| index_of(&code)) {
        return index;
    }
    if let Some(index) = *CONFIGURED
        .read()
        .unwrap_or_else(|poison| poison.into_inner())
    {
        return index;
    }
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .find_map(env)
        .and_then(|code| index_of(&code))
        .unwrap_or(0)
}

fn chosen() -> &'static RwLock<usize> {
    CHOSEN.get_or_init(|| RwLock::new(detect()))
}

/// Use the configuration's `language` key (`STARLINGS_LANGUAGE` still wins).
/// Unknown or empty codes leave the locale's language in place.
pub fn set_language(code: Option<&str>) {
    *CONFIGURED
        .write()
        .unwrap_or_else(|poison| poison.into_inner()) = code.and_then(index_of);
    *chosen()
        .write()
        .unwrap_or_else(|poison| poison.into_inner()) = detect();
}

/// Speak English from now on, whatever the settings say: machine-readable
/// output (`--json`) is never translated.
pub fn use_english() {
    *chosen()
        .write()
        .unwrap_or_else(|poison| poison.into_inner()) = 0;
}

/// The language in use.
pub fn language() -> &'static str {
    LANGUAGES[*chosen().read().unwrap_or_else(|poison| poison.into_inner())].0
}

/// `english` in the language in use.
pub fn tr(english: &'static str) -> &'static str {
    tr_in(language(), english)
}

/// Whether the English catalog has `english`.
pub fn is_known(english: &str) -> bool {
    catalog(0).contains_key(english)
}

/// `english` in language `code`.
pub fn tr_in(code: &str, english: &'static str) -> &'static str {
    index_of(code)
        .filter(|index| *index > 0)
        .and_then(|index| catalog(index).get(english).copied())
        .unwrap_or(english)
}

/// Replace `{name}` in `message` by the argument of that name; unknown
/// names stay as they are.
pub fn format(message: &str, args: &[(&str, &dyn Display)]) -> String {
    let mut out = String::with_capacity(message.len() + 16);
    let mut rest = message;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}').map(|close| (&after[..close], close)) {
            Some((name, close))
                if !name.is_empty()
                    && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') =>
            {
                match args.iter().find(|(arg, _)| *arg == name) {
                    Some((_, value)) => out.push_str(&value.to_string()),
                    None => {
                        out.push('{');
                        out.push_str(name);
                        out.push('}');
                    }
                }
                rest = &after[close + 1..];
            }
            _ => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// `t!("English text")` is the text in the language in use;
/// `t!("Hello {name}", name = value)` also fills in the arguments.
#[macro_export]
macro_rules! t {
    ($english:literal) => {
        $crate::tr($english)
    };
    ($english:literal, $($name:ident = $value:expr),+ $(,)?) => {
        $crate::format($crate::tr($english), &[$((stringify!($name), &$value as &dyn ::std::fmt::Display)),+])
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn placeholders(text: &str) -> Vec<String> {
        let mut names: Vec<String> = text
            .split('{')
            .skip(1)
            .filter_map(|part| part.split_once('}').map(|(name, _)| name.to_string()))
            .filter(|name| {
                !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            })
            .collect();
        names.sort();
        names
    }

    #[test]
    fn locale_names_become_shipped_languages() {
        assert_eq!(normalize("pt_BR.UTF-8"), Some("pt"));
        assert_eq!(normalize("zh_TW"), Some("zh-hant"));
        assert_eq!(normalize("zh-CN"), Some("zh"));
        assert_eq!(normalize("DE"), Some("de"));
        assert_eq!(normalize("C"), None);
        assert_eq!(normalize(""), None);
    }

    #[test]
    fn arguments_are_filled_in_and_unknown_ones_kept() {
        let count = 3;
        assert_eq!(
            format("{count} of {name}", &[("count", &count), ("name", &"x")]),
            "3 of x"
        );
        assert_eq!(format("{missing} and {", &[]), "{missing} and {");
        assert_eq!(format("json {\"a\": 1}", &[]), "json {\"a\": 1}");
    }

    #[test]
    fn a_message_is_translated_or_stays_english() {
        assert_eq!(tr_in("en", "commands and keys"), "commands and keys");
        assert_eq!(
            tr_in("de", "a text no catalog has"),
            "a text no catalog has"
        );
        let german = tr_in("de", "commands and keys");
        assert!(!german.is_empty());
    }

    #[test]
    fn every_catalog_has_the_english_keys_and_placeholders() {
        let english = catalog(0);
        for (index, (code, _)) in LANGUAGES.iter().enumerate() {
            let parsed: HashMap<String, String> = serde_json::from_str(SOURCES[index])
                .unwrap_or_else(|error| panic!("{code}.json: {error}"));
            let mut missing: Vec<&String> = english
                .keys()
                .filter(|key| !parsed.contains_key(*key))
                .collect();
            missing.sort();
            assert!(missing.is_empty(), "{code} lacks {missing:?}");
            for (key, text) in &parsed {
                assert!(english.contains_key(key), "{code} has unknown key {key:?}");
                assert!(!text.trim().is_empty(), "{code}: {key:?} is empty");
                assert_eq!(
                    placeholders(text),
                    placeholders(key),
                    "{code}: placeholders of {key:?}"
                );
            }
        }
    }

    /// Every `t!("…")` in the terminal clients has an English entry, so the
    /// catalogs cover what they show.
    #[test]
    fn every_message_the_clients_use_is_in_the_english_catalog() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let english = catalog(0);
        let mut missing = Vec::new();
        for crate_dir in ["cli/src", "tui/src"] {
            let mut stack = vec![root.join(crate_dir)];
            while let Some(dir) = stack.pop() {
                for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        stack.push(path);
                    } else if path.extension().is_some_and(|ext| ext == "rs") {
                        let source = std::fs::read_to_string(&path).unwrap();
                        for message in messages(&source) {
                            if !english.contains_key(&message) {
                                missing.push(format!("{}: {message:?}", path.display()));
                            }
                        }
                    }
                }
            }
        }
        assert!(missing.is_empty(), "not in locales/en.json: {missing:#?}");
    }

    /// The literal first arguments of `t!(…)` in `source`.
    fn messages(source: &str) -> Vec<String> {
        let mut found = Vec::new();
        for (at, _) in source.match_indices("t!(\"") {
            if source[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
                continue;
            }
            let body = &source[at + 3..];
            let mut end = 1;
            let bytes = body.as_bytes();
            while end < bytes.len() && bytes[end] != b'"' {
                end += if bytes[end] == b'\\' { 2 } else { 1 };
            }
            if let Ok(text) = serde_json::from_str::<String>(&body[..=end]) {
                found.push(text);
            }
        }
        found
    }
}
