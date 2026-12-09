//! Overlays of the chat: the agents tree with per-agent controls, and the
//! dock of background commands shown above the input. What they look like
//! is in [`Look`], so a restyle changes one place.

use kernel::agent::{AgentInfo, AgentKernel as _};
use kernel::AgentId;
use starlings_tui::chat::{Choice, ChoiceRun, StyledLine, Tone};

use super::{client, lines, short, text, ClientEffect};
use crate::commands::{Chat, Outcome};

/// Glyphs and words of the overlays.
pub struct Look {
    pub branch: &'static str,
    pub last: &'static str,
    pub pipe: &'static str,
    pub gap: &'static str,
    pub process: &'static str,
}

pub const LOOK: Look = Look {
    branch: "├ ",
    last: "└ ",
    pipe: "│ ",
    gap: "  ",
    process: "  ⚙ ",
};

/// `agents` as a tree, depth first: each agent with the prefix that draws
/// its place. Roots are those without a spawner among `agents`; `first`'s
/// tree comes first, then the rest by creation time.
pub fn tree(
    agents: &[AgentInfo],
    parent_of: impl Fn(AgentId) -> Option<AgentId>,
    first: AgentId,
) -> Vec<(String, &AgentInfo)> {
    let known = |id: AgentId| agents.iter().any(|agent| agent.id == id);
    let parent = |agent: &AgentInfo| parent_of(agent.id).filter(|parent| known(*parent));
    let mut roots: Vec<&AgentInfo> = agents
        .iter()
        .filter(|agent| parent(agent).is_none())
        .collect();
    roots.sort_by_key(|agent| (agent.id != first, agent.created_at));
    let mut out = Vec::new();
    fn walk<'a>(
        agent: &'a AgentInfo,
        lead: String,
        own: &str,
        agents: &'a [AgentInfo],
        parent: &dyn Fn(&AgentInfo) -> Option<AgentId>,
        out: &mut Vec<(String, &'a AgentInfo)>,
    ) {
        out.push((format!("{lead}{own}"), agent));
        let mut children: Vec<&AgentInfo> = agents
            .iter()
            .filter(|child| parent(child) == Some(agent.id))
            .collect();
        children.sort_by_key(|child| child.created_at);
        let below = match own {
            "" => lead,
            own if own == LOOK.last => format!("{lead}{}", LOOK.gap),
            _ => format!("{lead}{}", LOOK.pipe),
        };
        let count = children.len();
        for (index, child) in children.into_iter().enumerate() {
            let own = if index + 1 == count {
                LOOK.last
            } else {
                LOOK.branch
            };
            walk(child, below.clone(), own, agents, parent, out);
        }
    }
    for root in roots {
        walk(root, String::new(), "", agents, &parent, &mut out);
    }
    out
}

fn state(agent: &AgentInfo) -> String {
    format!("{:?}", agent.state).to_lowercase()
}

fn find(chat: &Chat, id: &str) -> Option<AgentInfo> {
    chat.kernel
        .agent_manager
        .list_agents(None)
        .into_iter()
        .find(|agent| !id.is_empty() && agent.id.to_string().starts_with(id))
}

/// `/agents [list | ID | show ID | stop ID | kill ID | pause ID | resume ID]`.
pub async fn agents(chat: &mut Chat, words: &[&str]) -> Outcome {
    match words {
        [] => agents_picker(chat),
        ["list"] => super::work::agents(chat).await,
        [id] => controls(chat, id),
        ["show", id] => show(chat, id).await,
        [action @ ("stop" | "kill" | "pause" | "resume"), id] => control(chat, action, id).await,
        _ => text("Use: /agents [list | ID | show ID | stop ID | kill ID | pause ID | resume ID]"),
    }
}

