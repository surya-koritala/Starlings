//! `/memory` in the interactive terminal: list, show, forget and pin the
//! entries the conversation's agent can see.
//!
//! These are the user's own commands. They run as the user, never through
//! the model: `pin` confirms an entry (it becomes trusted and is always in
//! the memory snapshot of new conversations) and `forget` retracts it (it
//! stays recoverable with `starlingsctl memory restore`).

use kernel::context::memory_store::scope_section;
use kernel::context::{Fact, MemoryActor, MemoryListFilter, MemoryTrust};
use kernel::{AgentId, AgentKernelImpl};
use starlings_i18n::t;

/// Usage line of `/memory`.
pub const MEMORY_USAGE: &str = "/memory [list] | show ID | forget ID | pin ID";

fn one_line(text: &str, limit: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= limit {
        flat
    } else {
        let mut out: String = flat.chars().take(limit).collect();
        out.push('…');
        out
    }
}

fn short_id(fact: &Fact) -> String {
    fact.id.simple().to_string()[..8].to_string()
}

fn visible(kernel: &AgentKernelImpl, agent: AgentId) -> Result<Vec<Fact>, String> {
    kernel
        .context_manager
        .list_memory(agent, &MemoryListFilter::default())
        .map_err(|error| error.to_string())
}

/// The visible entry whose id is `id` or starts with it (at least four
/// characters, dashes ignored).
fn resolve(kernel: &AgentKernelImpl, agent: AgentId, id: &str) -> Result<Fact, String> {
    let wanted: String = id
        .chars()
        .filter(|c| *c != '-')
        .collect::<String>()
        .to_lowercase();
    if wanted.len() < 4 {
        return Err(t!("give at least the first four characters of the entry id").into());
    }
    let mut matches: Vec<Fact> = visible(kernel, agent)?
        .into_iter()
        .filter(|fact| fact.id.simple().to_string().starts_with(&wanted))
        .collect();
    match matches.len() {
        0 => Err(t!("no memory entry {id}", id = id)),
        1 => Ok(matches.remove(0)),
        _ => Err(t!(
            "{id} matches several entries; give more characters",
            id = id
        )),
    }
}

/// Run one `/memory` command for the conversation's agent and return the
/// text to print.
pub async fn run(kernel: &AgentKernelImpl, agent: AgentId, line: &str) -> String {
    let mut words = line.split_whitespace().skip(1);
    let result = match (words.next(), words.next()) {
        (None | Some("list"), None) => list(kernel, agent),
        (Some("show"), Some(id)) => show(kernel, agent, id),
        (Some("forget"), Some(id)) => forget(kernel, agent, id),
        (Some("pin"), Some(id)) => pin(kernel, agent, id),
        _ => Err(t!("usage: {usage}", usage = MEMORY_USAGE)),
    };
    result.unwrap_or_else(|error| format!("memory: {error}"))
}

/// One entry as the memory panels of the desktop and web clients show it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct MemoryEntry {
    pub id: String,
    pub short_id: String,
    /// `profile`, `project` or `agent`.
    pub section: String,
    pub pinned: bool,
    pub category: String,
    pub content: String,
    pub updated_at: String,
}

/// The entries `/memory list` shows, as data: profile, then project, then
/// agent, newest first within each part.
pub fn entries(kernel: &AgentKernelImpl, agent: AgentId) -> Result<Vec<MemoryEntry>, String> {
    let mut rows: Vec<MemoryEntry> = visible(kernel, agent)?
        .iter()
        .map(|fact| MemoryEntry {
            id: fact.id.to_string(),
            short_id: short_id(fact),
            section: scope_section(&fact.scope).to_string(),
            pinned: fact.is_user_backed(),
            category: fact.category.label().to_string(),
            content: fact.content.clone(),
            updated_at: fact.updated_at.to_rfc3339(),
        })
        .collect();
    let rank = |section: &str| match section {
        "profile" => 0,
        "project" => 1,
        _ => 2,
    };
    rows.sort_by(|left, right| {
        rank(&left.section)
            .cmp(&rank(&right.section))
            .then_with(|| right.updated_at.cmp(&left.updated_at))
    });
    Ok(rows)
}

fn list(kernel: &AgentKernelImpl, agent: AgentId) -> Result<String, String> {
    let entries = visible(kernel, agent)?;
    if entries.is_empty() {
        return Ok(t!("No memory entries yet. They are written by the background review, by the model's memory_store tool, and by `starlings import`.").into());
    }
    let mut out = String::new();
    for (section, title) in [
        ("profile", t!("Profile (about you, every project)")),
        ("project", t!("This project")),
        ("agent", t!("This agent only")),
    ] {
        let rows: Vec<&Fact> = entries
            .iter()
            .filter(|fact| scope_section(&fact.scope) == section)
            .collect();
        if rows.is_empty() {
            continue;
        }
        out.push_str(&format!("{title}:\n"));
        for fact in rows.iter().take(50) {
            let mark = if fact.is_user_backed() {
                t!("pinned")
            } else {
                t!("unverified")
            };
            out.push_str(&format!(
                "  {}  {:<10} {:<12} {}\n",
                short_id(fact),
                mark,
                fact.category.label(),
                one_line(&fact.content, 100)
            ));
        }
        if rows.len() > 50 {
            out.push_str(&format!(
                "  ({})\n",
                t!("{count} more", count = rows.len() - 50)
            ));
        }
    }
    out.push_str(t!(
        "/memory show ID · /memory pin ID (always remember) · /memory forget ID"
    ));
    Ok(out)
}

