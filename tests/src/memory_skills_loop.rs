//! Memory that fills itself, session search and self-written skills, end to
//! end through the kernel's `send_message` path.
//!
//! The agent's model and the review model are in-process scripts; nothing
//! here calls a real model.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kernel::config::BudgetConfig;
use kernel::connector::{LlmResponse, StandardMessage};
use kernel::context::memory_store::{UNVERIFIED_BLOCK_CLOSE, UNVERIFIED_BLOCK_OPEN};
use kernel::context::review::REVIEW_INSTRUCTION;
use kernel::context::{
    FactCategory, MemoryConfig, MemoryListFilter, MemoryScope, MemorySource, MemoryTrust,
    NewMemory, SqliteContextManager, MEMORY_SNAPSHOT_HEADER,
};
use kernel::skills::{SkillConfig, SkillScope, SkillSource, SkillStore, SkillTrust};
use kernel::{AgentId, AgentKernelImpl, IsolationLevel};
use serde_json::json;

use crate::skills::{text, tool_call, ScriptedAdapter, Seen};

const TENANT: &str = "default";

struct Rig {
    kernel: Arc<AgentKernelImpl>,
    main: Arc<Mutex<VecDeque<LlmResponse>>>,
    seen: Seen,
    review: Arc<Mutex<VecDeque<LlmResponse>>>,
    review_seen: Seen,
    workspace: std::path::PathBuf,
}

fn rig(memory: MemoryConfig, skills: SkillConfig) -> Rig {
    let context = Arc::new(SqliteContextManager::in_memory().unwrap());
    let budgets = BudgetConfig {
        tpm: 0,
        agent_tokens_per_min: 0,
        ..Default::default()
    };
    let kernel = Arc::new(
        AgentKernelImpl::with_context_manager(context, &budgets, false, &[]).expect("kernel"),
    );
    kernel.context_manager.set_memory_config(memory);
    kernel.context_manager.set_skill_config(skills);
    let main = Arc::new(Mutex::new(VecDeque::new()));
    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    let review = Arc::new(Mutex::new(VecDeque::new()));
    let review_seen: Seen = Arc::new(Mutex::new(Vec::new()));
    kernel
        .register_provider(Arc::new(ScriptedAdapter {
            id: "main".into(),
            script: Arc::clone(&main),
            seen: Arc::clone(&seen),
        }))
        .unwrap();
    // The review goes to the auxiliary (smaller) model when one is set.
    kernel
        .register_provider(Arc::new(ScriptedAdapter {
            id: "aux".into(),
            script: Arc::clone(&review),
            seen: Arc::clone(&review_seen),
        }))
        .unwrap();
    kernel.set_auxiliary_provider(Some("aux".into()));
    kernel.enable_background_review();
    Rig {
        kernel,
        main,
        seen,
        review,
        review_seen,
        workspace: crate::core_tools::temp_workspace("memory-skills"),
    }
}

impl Rig {
    async fn agent(&self, name: &str, project: &str) -> AgentId {
        let mut config = crate::core_tools::agent_config(
            name,
            "full-access",
            &self.workspace,
            IsolationLevel::Trusted,
        );
        config.llm_provider = "main".into();
        let agent = self.kernel.create_agent_full(config).await.unwrap().id;
        self.kernel
            .context_manager
            .set_memory_project(agent, Some(project))
            .unwrap();
        // As the conversation hub does for every user thread.
        self.kernel.enable_review_for(agent);
        agent
    }

    fn queue(&self, responses: Vec<LlmResponse>) {
        self.main.lock().unwrap().extend(responses);
    }

    fn queue_review(&self, reply: serde_json::Value) {
        self.review
            .lock()
            .unwrap()
            .push_back(text(&reply.to_string()));
    }

    async fn reviews_done(&self) {
        assert!(
            self.kernel
                .wait_for_background_reviews(Duration::from_secs(10))
                .await,
            "the background review finished"
        );
    }

