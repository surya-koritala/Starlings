//! `starlings kanban` and `/kanban`: the user's side of the task board the
//! `kanban_*` tools work on. Both act as the local operator on the default
//! tenant's board.

use kernel::context::{
    BoardChange, BoardFilter, BoardTask, NewBoardTask, SqliteContextManager, BOARD_STATUSES,
    DEFAULT_TENANT,
};
use kernel::drivers::board::BoardSettings;

/// `starlings kanban` usage.
pub const USAGE: &str = "\
starlings kanban — the task board you and the agents share.

USAGE:
  starlings kanban [list] [--status S] [--assignee NAME] [--all] [--json]
  starlings kanban show <ID> [--json]
  starlings kanban create <TITLE> [--body TEXT] [--assignee NAME] [--priority N]
                          [--parent ID]... [--triage]
  starlings kanban move <ID> <STATUS>      triage|todo|ready|running|blocked|review|done|archived
  starlings kanban comment <ID> <TEXT>
  starlings kanban done <ID> [SUMMARY]
  starlings kanban assign <ID> [NAME]      no NAME: anyone
  starlings kanban block <ID> <REASON> | unblock <ID> | link <PARENT> <CHILD>

A task waits in `todo` until the tasks it depends on are done. Agents use the
kanban_* tools on the same board (docs/KANBAN.md). In a session: /kanban.";

/// `/kanban` usage.
pub const SLASH_USAGE: &str =
    "/kanban [list|show ID|create TITLE|move ID STATUS|comment ID TEXT|done ID]";

const ACTOR: &str = "user";
const T: &str = DEFAULT_TENANT;

