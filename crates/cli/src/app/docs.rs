//! The guides the desktop app and the web dashboard show on their Docs
//! page, built into the program so they match its version and work offline.

use serde_json::{json, Value};

use super::arg;

macro_rules! guides {
    ($(($file:literal, $title:literal)),* $(,)?) => {
        &[$(($file, $title, include_str!(concat!("../../../../docs/", $file)))),*]
    };
}

/// File name, title and text of each guide.
const GUIDES: &[(&str, &str, &str)] = guides![
    ("QUICKSTART.md", "Quick start"),
    ("INSTALL.md", "Install"),
    ("PROVIDERS.md", "Providers and models"),
    ("AUTH.md", "Sign-in and keys"),
    ("APPROVALS.md", "Approvals"),
    ("TOOLS.md", "Tools"),
    ("SKILLS.md", "Skills"),
    ("MEMORY.md", "Memory"),
    ("MCP.md", "MCP servers"),
    ("PLUGINS.md", "Plugins"),
    ("HOOKS.md", "Hooks"),
    ("GATEWAY.md", "Messaging gateway and jobs"),
    ("SANDBOX.md", "Sandbox"),
    ("DESKTOP_APP.md", "Desktop app"),
    ("SERVER_QUICKSTART.md", "Server and web dashboard"),
    ("CONFIG_REFERENCE.md", "Configuration reference"),
    ("THREAT_MODEL.md", "Security model"),
];

/// The guides, without their text.
pub(super) fn list() -> Value {
    json!(GUIDES
        .iter()
        .map(|(file, title, text)| json!({ "file": file, "title": title, "size": text.len() }))
        .collect::<Vec<_>>())
}

/// One guide: `{ file, title, text }`.
pub(super) fn read(args: &Value) -> Result<Value, String> {
    let file: String = arg(args, "file")?;
    GUIDES
        .iter()
        .find(|(name, _, _)| *name == file)
        .map(|(file, title, text)| json!({ "file": file, "title": title, "text": text }))
        .ok_or_else(|| format!("there is no guide '{file}'"))
}

/// Lines of the guides that contain every word of `query`, at most 50.
pub(super) fn search(args: &Value) -> Result<Value, String> {
    let query: String = arg(args, "query")?;
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return Ok(json!([]));
    }
    let mut hits = Vec::new();
    'guides: for (file, title, text) in GUIDES {
        for (number, line) in text.lines().enumerate() {
            let lower = line.to_lowercase();
            if words.iter().all(|word| lower.contains(word.as_str())) {
                hits.push(json!({
                    "file": file, "title": title, "line": number + 1,
                    "text": line.trim().chars().take(200).collect::<String>(),
                }));
                if hits.len() == 50 {
                    break 'guides;
                }
            }
        }
    }
    Ok(json!(hits))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_guide_is_built_in_and_searchable() {
        assert!(GUIDES.iter().all(|(_, _, text)| text.starts_with('#')));
        let guide = read(&json!({"file": "QUICKSTART.md"})).unwrap();
        assert!(guide["text"].as_str().unwrap().contains("starlings"));
        assert!(read(&json!({"file": "../Cargo.toml"})).is_err());
        let hits = search(&json!({"query": "starlings setup"})).unwrap();
        assert!(!hits.as_array().unwrap().is_empty());
        assert_eq!(search(&json!({"query": "  "})).unwrap(), json!([]));
    }
}