fn show(kernel: &AgentKernelImpl, agent: AgentId, id: &str) -> Result<String, String> {
    let fact = resolve(kernel, agent, id)?;
    let history = kernel
        .context_manager
        .memory_history(agent, fact.id)
        .map(|history| history.len())
        .unwrap_or(0);
    Ok(format!(
        "{}\n  id          {}\n  part        {}\n  kind        {}\n  trust       {}\n  source      {}\n  confidence  {}\n  written     {}\n  updated     {}\n  used        {} times\n  versions    {} earlier",
        fact.content,
        fact.id,
        scope_section(&fact.scope),
        fact.category.label(),
        if fact.is_user_backed() {
            t!("pinned (you stand behind it)")
        } else if fact.trust == MemoryTrust::Trusted {
            t!("trusted")
        } else {
            t!("unverified")
        },
        fact.source.label(),
        fact.confidence,
        fact.created_at.format("%Y-%m-%d %H:%M"),
        fact.updated_at.format("%Y-%m-%d %H:%M"),
        fact.use_count,
        history,
    ))
}

fn forget(kernel: &AgentKernelImpl, agent: AgentId, id: &str) -> Result<String, String> {
    let fact = resolve(kernel, agent, id)?;
    kernel
        .context_manager
        .retract_memory(agent, fact.id, "forgotten by the user", &MemoryActor::User)
        .map_err(|error| error.to_string())?;
    Ok(t!(
        "Forgotten: {content}. It is no longer recalled; `starlingsctl memory show {agent} {id}` lists the version to restore.",
        content = one_line(&fact.content, 80),
        agent = agent,
        id = fact.id
    ))
}

fn pin(kernel: &AgentKernelImpl, agent: AgentId, id: &str) -> Result<String, String> {
    let fact = resolve(kernel, agent, id)?;
    kernel
        .context_manager
        .confirm_memory(agent, fact.id)
        .map_err(|error| error.to_string())?
        .ok_or(t!("the entry is gone"))?;
    Ok(t!(
        "Pinned: {content}. It is trusted now and in the memory of every new conversation.",
        content = one_line(&fact.content, 80)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kernel::context::{FactCategory, MemoryScope, MemorySource, NewMemory};

    async fn agent(kernel: &AgentKernelImpl) -> AgentId {
        kernel
            .create_agent_full(kernel::AgentConfig {
                name: "cli-agent".into(),
                task: "test".into(),
                llm_provider: "none".into(),
                permission_profile: "standard".into(),
                priority: kernel::Priority::default(),
                sandbox_config: None,
            })
            .await
            .unwrap()
            .id
    }

    #[tokio::test]
    async fn list_show_pin_and_forget_work_on_id_prefixes() {
        let kernel = AgentKernelImpl::new().unwrap();
        let agent = agent(&kernel).await;
        kernel
            .context_manager
            .set_memory_project(agent, Some("/work/app"))
            .unwrap();
        let memory = &kernel.context_manager;
        let profile = memory
            .remember(
                agent,
                NewMemory::from_agent(
                    "Prefers short answers.",
                    FactCategory::Preference,
                    MemoryScope::Global,
                    Some(60),
                    None,
                    None,
                ),
            )
            .await
            .unwrap();
        memory
            .remember(
                agent,
                NewMemory::unverified(
                    "Tests run with make check.",
                    FactCategory::Fact,
                    MemoryScope::Project("/work/app".into()),
                    MemorySource::AgentInference,
                ),
            )
            .await
            .unwrap();

        let listed = run(&kernel, agent, "/memory").await;
        let profile_at = listed.find("Profile").unwrap();
        let project_at = listed.find("This project").unwrap();
        assert!(profile_at < project_at, "{listed}");
        assert!(listed.contains("unverified"));

        let prefix = &profile.id.simple().to_string()[..6];
        assert!(run(&kernel, agent, &format!("/memory show {prefix}"))
            .await
            .contains("Prefers short answers."));
        assert!(run(&kernel, agent, &format!("/memory pin {prefix}"))
            .await
            .starts_with("Pinned"));
        let pinned = memory.get_memory(agent, profile.id).unwrap().unwrap();
        assert!(pinned.is_user_backed());
        assert!(run(&kernel, agent, &format!("/memory forget {prefix}"))
            .await
            .starts_with("Forgotten"));
        assert!(!run(&kernel, agent, "/memory list")
            .await
            .contains("Prefers short answers."));
        assert!(run(&kernel, agent, "/memory pin ab")
            .await
            .contains("at least the first four"));
        assert!(run(&kernel, agent, "/memory frobnicate")
            .await
            .contains("usage"));
    }
}