/// Split a command line into words; single or double quotes keep spaces.
pub fn words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut started = false;
    for character in line.chars() {
        match quote {
            Some(open) if character == open => quote = None,
            Some(_) => current.push(character),
            None if character == '"' || character == '\'' => {
                quote = Some(character);
                started = true;
            }
            None if character.is_whitespace() => {
                if started || !current.is_empty() {
                    words.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            None => current.push(character),
        }
    }
    if started || !current.is_empty() {
        words.push(current);
    }
    words
}

fn line(task: &BoardTask, cutoff: &str) -> String {
    format!(
        "  {:<11} {:<9} {:>3}  {:<12} {}{}",
        task.id,
        task.status,
        task.priority,
        task.assignee.as_deref().unwrap_or("-"),
        task.title,
        if task.is_stale(cutoff) {
            "  (stale: no heartbeat)"
        } else {
            ""
        }
    )
}

fn show(store: &SqliteContextManager, task: &BoardTask, cutoff: &str) -> Result<String, String> {
    let (parents, children) = store.board_links(T, &task.id)?;
    let mut lines = vec![
        format!("{}  {}", task.id, task.title),
        format!(
            "  status    {}{}",
            task.status,
            if task.is_stale(cutoff) {
                " (stale: no heartbeat)"
            } else {
                ""
            }
        ),
        format!(
            "  assignee  {}   priority {}   by {} on {}",
            task.assignee.as_deref().unwrap_or("-"),
            task.priority,
            task.created_by,
            task.created_at
        ),
    ];
    let mut field = |name: &str, value: &Option<String>| {
        if let Some(value) = value {
            lines.push(format!("  {name:<9} {value}"));
        }
    };
    field("claimed", &task.claimed_by);
    field("heartbeat", &task.last_heartbeat_at);
    field("note", &task.heartbeat_note);
    field("blocked", &task.block_kind);
    field("reason", &task.block_reason);
    field("reviewer", &task.reviewer);
    field("result", &task.result);
    field("metadata", &task.metadata);
    if !parents.is_empty() {
        lines.push(format!("  waits for {}", parents.join(", ")));
    }
    if !children.is_empty() {
        lines.push(format!("  blocks    {}", children.join(", ")));
    }
    if !task.body.is_empty() {
        lines.push(String::new());
        lines.extend(task.body.lines().map(|line| format!("  {line}")));
    }
    let events = store.board_events(T, &task.id, None)?;
    if !events.is_empty() {
        lines.push(String::new());
    }
    for event in events {
        lines.push(format!(
            "  {} {} {}{}",
            event.created_at,
            event.actor,
            if event.kind == "comment" {
                "said".to_string()
            } else {
                event.kind
            },
            if event.body.is_empty() {
                String::new()
            } else {
                format!(": {}", event.body)
            }
        ));
    }
    for attachment in store.board_attachments(T, &task.id)? {
        lines.push(format!(
            "  file {} ({} bytes) {}",
            attachment.filename, attachment.size, attachment.stored_path
        ));
    }
    Ok(lines.join("\n"))
}

/// Take `--name VALUE` out of `words`; every occurrence.
fn option(words: &mut Vec<String>, name: &str) -> Result<Vec<String>, String> {
    let mut values = Vec::new();
    while let Some(index) = words.iter().position(|word| word == name) {
        if index + 1 >= words.len() {
            return Err(format!("{name} needs a value"));
        }
        values.push(words.remove(index + 1));
        words.remove(index);
    }
    Ok(values)
}

fn switch(words: &mut Vec<String>, name: &str) -> bool {
    let before = words.len();
    words.retain(|word| word != name);
    words.len() != before
}

/// Run one board command as the user and return what to print.
pub fn execute(
    store: &SqliteContextManager,
    settings: &BoardSettings,
    arguments: &[String],
) -> Result<String, String> {
    let mut words = arguments.to_vec();
    let json = switch(&mut words, "--json");
    let cutoff = settings.stale_cutoff();
    let verb = if words.is_empty() {
        "list".to_string()
    } else {
        words.remove(0)
    };
    let changed = |task: BoardTask| format!("{} is now {}.", task.id, task.status);
    match verb.as_str() {
        "list" | "ls" => {
            let filter = BoardFilter {
                status: option(&mut words, "--status")?.pop(),
                assignee: option(&mut words, "--assignee")?.pop(),
                include_archived: switch(&mut words, "--all"),
                limit: 0,
            };
            if let Some(status) = &filter.status {
                if !BOARD_STATUSES.contains(&status.as_str()) {
                    return Err(format!("status is one of {}", BOARD_STATUSES.join(", ")));
                }
            }
            if !words.is_empty() {
                return Err(format!("unexpected '{}'", words[0]));
            }
            if settings.stale_action == kernel::drivers::board::StaleAction::Requeue {
                store.board_requeue_stale(T, &cutoff)?;
            }
            let tasks = store.board_list(T, &filter)?;
            if json {
                return serde_json::to_string(&tasks).map_err(|error| error.to_string());
            }
            if tasks.is_empty() {
                return Ok("No tasks. Add one: starlings kanban create \"title\"".into());
            }
            let mut lines = Vec::new();
            for status in BOARD_STATUSES {
                lines.extend(
                    tasks
                        .iter()
                        .filter(|task| task.status == status)
                        .map(|task| line(task, &cutoff)),
                );
            }
            Ok(lines.join("\n"))
        }
        "show" => match words.as_slice() {
            [id] => {
                let task = store.board_task(T, id)?;
                if json {
                    return serde_json::to_string(&task).map_err(|error| error.to_string());
                }
                show(store, &task, &cutoff)
            }
            _ => Err("use: kanban show ID".into()),
        },
        "create" | "add" => {
            let body = option(&mut words, "--body")?.pop().unwrap_or_default();
            let assignee = option(&mut words, "--assignee")?.pop();
            let priority = match option(&mut words, "--priority")?.pop() {
                Some(value) => value
                    .parse()
                    .map_err(|_| "--priority needs a whole number".to_string())?,
                None => 0,
            };
            let parents = option(&mut words, "--parent")?;
            let triage = switch(&mut words, "--triage");
            if words.is_empty() {
                return Err("use: kanban create TITLE [--body TEXT] [--assignee NAME]".into());
            }
            let task = store.board_create(&NewBoardTask {
                tenant_id: T.into(),
                title: words.join(" "),
                body,
                assignee,
                priority,
                parents,
                triage,
                created_by: ACTOR.into(),
                idempotency_key: None,
            })?;
            if json {
                return serde_json::to_string(&task).map_err(|error| error.to_string());
            }
            Ok(format!("Created {} ({}).", task.id, task.status))
        }
        "move" => match words.as_slice() {
            [id, status] => store
                .board_change(
                    T,
                    id,
                    &BoardChange::Move {
                        status: status.clone(),
                    },
                    ACTOR,
                )
                .map(changed),
            _ => Err(format!(
                "use: kanban move ID STATUS ({})",
                BOARD_STATUSES.join("|")
            )),
        },
        "comment" => match words.as_slice() {
            [id, text @ ..] if !text.is_empty() => {
                store.board_comment(T, id, ACTOR, &text.join(" "))?;
                Ok(format!("Commented on {id}."))
            }
            _ => Err("use: kanban comment ID TEXT".into()),
        },
        "done" | "complete" => match words.as_slice() {
            [id, summary @ ..] => store
                .board_change(
                    T,
                    id,
                    &BoardChange::Complete {
                        summary: if summary.is_empty() {
                            "Marked done by the user.".into()
                        } else {
                            summary.join(" ")
                        },
                        metadata: None,
                    },
                    ACTOR,
                )
                .map(changed),
            _ => Err("use: kanban done ID [SUMMARY]".into()),
        },
        "assign" => match words.as_slice() {
            [id, name @ ..] if name.len() <= 1 => {
                let task = store.board_change(
                    T,
                    id,
                    &BoardChange::Assign {
                        assignee: name.first().cloned(),
                    },
                    ACTOR,
                )?;
                Ok(format!(
                    "{} is for {}.",
                    task.id,
                    task.assignee.as_deref().unwrap_or("anyone")
                ))
            }
            _ => Err("use: kanban assign ID [NAME]".into()),
        },
        "block" => match words.as_slice() {
            [id, reason @ ..] if !reason.is_empty() => store
                .board_change(
                    T,
                    id,
                    &BoardChange::Block {
                        kind: "needs_input".into(),
                        reason: reason.join(" "),
                    },
                    ACTOR,
                )
                .map(changed),
            _ => Err("use: kanban block ID REASON".into()),
        },
        "unblock" => match words.as_slice() {
            [id] => store
                .board_change(T, id, &BoardChange::Unblock, ACTOR)
                .map(changed),
            _ => Err("use: kanban unblock ID".into()),
        },
        "link" => match words.as_slice() {
            [parent, child] => store
                .board_link(T, parent, child, ACTOR)
                .map(|task| format!("{} waits for {parent} ({}).", task.id, task.status)),
            _ => Err("use: kanban link PARENT CHILD".into()),
        },
        other => Err(format!("unknown command '{other}'")),
    }
}

/// `starlings kanban …`.
pub async fn run(args: &[String]) -> i32 {
    if matches!(
        args.first().map(String::as_str),
        Some("-h" | "--help" | "help")
    ) {
        println!("{USAGE}");
        return 0;
    }
    if let Some(Err(path)) = kernel::config::explicit_config_path() {
        eprintln!(
            "starlings: {} must be an absolute path, not {}",
            kernel::config::CONFIG_PATH_ENV,
            path.display()
        );
        return 1;
    }
    let config = match kernel::config::Config::try_load() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("starlings: failed to load configuration: {error}");
            return 1;
        }
    };
    let kernel = match kernel::AgentKernelImpl::from_config(&config) {
        Ok(kernel) => kernel,
        Err(error) if error.to_string().contains("already owned") => {
            eprintln!("starlings: the database is in use by another Starlings process; use /kanban in that session, or stop it");
            return 1;
        }
        Err(error) => {
            eprintln!("starlings: cannot open the database: {error}");
            return 1;
        }
    };
    match execute(&kernel.context_manager, &config.kanban, args) {
        Ok(text) => {
            println!("{text}");
            0
        }
        Err(error) => {
            eprintln!("starlings kanban: {error}\n\n{USAGE}");
            2
        }
    }
}

