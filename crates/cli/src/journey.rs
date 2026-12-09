//! The learning journey: what Starlings has learned over time (memory
//! entries and the skills agents wrote or the user installed), as a
//! timeline and as a graph of entries, skills and the conversations they
//! came from.

use std::collections::{BTreeMap, BTreeSet};

use kernel::context::{Fact, MemoryListFilter};
use kernel::skills::{SkillRecord, SkillSource, SkillStore};
use kernel::{AgentId, AgentKernelImpl};
use serde_json::{json, Value};
use starlings_i18n::t;

/// Usage of `starlings journey`.
pub const JOURNEY_USAGE: &str = "starlings journey [--json | --graph mermaid|dot] [--limit N]\n\
  What Starlings has learned, oldest first: memory entries and skills, with\n\
  where each came from. --graph prints the memory graph (entries, skills and\n\
  the conversations they came from) for a Mermaid or Graphviz renderer.\n\
  In a conversation: /journey [graph].";

/// One thing that was learned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// RFC 3339 time.
    pub at: String,
    /// `memory` or `skill`.
    pub kind: &'static str,
    /// Graph node id.
    pub id: String,
    pub title: String,
    /// Kind of memory entry, or how the skill arrived.
    pub detail: String,
    pub uses: u64,
    /// The conversation a memory entry came from.
    pub session: Option<String>,
    /// Memory entries a skill was written from.
    pub cites: Vec<String>,
}

fn clip(text: &str, limit: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut cut: String = flat.chars().take(limit).collect();
    if cut.len() < flat.len() {
        cut.push('…');
    }
    cut
}

fn memory_event(fact: &Fact) -> Event {
    Event {
        at: fact.created_at.to_rfc3339(),
        kind: "memory",
        id: format!("m{}", &fact.id.simple().to_string()[..8]),
        title: clip(&fact.content, 100),
        detail: format!("{}, {}", fact.category.label(), fact.source.label()),
        uses: fact.use_count,
        session: fact.source_session.clone(),
        cites: Vec::new(),
    }
}

fn skill_event(record: &SkillRecord) -> Event {
    Event {
        at: record.installed_at.clone(),
        kind: "skill",
        id: format!("s_{}", record.name.replace('-', "_")),
        title: format!("{}: {}", record.name, clip(&record.description, 80)),
        detail: match record.source {
            SkillSource::Installed => "installed",
            SkillSource::AgentAuthored => "written by an agent",
            SkillSource::Bundled => "shipped",
            SkillSource::Imported => "imported",
        }
        .to_string(),
        uses: record.use_count,
        session: None,
        cites: record
            .provenance
            .iter()
            .flat_map(|provenance| provenance.kb_entries.iter())
            .map(|entry| format!("m{}", &entry.simple().to_string()[..8]))
            .collect(),
    }
}

/// What `agent` can see of what was learned, oldest first. Shipped skills
/// that were never used are left out: they were not learned.
pub fn events(kernel: &AgentKernelImpl, agent: AgentId) -> Result<Vec<Event>, String> {
    let facts = kernel
        .context_manager
        .list_memory(agent, &MemoryListFilter::default())
        .map_err(|error| error.to_string())?;
    let skills = SkillStore::from_store(kernel.context_manager.clone())
        .visible_to_agent(agent)
        .map_err(|error| error.to_string())?;
    let mut events: Vec<Event> = facts.iter().map(memory_event).collect();
    events.extend(
        skills
            .iter()
            .filter(|record| record.source != SkillSource::Bundled || record.use_count > 0)
            .map(skill_event),
    );
    events.sort_by(|left, right| left.at.cmp(&right.at).then(left.id.cmp(&right.id)));
    Ok(events)
}