fn agents_picker(chat: &Chat) -> Outcome {
    let agents = chat.kernel.agent_manager.list_agents(None);
    let mut items: Vec<Choice> = tree(&agents, |id| chat.kernel.spawn_parent(id), chat.thread)
        .into_iter()
        .map(|(prefix, agent)| {
            let task = chat
                .kernel
                .agent_manager
                .get_agent_task(agent.id)
                .unwrap_or_default();
            let mut detail = state(agent);
            if agent.id == chat.thread {
                detail.push_str(" · this conversation");
            }
            if !task.is_empty() {
                detail.push_str(&format!(" · {}", super::work::first_line(&task, 80)));
            }
            Choice {
                label: format!("{prefix}{} {}", short(agent.id), agent.name),
                detail,
                key: short(agent.id),
                run: ChoiceRun::Command(format!("/agents {}", short(agent.id))),
            }
        })
        .collect();
    for job in &chat.session.lock().background {
        items.push(Choice {
            label: format!("{} {}", if job.side { "btw" } else { "bg" }, job.id),
            detail: format!(
                "{} · {}",
                job.ended.clone().unwrap_or_else(|| "running".into()),
                super::work::first_line(&job.prompt, 80)
            ),
            key: String::new(),
            run: match job.thread {
                Some(thread) => ChoiceRun::Command(format!("/agents {}", short(thread))),
                None => ChoiceRun::Command("/agents list".into()),
            },
        });
    }
    if items.is_empty() {
        return text("No agents yet.");
    }
    client(
        Vec::new(),
        ClientEffect::Choose {
            title: "Agents (Enter for its controls)".into(),
            items,
        },
    )
}

/// The controls of one agent, as a picker.
fn controls(chat: &Chat, id: &str) -> Outcome {
    let Some(agent) = find(chat, id) else {
        return text(format!("No agent {id}. /agents lists them."));
    };
    let id = short(agent.id);
    let entry = |label: &str, detail: &str, line: String| Choice::command(label, detail, line);
    let mut items = vec![entry(
        "open",
        "its latest messages",
        format!("/agents show {id}"),
    )];
    if agent.id == chat.thread {
        items.push(entry("stop the turn", "this conversation", "/stop".into()));
    } else {
        items.extend([
            entry("pause", "hold its work", format!("/agents pause {id}")),
            entry("resume", "go on", format!("/agents resume {id}")),
            entry(
                "stop",
                "end it; its history is kept",
                format!("/agents stop {id}"),
            ),
            entry("kill", "end it at once", format!("/agents kill {id}")),
        ]);
    }
    client(
        Vec::new(),
        ClientEffect::Choose {
            title: format!("{id} {} ({})", agent.name, state(&agent)),
            items,
        },
    )
}

async fn show(chat: &Chat, id: &str) -> Outcome {
    let Some(agent) = find(chat, id) else {
        return text(format!("No agent {id}. /agents lists them."));
    };
    let history = crate::commands::recent_history(&chat.kernel, agent.id, 12).await;
    if history.is_empty() {
        return text(format!("{} has no messages yet.", short(agent.id)));
    }
    let mut shown = vec![format!(
        "{} {} ({})",
        short(agent.id),
        agent.name,
        state(&agent)
    )];
    for (role, content) in history {
        let mark = if role == "user" { "›" } else { "●" };
        shown.extend(
            content
                .lines()
                .enumerate()
                .map(|(index, line)| format!("{} {line}", if index == 0 { mark } else { " " })),
        );
    }
    lines(shown)
}

async fn control(chat: &Chat, action: &str, id: &str) -> Outcome {
    let Some(agent) = find(chat, id) else {
        return text(format!("No agent {id}. /agents lists them."));
    };
    if agent.id == chat.thread {
        return text("This is the conversation itself: Esc or /stop stops its turn.");
    }
    let result = match action {
        "stop" => chat.kernel.stop_agent(agent.id).await,
        "kill" => chat.kernel.kill_agent(agent.id).await,
        "pause" => chat.kernel.pause_agent(agent.id).await,
        _ => chat.kernel.resume_agent(agent.id).await,
    };
    match result {
        Ok(now) => text(format!(
            "{} {}: {}",
            short(agent.id),
            agent.name,
            format!("{now:?}").to_lowercase()
        )),
        Err(error) => text(format!("/agents {action}: {error}")),
    }
}