/// `/kanban …` in a session.
pub async fn slash(kernel: &kernel::AgentKernelImpl, argument: &str) -> String {
    let settings = kernel.resource_broker.drivers().settings();
    match execute(&kernel.context_manager, &settings.board, &words(argument)) {
        Ok(text) => text,
        Err(error) => format!("{error}\nUse: {SLASH_USAGE}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_keep_quoted_text_together() {
        assert_eq!(
            words("create \"fix the build\" --body 'a b'  x"),
            ["create", "fix the build", "--body", "a b", "x"]
        );
        assert_eq!(words("comment t_1 \"\""), ["comment", "t_1", ""]);
        assert!(words("  ").is_empty());
    }

    #[test]
    fn the_user_works_the_board_from_the_command_line() {
        let directory = tempfile::tempdir().unwrap();
        let store = SqliteContextManager::new(&directory.path().join("board.db")).unwrap();
        let settings = BoardSettings::default();
        let run = |line: &str| execute(&store, &settings, &words(line));
        assert!(run("").unwrap().starts_with("No tasks"));
        let created = run("create \"Write the report\" --assignee writer --priority 2").unwrap();
        let id = created.split_whitespace().nth(1).unwrap().to_string();
        assert!(created.ends_with("(ready)."), "{created}");
        let child = run(&format!("create Publish --parent {id} --json")).unwrap();
        let child: serde_json::Value = serde_json::from_str(&child).unwrap();
        assert_eq!(child["status"], "todo");
        let list = run("list").unwrap();
        assert!(list.contains("Write the report") && list.contains("writer"));
        assert_eq!(
            run("list --status done").unwrap(),
            "No tasks. Add one: starlings kanban create \"title\""
        );
        assert!(run("list --status nope").is_err());
        run(&format!("comment {id} looks good so far")).unwrap();
        assert!(run(&format!("move {id} running"))
            .unwrap()
            .ends_with("running."));
        let shown = run(&format!("show {id}")).unwrap();
        assert!(shown.contains("user said: looks good so far"), "{shown}");
        assert!(shown.contains("blocks"));
        run(&format!("done {id} shipped it")).unwrap();
        let child_id = child["id"].as_str().unwrap();
        assert!(run(&format!("show {child_id}"))
            .unwrap()
            .contains("status    ready"));
        assert!(run(&format!("move {id} nowhere")).is_err());
        assert!(run("show t_missing").unwrap_err().contains("no task"));
        assert!(run("frobnicate").is_err());
    }
}