/// The timeline, one line per event under a line per day; the last `limit`
/// events when there are more.
pub fn timeline(events: &[Event], limit: usize) -> String {
    if events.is_empty() {
        return t!("Nothing learned yet. Memory fills as conversations go on (docs/MEMORY.md), and skills are written after tool-heavy turns (docs/SKILLS.md).").into();
    }
    let skipped = events.len().saturating_sub(limit.max(1));
    let mut lines = Vec::new();
    if skipped > 0 {
        lines.push(format!(
            "({})",
            t!(
                "{count} earlier not shown; --limit N shows more",
                count = skipped
            )
        ));
    }
    let mut day = String::new();
    for event in &events[skipped..] {
        let date = event.at.get(..10).unwrap_or_default();
        if date != day {
            day = date.to_string();
            lines.push(day.clone());
        }
        let used = match event.uses {
            0 => String::new(),
            1 => format!(", {}", t!("used once")),
            uses => format!(", {}", t!("used {count} times", count = uses)),
        };
        let detail = match event.detail.as_str() {
            "installed" => t!("installed"),
            "written by an agent" => t!("written by an agent"),
            "shipped" => t!("shipped"),
            "imported" => t!("imported"),
            other => other,
        };
        lines.push(format!(
            "  {:<6} {}  ({detail}{used})",
            event.kind, event.title
        ));
    }
    let memories = events.iter().filter(|event| event.kind == "memory").count();
    lines.push(t!(
        "{memories} memory entries, {skills} skills.",
        memories = memories,
        skills = events.len() - memories
    ));
    lines.join("\n")
}