    fn requests(&self) -> Vec<Vec<StandardMessage>> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .map(|(messages, _)| messages.clone())
            .collect()
    }

    fn last_prompt(&self) -> String {
        self.requests()
            .last()
            .unwrap()
            .iter()
            .map(|message| message.content.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn tool_result(&self, id: &str) -> String {
        self.requests()
            .iter()
            .rev()
            .flatten()
            .find(|message| message.tool_call_id.as_deref() == Some(id))
            .unwrap_or_else(|| panic!("no result for {id}"))
            .content
            .clone()
    }
}

fn memory_every(turns: u32) -> MemoryConfig {
    MemoryConfig {
        review_interval_turns: turns,
        ..MemoryConfig::default()
    }
}

/// Every second user turn a background review writes unverified entries
/// with provenance: what the user prefers goes to the profile (every
/// project), project facts to the project. A later session of the same
/// project starts with both in its memory snapshot, profile first, inside
/// the unverified markers; a session of another project sees only the
/// profile.
#[tokio::test]
async fn the_review_fills_profile_and_project_memory_that_a_later_session_recalls() {
    let rig = rig(memory_every(2), SkillConfig::default());
    let first = rig.agent("first", "/work/shop").await;
    rig.queue(vec![text("Noted."), text("Understood.")]);
    rig.queue_review(json!({
        "memories": [
            {"about": "user", "kind": "preference", "content": "The user wants answers in British English."},
            {"about": "project", "kind": "fact", "content": "The shop's tests run with make check."},
            {"about": "project", "kind": "fact", "content": "The shop's tests run with make check."}
        ],
        "skill": null
    }));
    rig.kernel
        .send_message(first, "From now on, always answer in British English.")
        .await
        .unwrap();
    assert_eq!(
        rig.kernel.background_reviews_running(),
        0,
        "no review after one turn"
    );
    rig.kernel
        .send_message(first, "Tests here run with make check.")
        .await
        .unwrap();
    rig.reviews_done().await;

    // One review request, to the auxiliary model, with the transcript as data.
    let reviews = rig.review_seen.lock().unwrap().clone();
    assert_eq!(reviews.len(), 1);
    assert_eq!(reviews[0].0[0].content, REVIEW_INSTRUCTION);
    let asked = &reviews[0].0[1].content;
    assert!(
        asked.starts_with("memory: wanted\nskill: not wanted"),
        "{asked}"
    );
    assert!(asked.contains("[user] From now on, always answer in British English."));
    assert!(reviews[0].1.is_empty(), "the review offers no tools");

    let conversation = rig
        .kernel
        .context_manager
        .latest_execution_history(first)
        .unwrap()
        .unwrap()
        .0;
    let entries = rig
        .kernel
        .context_manager
        .list_memory(first, &MemoryListFilter::default())
        .unwrap();
    assert_eq!(entries.len(), 2, "the duplicate was dropped: {entries:?}");
    for entry in &entries {
        assert_eq!(entry.trust, MemoryTrust::Untrusted);
        assert_eq!(entry.source, MemorySource::AgentInference);
        assert_eq!(entry.confidence, 60);
        assert_eq!(entry.source_agent, Some(first));
        assert_eq!(entry.source_session.as_deref(), Some(conversation.as_str()));
    }
    let profile = entries
        .iter()
        .find(|e| e.scope == MemoryScope::Global)
        .unwrap();
    assert_eq!(profile.category, FactCategory::Preference);
    assert!(entries
        .iter()
        .any(|e| e.scope == MemoryScope::Project("/work/shop".into())));
    // Charged and logged like the agent's own requests.
    let (tokens, _) = rig.kernel.context_manager.get_total_usage();
    assert!(tokens > 0);

    // A later session in the same project.
    let second = rig.agent("second", "/work/shop").await;
    rig.kernel
        .send_message(second, "Which spelling do I use?")
        .await
        .unwrap();
    let prompt = rig.last_prompt();
    let header = prompt.find(MEMORY_SNAPSHOT_HEADER).expect("snapshot");
    let open = prompt.find(UNVERIFIED_BLOCK_OPEN).unwrap();
    let close = prompt.find(UNVERIFIED_BLOCK_CLOSE).unwrap();
    let british = prompt.find("British English").unwrap();
    let make = prompt.find("make check").unwrap();
    assert!(
        header < open && open < british && british < make && make < close,
        "{prompt}"
    );
    assert!(prompt.contains("[preference | profile |"));
    assert!(prompt.contains("[fact | project |"));

    // Another project: the profile follows the user, the project fact does not.
    let other = rig.agent("other", "/work/blog").await;
    rig.kernel.send_message(other, "hello").await.unwrap();
    let prompt = rig.last_prompt();
    assert!(prompt.contains("British English"));
    assert!(!prompt.contains("make check"));
}

/// The memory snapshot and the skill index enter a conversation once. Later
/// turns add nothing to the system part of the prompt, so its size stays
/// the same and a provider's prompt cache keeps matching.
#[tokio::test]
async fn memory_and_skills_add_a_fixed_block_once_and_keep_the_prefix_stable() {
    let rig = rig(memory_every(0), SkillConfig::default());
    let started = std::time::Instant::now();
    let (installed, _) = rig.kernel.maintain_skills().unwrap();
    let first_start = started.elapsed();
    let started = std::time::Instant::now();
    assert_eq!(rig.kernel.maintain_skills().unwrap().0, 0);
    let later_start = started.elapsed();
    assert_eq!(installed, kernel::skills::starter::STARTER_SKILLS.len());
    eprintln!("start-up skill maintenance: first run {first_start:?} ({installed} installed), later runs {later_start:?}");
    let agent = rig.agent("measure", "/work/app").await;
    for index in 0..10 {
        rig.kernel
            .context_manager
            .remember(
                agent,
                NewMemory::from_agent(
                    format!("Project fact number {index}: the service listens on port 80{index}."),
                    FactCategory::Fact,
                    MemoryScope::Project("/work/app".into()),
                    None,
                    None,
                    None,
                ),
            )
            .await
            .unwrap();
    }
    let started = std::time::Instant::now();
    for turn in 0..5 {
        rig.kernel
            .send_message(agent, &format!("question {turn} about the service port"))
            .await
            .unwrap();
    }
    let elapsed = started.elapsed();
    let requests = rig.requests();
    let total: Vec<usize> = requests
        .iter()
        .map(|messages| messages.iter().map(|message| message.content.len()).sum())
        .collect();
    let system: Vec<Vec<String>> = requests
        .iter()
        .map(|messages| {
            messages
                .iter()
                .filter(|message| message.role == "system")
                .map(|message| message.content.clone())
                .collect()
        })
        .collect();
    let bytes: Vec<usize> = system
        .iter()
        .map(|blocks| blocks.iter().map(String::len).sum())
        .collect();
    let memory_bytes = system[0]
        .iter()
        .find(|block| block.starts_with(MEMORY_SNAPSHOT_HEADER))
        .map_or(0, String::len);
    let skill_bytes = system[0]
        .iter()
        .find(|block| block.starts_with(kernel::skills::SKILL_BLOCK_HEADER))
        .map_or(0, String::len);
    eprintln!(
        "prompt overhead: system bytes per request {bytes:?}; total bytes {total:?}; memory block {memory_bytes} B (~{} tokens), skill index {skill_bytes} B (~{} tokens); 5 turns took {elapsed:?}",
        memory_bytes.div_ceil(4),
        skill_bytes.div_ceil(4)
    );
    assert!(memory_bytes > 0 && skill_bytes > 0);
    assert!(memory_bytes <= 1024 * 4, "within prompt_token_budget");
    assert!(
        skill_bytes <= SkillConfig::default().prompt_token_budget as usize * 4 + 64,
        "within the skill budget"
    );
    for window in system.windows(2) {
        assert_eq!(
            window[0], window[1],
            "the system part never changes between turns"
        );
    }
    // Each request extends the previous one: nothing earlier is rewritten.
    for window in requests.windows(2) {
        assert_eq!(window[0][..], window[1][..window[0].len()]);
    }
    // Bodies are not in the prompt; every starter skill is listed.
    for (name, _) in kernel::skills::starter::STARTER_SKILLS {
        assert!(
            system[0]
                .iter()
                .any(|block| block.contains(&format!("- {name}:"))),
            "{name}"
        );
    }
}

/// After tool-heavy turns the review writes a skill for the user: enabled
/// on probation in the global scope, untrusted, declaring only tools the
/// run used. Another agent of the same user can load it, and loading it
/// restricts that turn to the declared tools. A failing run that loaded it
/// patches it in place. A draft that names the project is refused.
#[tokio::test]
async fn the_review_writes_a_probation_skill_that_restricts_and_is_patched_in_place() {
    let skills = SkillConfig {
        review_tool_calls: 2,
        ..SkillConfig::default()
    };
    let rig = rig(memory_every(0), skills);
    let author = rig.agent("author", "/work/svc").await;
    rig.queue(vec![
        tool_call(
            "w-1",
            "write_file",
            json!({"path": "a.toml", "content": "port = 1\n"}),
        ),
        tool_call(
            "w-2",
            "write_file",
            json!({"path": "b.toml", "content": "port = 2\n"}),
        ),
        text("Both written."),
    ]);
    let body = "1. Read the format the project already uses for config files.\n2. Write the file with every key set to its documented default.\n\nPitfalls:\n- Never leave a key empty: parsers treat empty and missing differently.";
    rig.queue_review(json!({
        "memories": [],
        "skill": {
            "action": "create",
            "name": "scaffold-config-file",
            "description": "Create a config file with documented defaults.",
            "tools": ["write_file", "delete_file"],
            "body": body
        }
    }));
    rig.kernel
        .send_message(author, "write the two configs")
        .await
        .unwrap();
    rig.reviews_done().await;
    let store = SkillStore::from_store(rig.kernel.context_manager.clone());
    let record = store
        .get(TENANT, Some(&SkillScope::Global), "scaffold-config-file")
        .unwrap();
    assert!(record.enabled && record.on_probation() && record.self_written());
    assert_eq!(record.trust, SkillTrust::Untrusted);
    assert_eq!(record.source, SkillSource::AgentAuthored);
    assert_eq!(record.signer.label(), "unsigned");
    assert_eq!(
        record.effective_tools(),
        ["write_file"],
        "only what the run used"
    );
    assert!(
        store
            .export_archive(TENANT, None, "scaffold-config-file")
            .is_err(),
        "sharing still needs a signature"
    );
    assert!(rig.review_seen.lock().unwrap()[0].0[1]
        .content
        .contains("skill: wanted"));

    // Another agent of the same user: usable, and the turn is restricted.
    let user = rig.agent("user", "/work/other").await;
    rig.queue(vec![
        tool_call("s-1", "skill", json!({"name": "scaffold-config-file"})),
        tool_call(
            "s-2",
            "write_file",
            json!({"path": "c.toml", "content": "port = 3\n"}),
        ),
        tool_call(
            "s-3",
            "create_file",
            json!({"path": "d.toml", "content": "x"}),
        ),
        text("done"),
    ]);
    rig.kernel
        .send_message(user, "scaffold a config")
        .await
        .unwrap();
    // That turn was tool-heavy too; its review gets no reply worth applying.
    rig.reviews_done().await;
    assert!(rig.tool_result("s-1").contains("\"restricts_turn\":true"));
    assert!(rig.workspace.join("c.toml").exists());
    assert!(rig.tool_result("s-3").contains("not declared by the skill"));
    assert!(!rig.workspace.join("d.toml").exists());
    let used = store.get(TENANT, None, "scaffold-config-file").unwrap();
    assert_eq!(used.use_count, 1);

    // A failing run that loaded the skill patches it in place.
    rig.queue(vec![
        tool_call("f-1", "skill", json!({"name": "scaffold-config-file"})),
        tool_call("f-2", "read_file", json!({"path": "missing.toml"})),
        text("It failed."),
    ]);
    rig.queue_review(json!({
        "memories": [],
        "skill": {
            "action": "patch",
            "name": "scaffold-config-file",
            "old": "1. Read the format the project already uses for config files.",
            "new": "1. Find an existing config file first; when there is none, ask which format to use."
        }
    }));
    rig.kernel.send_message(user, "again").await.unwrap();
    rig.reviews_done().await;
    let patched = store.get(TENANT, None, "scaffold-config-file").unwrap();
    assert_eq!(patched.version.to_string(), "1.0.1");
    assert!(patched.on_probation());
    let bundle = store.bundle(TENANT, &patched).unwrap();
    assert!(bundle.body.contains("when there is none, ask which format"));
    assert_eq!(
        patched
            .provenance
            .as_ref()
            .unwrap()
            .previous_version
            .as_ref()
            .map(ToString::to_string),
        Some("1.0.0".into())
    );

    // A draft that names the project is refused; nothing is stored.
    rig.queue(vec![
        tool_call(
            "p-1",
            "write_file",
            json!({"path": "e.toml", "content": "x"}),
        ),
        tool_call(
            "p-2",
            "write_file",
            json!({"path": "f.toml", "content": "y"}),
        ),
        text("ok"),
    ]);
    let workspace_name = rig
        .workspace
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_string();
    rig.queue_review(json!({
        "memories": [],
        "skill": {
            "action": "create",
            "name": "write-project-configs",
            "description": "Write configs.",
            "body": format!("1. Open {workspace_name} and write e.toml.")
        }
    }));
    rig.kernel.send_message(author, "two more").await.unwrap();
    rig.reviews_done().await;
    assert!(store.get(TENANT, None, "write-project-configs").is_err());
}

/// `session_search` is offered once the user has an earlier conversation,
/// finds it by words, reads it, and never reaches another tenant's.
#[tokio::test]
async fn session_search_finds_and_reads_earlier_conversations_of_the_tenant_only() {
    let rig = rig(memory_every(0), SkillConfig::default());
    let first = rig.agent("first", "/work/app").await;
    rig.queue(vec![text("Rotating keys every Friday is noted.")]);
    rig.kernel
        .send_message(first, "The deploy key rotates every Friday afternoon.")
        .await
        .unwrap();
    assert!(
        !rig.seen.lock().unwrap()[0]
            .1
            .contains(&"session_search".to_string()),
        "nothing to search in the first conversation"
    );
    let outsider_tenant = rig.kernel.create_tenant("elsewhere").await.unwrap();
    let mut config = crate::core_tools::agent_config(
        "outsider",
        "full-access",
        &rig.workspace,
        IsolationLevel::Trusted,
    );
    config.llm_provider = "main".into();
    let outsider = rig
        .kernel
        .create_agent_for_tenant(&outsider_tenant, config)
        .await
        .unwrap()
        .id;
    rig.queue(vec![text("A secret plan about rotating moons.")]);
    rig.kernel
        .send_message(outsider, "rotating moons secret plan")
        .await
        .unwrap();

    let second = rig.agent("second", "/work/app").await;
    rig.queue(vec![
        tool_call(
            "q-1",
            "session_search",
            json!({"query": "when does the deploy key rotate?"}),
        ),
        tool_call("q-2", "session_search", json!({"query": "rotating moons"})),
        text("Fridays."),
    ]);
    rig.kernel
        .send_message(second, "when do keys rotate?")
        .await
        .unwrap();
    assert!(rig
        .seen
        .lock()
        .unwrap()
        .last()
        .unwrap()
        .1
        .contains(&"session_search".to_string()));
    let found: serde_json::Value = serde_json::from_str(&rig.tool_result("q-1")).unwrap();
    let results = found["results"].as_array().unwrap();
    assert_eq!(results.len(), 1, "{found}");
    assert!(results[0]["excerpt"]
        .as_str()
        .unwrap()
        .contains("**deploy**"));
    assert_eq!(found["trust"], "untrusted_context_content");
    let other: serde_json::Value = serde_json::from_str(&rig.tool_result("q-2")).unwrap();
    assert!(
        other["results"]
            .as_array()
            .unwrap()
            .iter()
            .all(|hit| !hit["excerpt"].as_str().unwrap().contains("moons")),
        "another tenant's conversation is never a result: {other}"
    );

    let conversation = results[0]["conversation"].as_str().unwrap().to_string();
    rig.queue(vec![
        tool_call(
            "r-1",
            "session_search",
            json!({"conversation": conversation}),
        ),
        text("ok"),
    ]);
    rig.kernel.send_message(second, "read it").await.unwrap();
    let read: serde_json::Value = serde_json::from_str(&rig.tool_result("r-1")).unwrap();
    let messages = read["messages"].as_array().unwrap();
    assert_eq!(messages[0]["role"], "user");
    assert!(messages[0]["text"]
        .as_str()
        .unwrap()
        .contains("every Friday"));
}
