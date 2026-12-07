//! Task families and routing a task to one.

use std::collections::BTreeSet;

use kernel::context::{FactCategory, MemoryQuery, MemoryScope};
use serde::{Deserialize, Serialize};

use super::evidence::one_line;
use crate::port::{AgentId, KernelPort, PortError};

/// Memory project (and skill scope) prefix of a family's flock.
pub const FLOCK_PREFIX: &str = "flock:";
const FAMILIES_KEY: &str = "flock:families";

/// A task family the flock knows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Family {
    /// Name (lowercase words joined by hyphens).
    pub name: String,
    /// The family's skill, once the lead has written one.
    pub skill: Option<String>,
    /// Refinements since the skill was last written from scratch.
    pub refinements: u32,
    /// When the family was opened (RFC 3339).
    pub opened_at: String,
}

impl Family {
    /// The family's flock key: the memory project its agents work in and the
    /// scope its knowledge and skill are kept in.
    pub fn key(&self) -> String {
        key_of(&self.name)
    }
}

pub(crate) fn key_of(family: &str) -> String {
    format!("{FLOCK_PREFIX}{family}")
}

/// How a task was routed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Route {
    /// The task.
    pub task: String,
    /// The family it went to.
    pub family: String,
    /// Whether the task opened the family.
    pub opened: bool,
    /// `hint`, `skill`, `knowledge` or `new`.
    pub via: String,
    /// The match score (0-1000) that decided it.
    pub score: u32,
}

/// The families stored for `root`.
pub(crate) fn load(port: &dyn KernelPort, root: AgentId) -> Result<Vec<Family>, PortError> {
    Ok(port
        .kv_get(root, FAMILIES_KEY)?
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default())
}

pub(crate) fn save(
    port: &dyn KernelPort,
    root: AgentId,
    families: &[Family],
) -> Result<(), PortError> {
    let text =
        serde_json::to_string(families).map_err(|error| PortError::new(error.to_string()))?;
    port.kv_put(root, FAMILIES_KEY, &text)
}

const STOP_WORDS: [&str; 12] = [
    "the", "and", "for", "with", "that", "this", "from", "into", "a", "an", "to", "of",
];

/// Lowercase words of three letters or more, without stop words.
pub(crate) fn words(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|word| word.chars().count() >= 3 && !STOP_WORDS.contains(&word.as_str()))
        .collect()
}

/// Share of `task`'s words found in `text`, 0-1000.
fn keyword_share(task: &BTreeSet<String>, text: &str) -> u32 {
    if task.is_empty() {
        return 0;
    }
    let found = words(text);
    let shared = task.iter().filter(|word| found.contains(*word)).count();
    u32::try_from(shared * 1000 / task.len()).unwrap_or(1000)
}

/// A family name from a hint or a task: lowercase words joined by hyphens,
/// valid as a skill name.
pub(crate) fn slug(text: &str) -> String {
    let mut slug = String::new();
    for word in text
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .take(6)
    {
        if slug.len() + word.len() >= 48 {
            break;
        }
        if !slug.is_empty() {
            slug.push('-');
        }
        slug.push_str(&word.to_ascii_lowercase());
    }
    if slug.is_empty() {
        format!("family-{}", &uuid::Uuid::new_v4().simple().to_string()[..8])
    } else {
        slug
    }
}

/// Route `task`: the family named by `hint`; else the family whose skill
/// (by its name and description) or knowledge (vector and keyword search
/// over its findings, documents and run results) matches best, when the
/// match reaches `threshold`; else a new family.
pub(crate) async fn route(
    port: &dyn KernelPort,
    root: AgentId,
    families: &[Family],
    task: &str,
    hint: Option<&str>,
    threshold: u32,
) -> Result<Route, PortError> {
    let decided = |family: &str, opened: bool, via: &str, score: u32| Route {
        task: one_line(task, 200),
        family: family.to_string(),
        opened,
        via: via.into(),
        score,
    };
    if let Some(hint) = hint.filter(|hint| !hint.trim().is_empty()) {
        let name = slug(hint);
        let known = families.iter().any(|family| family.name == name);
        return Ok(decided(&name, !known, "hint", 1000));
    }
    let task_words = words(task);
    let mut best: Option<(String, &str, u32)> = None;
    let mut consider = |family: &str, via: &'static str, score: u32| {
        if best.as_ref().is_none_or(|(_, _, top)| score > *top) {
            best = Some((family.to_string(), via, score));
        }
    };
    for family in families {
        let Some(name) = &family.skill else { continue };
        if let Some(skill) = port.flock_skill(root, &family.key(), name)? {
            let text = format!("{} {} {}", family.name, skill.name, skill.description);
            consider(&family.name, "skill", keyword_share(&task_words, &text));
        }
    }
    if !families.is_empty() {
        let mut query = MemoryQuery::new(task);
        query.kinds = vec![
            FactCategory::Finding,
            FactCategory::Document,
            FactCategory::RunResult,
        ];
        query.scopes = Some(
            families
                .iter()
                .map(|family| MemoryScope::Project(family.key()))
                .collect(),
        );
        query.limit = 16;
        query.record_use = false;
        for hit in port.recall(root, query).await? {
            if let MemoryScope::Project(key) = &hit.fact.scope {
                if let Some(name) = key.strip_prefix(FLOCK_PREFIX) {
                    consider(name, "knowledge", hit.score);
                }
            }
        }
    }
    Ok(match best {
        Some((family, via, score)) if score >= threshold => decided(&family, false, via, score),
        _ => {
            let mut name = slug(task);
            if families.iter().any(|family| family.name == name) {
                name = format!("{name}-{}", &uuid::Uuid::new_v4().simple().to_string()[..6]);
            }
            decided(&name, true, "new", best.map_or(0, |(_, _, score)| score))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_are_valid_skill_names() {
        assert_eq!(
            slug("Add a CLI subcommand: `greet`!"),
            "add-a-cli-subcommand-greet"
        );
        assert!(slug("!!!").starts_with("family-"));
        kernel::skills::validate_skill_name(&slug(&"word ".repeat(40))).unwrap();
    }

    #[test]
    fn keyword_share_counts_task_words_found() {
        let task = words("Write the release note for version two");
        assert_eq!(keyword_share(&task, "release note writing"), 400);
        assert_eq!(keyword_share(&task, "unrelated"), 0);
    }
}