/// The running background commands of this conversation's sandbox, for
/// the panels above the input (`chat.process_dock`).
pub async fn process_panel(chat: &Chat) -> Vec<StyledLine> {
    use kernel::sandbox::SandboxManager as _;
    if !chat.session.settings().process_dock {
        return Vec::new();
    }
    let manager = &chat.kernel.sandbox_manager;
    let Some(sandbox) = manager.get_sandbox_for_agent(chat.thread) else {
        return Vec::new();
    };
    let Ok(listing) = manager
        .list_processes(sandbox, &serde_json::json!({}))
        .await
    else {
        return Vec::new();
    };
    dock(&listing, chrono::Utc::now())
}

/// Panel lines of the running processes in a `process_list` reply.
pub fn dock(listing: &serde_json::Value, now: chrono::DateTime<chrono::Utc>) -> Vec<StyledLine> {
    listing["processes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|process| process["status"] == "running")
        .map(|process| {
            let command = std::iter::once(process["command"].as_str().unwrap_or(""))
                .chain(
                    process["args"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|arg| arg.as_str()),
                )
                .collect::<Vec<_>>()
                .join(" ");
            let age = process["started_at"]
                .as_str()
                .and_then(|started| chrono::DateTime::parse_from_rfc3339(started).ok())
                .map(|started| {
                    let seconds = (now - started.with_timezone(&chrono::Utc))
                        .num_seconds()
                        .max(0);
                    if seconds < 60 {
                        format!("{seconds}s")
                    } else {
                        format!("{}m", seconds / 60)
                    }
                })
                .unwrap_or_default();
            StyledLine::new()
                .push(LOOK.process, Tone::Accent)
                .push(
                    format!("{} ", process["process_id"].as_str().unwrap_or("?")),
                    Tone::Dim,
                )
                .push(super::work::first_line(&command, 120), Tone::Plain)
                .push(format!("  running {age} · /ps kill ID"), Tone::Dim)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kernel::AgentState;

    fn agent(name: &str, seconds: i64) -> AgentInfo {
        AgentInfo {
            id: AgentId::new_v4(),
            name: name.into(),
            state: AgentState::Running,
            priority: Default::default(),
            session_id: None,
            created_at: chrono::DateTime::from_timestamp(seconds, 0).unwrap(),
        }
    }

    #[test]
    fn agents_draw_as_a_tree_with_this_conversation_first() {
        let (other, main, child_a, child_b, grandchild) = (
            agent("other", 0),
            agent("main", 1),
            agent("a", 2),
            agent("b", 3),
            agent("g", 4),
        );
        let parents = [
            (child_a.id, main.id),
            (child_b.id, main.id),
            (grandchild.id, child_a.id),
        ];
        let all = vec![
            other.clone(),
            child_b.clone(),
            grandchild.clone(),
            main.clone(),
            child_a.clone(),
        ];
        let drawn: Vec<(String, String)> = tree(
            &all,
            |id| {
                parents
                    .iter()
                    .find(|(child, _)| *child == id)
                    .map(|(_, parent)| *parent)
            },
            main.id,
        )
        .into_iter()
        .map(|(prefix, agent)| (prefix, agent.name.clone()))
        .collect();
        let expect = |prefix: &str, name: &str| (prefix.to_string(), name.to_string());
        assert_eq!(
            drawn,
            vec![
                expect("", "main"),
                expect("├ ", "a"),
                expect("│ └ ", "g"),
                expect("└ ", "b"),
                expect("", "other"),
            ]
        );
    }

    #[test]
    fn the_dock_shows_running_commands_only_and_inert() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-09T10:01:30Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let listing = serde_json::json!({"processes": [
            {"process_id": "p1", "command": "npm", "args": ["run", "dev"], "status": "running",
             "started_at": "2026-12-09T10:00:00Z"},
            {"process_id": "p2", "command": "make", "args": [], "status": "exited",
             "started_at": "2026-12-09T10:00:00Z"},
            {"process_id": "p3", "command": "sh", "args": ["-c", "x\u{1b}[2J"], "status": "running",
             "started_at": "2026-12-09T10:01:20Z"},
        ]});
        let shown: Vec<String> = dock(&listing, now).iter().map(StyledLine::text).collect();
        assert_eq!(shown.len(), 2, "{shown:?}");
        assert!(shown[0].contains("p1 npm run dev  running 1m"), "{shown:?}");
        assert!(shown[1].contains("running 10s"), "{shown:?}");
        assert!(!shown.concat().contains('\u{1b}'));
    }
}