/// The graph's edges: an entry to the conversation it came from, a skill
/// to the entries it was written from, and two entries that share a
/// conversation are linked through it.
/// `(from, to, label)`.
type Edge = (String, String, &'static str);

fn edges(events: &[Event]) -> (BTreeMap<String, String>, Vec<Edge>) {
    let ids: BTreeSet<&str> = events.iter().map(|event| event.id.as_str()).collect();
    let mut sessions: BTreeMap<String, String> = BTreeMap::new();
    let mut edges = Vec::new();
    for event in events {
        if let Some(session) = &event.session {
            let node = format!(
                "c{}",
                session
                    .chars()
                    .filter(char::is_ascii_alphanumeric)
                    .take(8)
                    .collect::<String>()
            );
            sessions.insert(node.clone(), clip(session, 12));
            edges.push((node, event.id.clone(), "taught"));
        }
        for cited in &event.cites {
            if ids.contains(cited.as_str()) {
                edges.push((cited.clone(), event.id.clone(), "became"));
            }
        }
    }
    (sessions, edges)
}

fn label(text: &str) -> String {
    clip(text, 48)
        .chars()
        .map(|c| {
            if matches!(
                c,
                '"' | '[' | ']' | '(' | ')' | '{' | '}' | '<' | '>' | '|' | '#' | ';' | '`' | '\\'
            ) {
                ' '
            } else {
                c
            }
        })
        .collect()
}

/// The graph as Mermaid (`flowchart`) or Graphviz (`dot`) text.
pub fn graph(events: &[Event], format: &str) -> Result<String, String> {
    let (sessions, edges) = edges(events);
    let mut out = String::new();
    match format {
        "mermaid" => {
            out.push_str("flowchart LR\n");
            for (node, name) in &sessions {
                out.push_str(&format!("  {node}((\"conversation {}\"))\n", label(name)));
            }
            for event in events {
                let (open, close) = if event.kind == "skill" {
                    ("[[\"", "\"]]")
                } else {
                    ("[\"", "\"]")
                };
                out.push_str(&format!(
                    "  {}{open}{}{close}\n",
                    event.id,
                    label(&event.title)
                ));
            }
            for (from, to, why) in &edges {
                out.push_str(&format!("  {from} -->|{why}| {to}\n"));
            }
        }
        "dot" => {
            out.push_str("digraph journey {\n  rankdir=LR;\n");
            for (node, name) in &sessions {
                out.push_str(&format!(
                    "  {node} [shape=circle, label=\"conversation {}\"];\n",
                    label(name)
                ));
            }
            for event in events {
                let shape = if event.kind == "skill" {
                    "box3d"
                } else {
                    "box"
                };
                out.push_str(&format!(
                    "  {} [shape={shape}, label=\"{}\"];\n",
                    event.id,
                    label(&event.title)
                ));
            }
            for (from, to, why) in &edges {
                out.push_str(&format!("  {from} -> {to} [label=\"{why}\"];\n"));
            }
            out.push_str("}\n");
        }
        other => {
            return Err(t!(
                "unknown graph format '{format}': use mermaid or dot",
                format = other
            ))
        }
    }
    Ok(out)
}

/// The journey as JSON: events, conversations and edges.
pub fn to_json(events: &[Event]) -> Value {
    let (sessions, edges) = edges(events);
    json!({
        "events": events.iter().map(|event| json!({
            "at": event.at, "kind": event.kind, "id": event.id, "title": event.title,
            "detail": event.detail, "uses": event.uses, "session": event.session,
        })).collect::<Vec<_>>(),
        "conversations": sessions,
        "edges": edges.iter().map(|(from, to, why)| json!({"from": from, "to": to, "relation": why})).collect::<Vec<_>>(),
    })
}

/// `/journey [graph [mermaid|dot]]` for the conversation's agent.
pub fn command(kernel: &AgentKernelImpl, agent: AgentId, argument: &str) -> String {
    let events = match events(kernel, agent) {
        Ok(events) => events,
        Err(error) => return t!("Journey unavailable: {error}", error = error),
    };
    let words: Vec<&str> = argument.split_whitespace().collect();
    match words.as_slice() {
        [] => timeline(&events, 40),
        ["graph"] => graph(&events, "mermaid").unwrap_or_else(|error| error),
        ["graph", format] => graph(&events, format).unwrap_or_else(|error| error),
        _ => t!("Use: /journey [graph [mermaid|dot]]").into(),
    }
}

/// `starlings journey ...`: opens the local store and shows the journey of
/// the most recent conversation's agent.
pub fn run(arguments: &[String]) -> i32 {
    let mut json_output = false;
    let mut format: Option<String> = None;
    let mut limit = 200usize;
    let mut iterator = arguments.iter();
    while let Some(argument) = iterator.next() {
        match argument.as_str() {
            "-h" | "--help" | "help" => {
                println!("{JOURNEY_USAGE}");
                return 0;
            }
            "--json" => {
                json_output = true;
                starlings_i18n::use_english();
            }
            "--graph" => match iterator.next() {
                Some(value) => format = Some(value.clone()),
                None => format = Some("mermaid".into()),
            },
            "--limit" => match iterator.next().and_then(|value| value.parse().ok()) {
                Some(value) => limit = value,
                None => {
                    eprintln!(
                        "starlings journey: {}\n\n{JOURNEY_USAGE}",
                        t!("--limit needs a number")
                    );
                    return 2;
                }
            },
            other => {
                eprintln!(
                    "starlings journey: {}\n\n{JOURNEY_USAGE}",
                    t!("unknown argument '{argument}'", argument = other)
                );
                return 2;
            }
        }
    }
    let result = (|| -> Result<String, String> {
        let config = kernel::config::Config::try_load().map_err(|error| error.to_string())?;
        let kernel = AgentKernelImpl::from_config(&config).map_err(|error| {
            t!(
                "cannot open the data directory {path} (is a Starlings process using it?): {error}",
                path = config.data_dir.display(),
                error = error
            )
        })?;
        let Some(agent) = kernel
            .context_manager
            .list_conversations()
            .into_iter()
            .find_map(|(_, agent, _)| agent.parse::<AgentId>().ok())
        else {
            return Ok(timeline(&[], limit));
        };
        let events = events(&kernel, agent)?;
        if json_output {
            return serde_json::to_string_pretty(&to_json(&events))
                .map_err(|error| error.to_string());
        }
        match &format {
            Some(format) => graph(&events, format),
            None => Ok(timeline(&events, limit)),
        }
    })();
    match result {
        Ok(text) => {
            println!("{}", text.trim_end());
            0
        }
        Err(error) => {
            eprintln!("starlings journey: {error}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(at: &str, kind: &'static str, id: &str, title: &str) -> Event {
        Event {
            at: at.into(),
            kind,
            id: id.into(),
            title: title.into(),
            detail: "preference, user".into(),
            uses: 0,
            session: None,
            cites: Vec::new(),
        }
    }

    fn sample() -> Vec<Event> {
        let mut first = event(
            "2026-01-02T10:00:00+00:00",
            "memory",
            "m1",
            "Prefers \"tabs\" [always]",
        );
        first.session = Some("conv-12345678-abcd".into());
        first.uses = 3;
        let second = event(
            "2026-01-02T11:00:00+00:00",
            "memory",
            "m2",
            "Deploys on Fridays",
        );
        let mut skill = event(
            "2026-01-05T09:00:00+00:00",
            "skill",
            "s_release",
            "release: Cut a release",
        );
        skill.detail = "written by an agent".into();
        skill.cites = vec!["m2".into(), "m404".into()];
        skill.uses = 1;
        vec![first, second, skill]
    }

    #[test]
    fn the_timeline_groups_by_day_and_counts() {
        let text = timeline(&sample(), 40);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "2026-01-02");
        assert!(
            lines[1].contains("memory") && lines[1].ends_with("(preference, user, used 3 times)")
        );
        assert_eq!(lines[3], "2026-01-05");
        assert!(lines[4].ends_with("(written by an agent, used once)"));
        assert_eq!(lines[5], "2 memory entries, 1 skills.");
        let limited = timeline(&sample(), 1);
        assert!(limited.starts_with("(2 earlier not shown"));
        assert!(timeline(&[], 10).starts_with("Nothing learned yet"));
    }

    #[test]
    fn the_graph_links_conversations_entries_and_skills() {
        let events = sample();
        let mermaid = graph(&events, "mermaid").unwrap();
        assert!(mermaid.starts_with("flowchart LR\n"));
        assert!(
            mermaid.contains("cconv1234((\"conversation conv-1234567…\"))"),
            "{mermaid}"
        );
        assert!(
            mermaid.contains("m1[\"Prefers  tabs   always \"]"),
            "{mermaid}"
        );
        assert!(mermaid.contains("s_release[[\"release: Cut a release\"]]"));
        assert!(mermaid.contains("cconv1234 -->|taught| m1"));
        assert!(mermaid.contains("m2 -->|became| s_release"));
        assert!(
            !mermaid.contains("m404"),
            "an entry that is gone has no edge"
        );
        let dot = graph(&events, "dot").unwrap();
        assert!(dot.starts_with("digraph journey {") && dot.trim_end().ends_with('}'));
        assert!(dot.contains("m2 -> s_release [label=\"became\"];"));
        assert!(graph(&events, "svg").is_err());
        let value = to_json(&events);
        assert_eq!(value["events"].as_array().unwrap().len(), 3);
        assert_eq!(value["edges"].as_array().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn a_new_agent_has_learned_nothing_yet() {
        let kernel = AgentKernelImpl::new().unwrap();
        let agent = kernel
            .create_agent_full(kernel::AgentConfig {
                name: "journey".into(),
                task: "t".into(),
                llm_provider: "test".into(),
                permission_profile: "read-only".into(),
                priority: kernel::Priority::default(),
                sandbox_config: None,
            })
            .await
            .unwrap()
            .id;
        assert!(command(&kernel, agent, "").starts_with("Nothing learned yet"));
        assert_eq!(
            command(&kernel, agent, "graph dot").lines().next(),
            Some("digraph journey {")
        );
        assert!(command(&kernel, agent, "nonsense words").starts_with("Use:"));
    }
}
