//! The flock: lead research and skill, followers, evidence and scoring,
//! against a real in-memory kernel and a scripted model.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use harness::docs::CheckStatus;
use harness::flock::{Flock, FlockConfig, FlockEvent, FlockReport, FlockTask, ScoreRules};
use harness::port::ToolOutcome;
use harness::KernelPort;
use kernel::context::{FactCategory, MemoryListFilter, MemoryScope, MemorySource};
use kernel::skills::{ProbationState, SkillRecord, SkillScope, SkillStore, SkillTrust};
use serde_json::{json, Value};

use crate::common::{
    json_reply, main_config, register_as, verifier_commands_run, Call, Recorder, Reply, Rig,
};

const FLOCK: &str = "flock:greetings";
const SKILL: &str = "write-greeting";

struct Behaviour {
    content: Mutex<String>,
    tools: Mutex<Vec<&'static str>>,
    extra: Mutex<Option<(&'static str, Value)>>,
    deviate: AtomicBool,
    delay: Duration,
    /// The lead's done-checks.
    checks: Mutex<Value>,
    /// The follower's `answer` and `sources`, when it answers a question.
    answer: Mutex<Option<Value>>,
    /// The lead's done-checks when it is asked to repair its skill.
    repaired: Mutex<Option<Value>>,
    /// When set, only followers whose task names one of these deviate, and
    /// they pass; the others follow the skill and fail.
    deviating: Mutex<Vec<&'static str>>,
    /// When set, the skill cites only the entries whose line holds this.
    cites: Mutex<Option<&'static str>>,
    /// Followers write with `apply_patch`, its operations sent as JSON text.
    patch_as_text: AtomicBool,
}

impl Behaviour {
    fn new(delay: Duration) -> Arc<Self> {
        Arc::new(Self {
            content: Mutex::new("hello there".into()),
            tools: Mutex::new(vec!["write_file"]),
            extra: Mutex::new(None),
            deviate: AtomicBool::new(false),
            delay,
            checks: Mutex::new(json!([{
                "id": "greeting", "kind": "file_contains", "path": "greeting.txt", "pattern": "hello",
                "why": "the guide puts every greeting in greeting.txt"
            }])),
            answer: Mutex::new(None),
            repaired: Mutex::new(None),
            deviating: Mutex::new(Vec::new()),
            cites: Mutex::new(None),
            patch_as_text: AtomicBool::new(false),
        })
    }
}

/// Uuids at the start of `- <uuid> ...` lines (knowledge-base entries).
fn entry_ids(prompt: &str) -> Vec<String> {
    prompt
        .lines()
        .filter_map(|line| line.strip_prefix("- ")?.split_whitespace().next())
        .filter(|id| id.parse::<uuid::Uuid>().is_ok())
        .map(str::to_string)
        .collect()
}

/// Ids of `- run <id>: ...` lines (runs to learn from).
fn run_ids(prompt: &str) -> Vec<String> {
    prompt
        .lines()
        .filter_map(|line| line.strip_prefix("- run ")?.split(':').next())
        .map(str::to_string)
        .collect()
}

fn skill_reply(behaviour: &Behaviour, call: &Call, checks: Value) -> Reply {
    let sources: Vec<String> = match *behaviour.cites.lock().unwrap() {
        Some(text) => call
            .prompt
            .lines()
            .filter(|line| line.contains(text))
            .flat_map(entry_ids)
            .collect(),
        None => entry_ids(&call.prompt),
    };
    json_reply(json!({
        "skill": SKILL,
        "description": "Write a greeting note into greeting.txt",
        "steps": ["Read guide.md", "Write greeting.txt and start it with hello"],
        "pitfalls": ["Write nothing else"],
        "tools": *behaviour.tools.lock().unwrap(),
        "done_checks": checks,
        "sources": sources,
    }))
}

fn script(behaviour: Arc<Behaviour>) -> impl Fn(&Call) -> Reply + Send + Sync + 'static {
    move |call| match (call.phase.as_str(), call.round()) {
        ("flock-research", 0) => Reply::Tool("read_file", json!({"path": "guide.md"})),
        ("flock-research", 1) => {
            Reply::Tool("write_file", json!({"path": "lead.txt", "content": "x"}))
        }
        ("flock-research", _) => {
            let mut findings = vec![
                json!({"kind": "finding", "summary": "Greetings go in greeting.txt and start with hello.", "source": "guide.md"}),
                json!({"kind": "document", "summary": "The guide fixes the greeting format.", "source": "./guide.md"}),
                json!({"kind": "finding", "summary": "A claim with no source.", "source": "elsewhere.md"}),
            ];
            if let Some(run) = run_ids(&call.prompt).first() {
                findings.push(json!({"kind": "finding", "summary": "The last runs wrote the wrong text.", "source": run}));
            }
            json_reply(json!({ "findings": findings }))
        }
        ("flock-skill", _) => {
            skill_reply(&behaviour, call, behaviour.checks.lock().unwrap().clone())
        }
        ("repair", _) if behaviour.repaired.lock().unwrap().is_some() => {
            let checks = behaviour.repaired.lock().unwrap().clone().unwrap();
            skill_reply(&behaviour, call, checks)
        }
        ("flock-follow", 0) => {
            let deviating = behaviour.deviating.lock().unwrap().clone();
            let content = if deviating.is_empty()
                || deviating.iter().any(|name| call.prompt.contains(name))
            {
                behaviour.content.lock().unwrap().clone()
            } else {
                "goodbye".to_string()
            };
            let write = if behaviour.patch_as_text.load(Ordering::SeqCst) {
                let operations =
                    json!([{"op": "create", "path": "greeting.txt", "content": content}]);
                Reply::Tool(
                    "apply_patch",
                    json!({"path": ".", "operations": operations.to_string()}),
                )
            } else {
                Reply::Tool(
                    "write_file",
                    json!({"path": "greeting.txt", "content": content}),
                )
            };
            Reply::After(behaviour.delay, Box::new(write))
        }
        ("flock-follow", 1) if behaviour.extra.lock().unwrap().is_some() => {
            let (tool, arguments) = behaviour.extra.lock().unwrap().clone().unwrap();
            Reply::Tool(tool, arguments)
        }
        ("flock-follow", _) => {
            let mut reply = json!({
                "status": "done", "summary": "wrote the greeting",
                "deviations": if behaviour.deviate.load(Ordering::SeqCst)
                    || behaviour
                        .deviating
                        .lock()
                        .unwrap()
                        .iter()
                        .any(|name| call.prompt.contains(name))
                {
                    json!([{"step": "1", "what": "skipped the guide", "why": "it was known"}])
                } else {
                    json!([])
                },
                "files_touched": ["greeting.txt"],
            });
            if let Some(Value::Object(answer)) = behaviour.answer.lock().unwrap().clone() {
                reply.as_object_mut().unwrap().extend(answer);
            }
            json_reply(reply)
        }
        _ => Reply::Text("ok".into()),
    }
}

struct Setup {
    rig: Rig,
    lead: Arc<Recorder>,
    follower: Arc<Recorder>,
    behaviour: Arc<Behaviour>,
}

async fn setup(delay: Duration) -> Setup {
    setup_with(kernel::IsolationLevel::Filesystem, delay).await
}

async fn setup_with(isolation: kernel::IsolationLevel, delay: Duration) -> Setup {
    let behaviour = Behaviour::new(delay);
    let rig = Rig::with_isolation(isolation, script(behaviour.clone())).await;
    std::fs::write(
        rig.workspace.join("guide.md"),
        "Greetings live in greeting.txt and start with hello.\n",
    )
    .unwrap();
    let lead = register_as(
        &rig.kernel,
        "lead",
        "lead-model",
        false,
        script(behaviour.clone()),
    );
    let follower = register_as(
        &rig.kernel,
        "follower",
        "follower-model",
        false,
        script(behaviour.clone()),
    );
    Setup {
        rig,
        lead,
        follower,
        behaviour,
    }
}

fn config(required_passes: u32) -> FlockConfig {
    FlockConfig {
        lead_provider: Some("lead".into()),
        follower_provider: Some("follower".into()),
        required_passes,
        max_parallel: 2,
        ..FlockConfig::default()
    }
}

impl Setup {
    fn flock(&self, config: FlockConfig) -> Flock {
        Flock::new(self.rig.port.clone(), self.rig.agent, config)
    }

    async fn run(&self, config: FlockConfig, tasks: &[&str], hint: Option<&str>) -> FlockReport {
        self.flock(config)
            .run(
                tasks
                    .iter()
                    .map(|text| FlockTask {
                        text: text.to_string(),
                        family_hint: hint.map(str::to_string),
                    })
                    .collect(),
            )
            .await
            .unwrap()
    }

    fn skill(&self) -> SkillRecord {
        self.rig
            .port
            .flock_skill(self.rig.agent, FLOCK, SKILL)
            .unwrap()
            .expect("the flock's skill")
    }

    async fn agent_in(&self, project: Option<&str>) -> kernel::AgentId {
        let agent = self
            .rig
            .kernel
            .create_agent_full(main_config(self.rig.workspace.clone()))
            .await
            .unwrap()
            .id;
        self.rig
            .kernel
            .context_manager
            .set_memory_project(agent, project)
            .unwrap();
        agent
    }

    fn visible(&self, agent: kernel::AgentId) -> bool {
        SkillStore::from_store(self.rig.kernel.context_manager.clone())
            .visible_to_agent(agent)
            .unwrap()
            .iter()
            .any(|record| record.name == SKILL)
    }

    /// Sign a verification record of `agent`'s run of the current skill.
    fn signed(&self, agent: kernel::AgentId, digest: Option<&str>) -> Vec<u8> {
        let skill = self.skill();
        let record = kernel::receipt::VerificationRecord {
            schema_version: 0,
            record_id: String::new(),
            agent_id: String::new(),
            conversation: "c".into(),
            plan_version: 1,
            plan_digest: digest.unwrap_or(&skill.digest).to_string(),
            done_digest: skill.done_checks_digest(),
            verdict: "verified".into(),
            repair_rounds: 0,
            checks: vec![kernel::receipt::VerificationCheck {
                id: "greeting".into(),
                kind: "file_contains".into(),
                status: "passed".into(),
                manual: false,
                reason: "seen".into(),
                evidence: vec![],
            }],
            verifier_agent_id: None,
            verifier_provider_id: None,
            verifier_model_id: None,
            verifier_receipt_ids: vec![],
            files_changed: vec![],
            run_receipt_id: None,
            run_receipt_hash: None,
            created_at: String::new(),
        };
        self.rig
            .kernel
            .sign_verification_record(agent, record)
            .unwrap()
            .bytes
    }
}

fn events(report: &FlockReport) -> Vec<String> {
    report
        .events
        .iter()
        .map(|event| match event {
            FlockEvent::FamilyOpened { family } => format!("opened {family}"),
            FlockEvent::SkillWritten { version, .. } => format!("written {version}"),
            FlockEvent::Promoted { version, .. } => format!("promoted {version}"),
            FlockEvent::Refined { from, .. } => format!("refined {from}"),
            FlockEvent::Retired { version, .. } => format!("retired {version}"),
            FlockEvent::LeadFailed { error, .. } => format!("lead failed: {error}"),
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_lead_researches_read_only_and_writes_sourced_knowledge_and_a_probation_skill() {
    let setup = setup(Duration::ZERO).await;
    let report = setup
        .run(
            config(5),
            &["Write a greeting note for alice"],
            Some("greetings"),
        )
        .await;
    assert_eq!(
        events(&report),
        ["opened greetings", "written 1.0.0"],
        "{report:?}"
    );
    match &report.events[1] {
        FlockEvent::SkillWritten {
            findings,
            unsourced,
            cites,
            ..
        } => assert_eq!((*findings, *unsourced, *cites), (2, 1, 2)),
        other => panic!("{other:?}"),
    }

    // Research is read-only, enforced by the gate's run mode.
    assert!(!setup.rig.workspace.join("lead.txt").exists());
    let research = setup.lead.transcripts_for("flock-research");
    assert!(
        research
            .last()
            .unwrap()
            .contains("only read-only tools run in research mode"),
        "{research:?}"
    );
    assert_eq!(setup.follower.count("flock-research"), 0);
    assert_eq!(setup.lead.count("flock-skill"), 1);

    // Every knowledge-base entry carries its source and date.
    let entries = setup
        .rig
        .kernel
        .context_manager
        .list_memory(
            setup.rig.agent,
            &MemoryListFilter {
                scopes: Some(vec![MemoryScope::Project(FLOCK.into())]),
                ..MemoryListFilter::default()
            },
        )
        .unwrap();
    let findings: Vec<_> = entries
        .iter()
        .filter(|entry| entry.category != FactCategory::RunResult)
        .collect();
    assert_eq!(findings.len(), 2);
    for entry in &findings {
        match &entry.source {
            MemorySource::File { path, digest } => {
                assert_eq!(path, "guide.md");
                assert!(digest.starts_with("sha256:"));
            }
            other => panic!("{other:?}"),
        }
        assert!(entry.source_session.is_some());
        assert!(!entry.content.contains("no source"));
    }
    assert!(findings
        .iter()
        .any(|entry| entry.category == FactCategory::Document));
    let run = &report.runs[0];
    let result = entries
        .iter()
        .find(|entry| entry.category == FactCategory::RunResult)
        .expect("a run result");
    assert_eq!(result.source, MemorySource::Run { id: run.id.clone() });

    // The skill: on probation, disabled, untrusted, in the flock's scope,
    // with its done-checks and the entries it came from.
    let skill = setup.skill();
    let probation = skill.probation.clone().unwrap();
    assert_eq!(probation.state, ProbationState::Probation);
    assert_eq!((probation.passes, probation.runs), (1, 1));
    assert!(!skill.enabled);
    assert_eq!(skill.trust, SkillTrust::Untrusted);
    assert_eq!(skill.scope, SkillScope::Project(FLOCK.into()));
    assert_eq!(skill.version.to_string(), "1.0.0");
    assert!(skill.done_checks().contains_key("greeting"));
    assert_eq!(skill.effective_tools(), ["write_file"]);
    let provenance = skill.provenance.clone().unwrap();
    assert_eq!(provenance.family, "greetings");
    assert_eq!(provenance.kb_entries.len(), 2);
    assert!(provenance
        .kb_entries
        .iter()
        .all(|id| findings.iter().any(|entry| entry.id == *id)));

    // The lead's own model ran the task first, with the skill loaded.
    assert!(run.passed, "{run:?}");
    assert_eq!(run.provider.as_deref(), Some("lead"));
    let follow = setup.lead.transcripts_for("flock-follow");
    assert!(follow[0].contains("This run follows the skill `write-greeting`"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn followers_run_in_parallel_in_private_workspaces_and_the_verifier_runs_the_done_checks() {
    let setup = setup(Duration::from_millis(300)).await;
    let report = setup
        .run(
            FlockConfig {
                max_parallel: 3,
                ..config(5)
            },
            &[
                "Write a greeting note for alice",
                "Write a greeting note for bob",
                "Write a greeting note for carol",
            ],
            Some("greetings"),
        )
        .await;
    assert_eq!(report.runs.len(), 3);
    for run in &report.runs {
        assert!(run.passed, "{run:?}");
        assert_eq!(run.files_changed, ["greeting.txt"]);
        // The private workspace is gone; the change and the reply are kept.
        let patch = run
            .changes
            .as_ref()
            .and_then(|changes| changes.patch.as_ref());
        assert_eq!(patch.unwrap()["operations"][0]["path"], "greeting.txt");
        assert!(run.answer.contains("wrote the greeting"), "{}", run.answer);
        assert_eq!(run.checks.len(), 1);
        assert!(run.record_id.is_some());
        assert!(run.tools_used.contains(&"write_file".to_string()));
    }
    let providers: Vec<_> = report
        .runs
        .iter()
        .map(|run| run.provider.clone().unwrap())
        .collect();
    assert_eq!(providers.iter().filter(|p| *p == "lead").count(), 1);
    assert_eq!(providers.iter().filter(|p| *p == "follower").count(), 2);
    assert!(
        setup.follower.peak.load(Ordering::SeqCst) + setup.lead.peak.load(Ordering::SeqCst) >= 2,
        "the followers ran one at a time"
    );
    // Nothing reached the root workspace.
    assert!(!setup.rig.workspace.join("greeting.txt").exists());
    let probation = setup.skill().probation.unwrap();
    assert_eq!((probation.passes, probation.runs), (3, 3));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_probation_skill_is_enabled_in_its_own_flock_after_k_verified_passes() {
    let setup = setup(Duration::ZERO).await;
    let member = setup.agent_in(Some(FLOCK)).await;
    let outsider = setup.agent_in(Some("flock:other")).await;
    let report = setup
        .run(
            config(2),
            &[
                "Write a greeting note for alice",
                "Write a greeting note for bob",
                "Write a greeting note for carol",
            ],
            Some("greetings"),
        )
        .await;
    assert_eq!(
        events(&report),
        ["opened greetings", "written 1.0.0", "promoted 1.0.0"]
    );
    let skill = setup.skill();
    let probation = skill.probation.clone().unwrap();
    assert_eq!(probation.state, ProbationState::Promoted);
    assert_eq!(probation.passes, 2, "trials stop counting once promoted");
    assert!(skill.enabled);
    assert_eq!(skill.trust, SkillTrust::Untrusted);
    assert_eq!(report.runs.len(), 3);
    assert!(report.runs.iter().all(|run| run.passed));

    // Usable inside its own flock only; sharing still needs a person.
    assert!(setup.visible(member));
    assert!(!setup.visible(outsider));
    assert!(!setup.visible(setup.rig.agent));
    let store = SkillStore::from_store(setup.rig.kernel.context_manager.clone());
    assert!(store
        .export_archive(
            kernel::context::DEFAULT_TENANT,
            Some(&SkillScope::Project(FLOCK.into())),
            SKILL
        )
        .is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_probation_skill_is_not_used_by_other_flocks_and_trials_cannot_be_forged() {
    let setup = setup(Duration::ZERO).await;
    setup
        .run(
            config(5),
            &["Write a greeting note for alice"],
            Some("greetings"),
        )
        .await;
    let member = setup.agent_in(Some(FLOCK)).await;
    let outsider = setup.agent_in(Some("flock:other")).await;
    let loner = setup.agent_in(None).await;
    let kernel = &setup.rig.kernel;

    // Not listed or loadable for anyone, members included, while on probation.
    for agent in [member, outsider, loner, setup.rig.agent] {
        assert!(!setup.visible(agent));
    }
    // Only an agent of its own flock can have it loaded.
    assert!(kernel.pin_flock_skill(outsider, SKILL).is_err());
    assert!(kernel.pin_flock_skill(loner, SKILL).is_err());
    kernel.pin_flock_skill(member, SKILL).unwrap();

    // A trial counts only for the version and checks it names, once per
    // agent, and only for an agent of the flock.
    let error = kernel
        .record_flock_trial(
            member,
            FLOCK,
            SKILL,
            &setup.signed(member, Some("sha256:00")),
        )
        .unwrap_err()
        .to_string();
    assert!(error.contains("not of this version"), "{error}");
    let error = kernel
        .record_flock_trial(member, FLOCK, SKILL, &setup.signed(outsider, None))
        .unwrap_err()
        .to_string();
    assert!(error.contains("another agent"), "{error}");
    let error = kernel
        .record_flock_trial(outsider, FLOCK, SKILL, &setup.signed(outsider, None))
        .unwrap_err()
        .to_string();
    assert!(error.contains("does not work in this flock"), "{error}");
    let mut tampered = setup.signed(member, None);
    let at = tampered.len() / 2;
    tampered[at] ^= 1;
    assert!(kernel
        .record_flock_trial(member, FLOCK, SKILL, &tampered)
        .is_err());
    let counted = kernel
        .record_flock_trial(member, FLOCK, SKILL, &setup.signed(member, None))
        .unwrap();
    assert_eq!(counted.probation.unwrap().passes, 2);
    let error = kernel
        .record_flock_trial(member, FLOCK, SKILL, &setup.signed(member, None))
        .unwrap_err()
        .to_string();
    assert!(error.contains("already counted"), "{error}");

    // Another family's followers never get it: they run their own skill.
    let report = setup
        .run(
            config(5),
            &["Write a greeting note for dave"],
            Some("other"),
        )
        .await;
    assert_eq!(events(&report), ["opened other", "written 1.0.0"]);
    let other = setup
        .rig
        .port
        .flock_skill(setup.rig.agent, "flock:other", SKILL)
        .unwrap()
        .unwrap();
    assert_ne!(other.scope, setup.skill().scope);
    assert_eq!(report.runs[0].skill_digest, other.digest);
    assert_eq!(setup.skill().probation.unwrap().runs, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_policy_denial_blocks_promotion_and_a_skill_never_widens_the_gate() {
    let setup = setup(Duration::ZERO).await;
    // The skill declares `delete_file`; the follower uses it after writing.
    *setup.behaviour.tools.lock().unwrap() = vec!["write_file", "delete_file"];
    *setup.behaviour.extra.lock().unwrap() = Some(("delete_file", json!({"path": "guide.md"})));
    let report = setup
        .run(
            config(1),
            &["Write a greeting note for alice"],
            Some("greetings"),
        )
        .await;
    let run = &report.runs[0];
    assert!(run.passed, "the done-checks hold: {run:?}");
    assert_eq!(run.denials.len(), 1, "{run:?}");
    assert!(run.denials[0].starts_with("delete_file"));
    assert!(
        !run.denials[0].contains("not declared by the skill"),
        "declared, and still refused by the later stages: {}",
        run.denials[0]
    );
    assert!(setup.rig.workspace.join("guide.md").exists());
    let probation = setup.skill().probation.unwrap();
    assert_eq!((probation.passes, probation.denials), (1, 1));
    assert_eq!(
        probation.state,
        ProbationState::Probation,
        "one pass is enough, a denial is not allowed"
    );
    assert!(!events(&report)
        .iter()
        .any(|event| event.starts_with("promoted")));

    // A tool the skill does not declare is refused by the turn restriction.
    let setup = self::setup(Duration::ZERO).await;
    *setup.behaviour.extra.lock().unwrap() = Some((
        "edit_file",
        json!({"path": "greeting.txt", "old_string": "hello", "new_string": "bye"}),
    ));
    let report = setup
        .run(
            config(1),
            &["Write a greeting note for alice"],
            Some("greetings"),
        )
        .await;
    let run = &report.runs[0];
    assert!(run.passed, "{run:?}");
    assert!(
        run.denials
            .iter()
            .any(|denial| denial.contains("not declared by the skill")),
        "{run:?}"
    );
    assert_eq!(
        setup.skill().probation.unwrap().state,
        ProbationState::Probation
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failing_runs_refine_the_skill_and_refinement_that_does_not_recover_retires_it() {
    let setup = setup(Duration::ZERO).await;
    *setup.behaviour.content.lock().unwrap() = "goodbye".into();
    let rules = ScoreRules {
        min_runs: 2,
        max_refinements: 1,
        ..ScoreRules::default()
    };
    let report = setup
        .run(
            FlockConfig { rules, ..config(5) },
            &[
                "Write a greeting note for alice",
                "Write a greeting note for bob",
                "Write a greeting note for carol",
                "Write a greeting note for dave",
                "Write a greeting note for erin",
            ],
            Some("greetings"),
        )
        .await;
    assert_eq!(
        events(&report),
        [
            "opened greetings",
            "written 1.0.0",
            "refined 1.0.0",
            "written 2.0.0",
            "retired 2.0.0",
            "written 3.0.0",
        ],
        "{report:?}"
    );
    assert_eq!(report.runs.len(), 5);
    assert!(report.runs.iter().all(|run| !run.passed));

    // Version 2 was written from the failing runs of version 1, citing them.
    let first: Vec<String> = report
        .runs
        .iter()
        .filter(|run| run.version == "1.0.0")
        .map(|run| run.id.clone())
        .collect();
    assert_eq!(first.len(), 2);
    assert!(setup
        .lead
        .transcripts_for("flock-research")
        .iter()
        .any(|prompt| first.iter().all(|id| prompt.contains(id.as_str()))));
    let entries = setup
        .rig
        .kernel
        .context_manager
        .list_memory(
            setup.rig.agent,
            &MemoryListFilter {
                kinds: vec![FactCategory::Finding],
                scopes: Some(vec![MemoryScope::Project(FLOCK.into())]),
                ..MemoryListFilter::default()
            },
        )
        .unwrap();
    assert!(entries
        .iter()
        .any(|entry| matches!(&entry.source, MemorySource::Run { id } if first.contains(id))));

    // After the retirement the lead wrote version 3 from scratch.
    let skill = setup.skill();
    assert_eq!(skill.version.to_string(), "3.0.0");
    let provenance = skill.provenance.unwrap();
    assert!(provenance.runs.is_empty());
    assert_eq!(provenance.previous_version.unwrap().to_string(), "2.0.0");
    assert_eq!(skill.probation.unwrap().state, ProbationState::Probation);
    let families = setup.flock(config(5)).families().unwrap();
    assert_eq!(families[0].refinements, 0);
    let status = &report.families[0];
    assert_eq!(status.version.as_deref(), Some("3.0.0"));
    assert_eq!(status.state, Some(ProbationState::Probation));
    assert_eq!((status.score.runs, status.score.passes), (1, 0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_question_round_is_counted_once_in_the_runs_tokens() {
    let setup = setup(Duration::ZERO).await;
    *setup.behaviour.extra.lock().unwrap() =
        Some(("ask_user", json!({"question": "Which greeting?"})));
    let report = setup
        .run(
            config(5),
            &["Write a greeting note for alice"],
            Some("greetings"),
        )
        .await;
    let run = &report.runs[0];
    // write_file, ask_user (the turn pauses and is answered), the report:
    // three model calls of 10 tokens in one turn.
    assert!(run.tools_used.contains(&"ask_user".to_string()), "{run:?}");
    assert_eq!(run.tokens, 30, "{run:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_refinement_failing_runs_keep_the_first_version() {
    let setup = setup(Duration::ZERO).await;
    *setup.behaviour.content.lock().unwrap() = "goodbye".into();
    let rules = ScoreRules {
        min_runs: 2,
        max_refinements: 1,
        ..ScoreRules::default()
    };
    let report = setup
        .run(
            FlockConfig {
                rules,
                refine: false,
                ..config(5)
            },
            &[
                "Write a greeting note for alice",
                "Write a greeting note for bob",
                "Write a greeting note for carol",
                "Write a greeting note for dave",
            ],
            Some("greetings"),
        )
        .await;
    assert_eq!(events(&report), ["opened greetings", "written 1.0.0"]);
    assert_eq!(report.runs.len(), 4);
    assert!(report
        .runs
        .iter()
        .all(|run| !run.passed && run.version == "1.0.0"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn deviating_runs_that_pass_more_often_trigger_a_refinement() {
    let setup = setup(Duration::ZERO).await;
    // alice and carol adapt the skill and pass; bob follows it and fails.
    *setup.behaviour.deviating.lock().unwrap() = vec!["alice", "carol"];
    let report = setup
        .run(
            config(5),
            &[
                "Write a greeting note for alice",
                "Write a greeting note for bob",
                "Write a greeting note for carol",
            ],
            Some("greetings"),
        )
        .await;
    let passed: Vec<bool> = report.runs.iter().map(|run| run.passed).collect();
    assert_eq!(
        passed.iter().filter(|passed| **passed).count(),
        2,
        "{report:?}"
    );
    let reason = report
        .events
        .iter()
        .find_map(|event| match event {
            FlockEvent::Refined { reason, .. } => Some(reason.clone()),
            _ => None,
        })
        .expect("a refinement");
    assert!(reason.contains("deviated"), "{reason}");
    assert!(reason.contains("(0%)"), "{reason}");
    assert_eq!(setup.skill().version.to_string(), "2.0.0");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_skill_whose_runs_all_pass_is_kept_however_often_they_deviate() {
    let setup = setup(Duration::ZERO).await;
    // A follower that reports every adaptation as a deviation: no run
    // counts as having followed the skill, and every run passes.
    setup.behaviour.deviate.store(true, Ordering::SeqCst);
    let rules = ScoreRules {
        min_runs: 2,
        ..ScoreRules::default()
    };
    let report = setup
        .run(
            FlockConfig { rules, ..config(5) },
            &[
                "Write a greeting note for alice",
                "Write a greeting note for bob",
                "Write a greeting note for carol",
            ],
            Some("greetings"),
        )
        .await;
    assert!(report
        .runs
        .iter()
        .all(|run| run.passed && !run.deviations.is_empty()));
    assert_eq!(
        events(&report),
        ["opened greetings", "written 1.0.0"],
        "{report:?}"
    );
    assert_eq!(setup.skill().version.to_string(), "1.0.0");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tasks_are_routed_to_a_matching_family_or_open_a_new_one() {
    let setup = setup(Duration::ZERO).await;
    setup
        .run(
            config(5),
            &["Write a greeting note for alice"],
            Some("greetings"),
        )
        .await;
    let report = setup
        .run(
            config(5),
            &[
                "Write a greeting note for bob",
                "Compile the quarterly tax report",
            ],
            None,
        )
        .await;
    let (similar, other) = (&report.routes[0], &report.routes[1]);
    assert_eq!(similar.family, "greetings", "{similar:?}");
    assert!(!similar.opened);
    assert!(matches!(similar.via.as_str(), "skill" | "knowledge"));
    assert!(other.opened, "{other:?}");
    assert_eq!(other.family, "compile-the-quarterly-tax-report");
    assert_eq!(
        events(&report),
        ["opened compile-the-quarterly-tax-report", "written 1.0.0"]
    );
    // The known family's skill was followed without new research.
    assert_eq!(setup.lead.count("flock-skill"), 2);
    assert_eq!(setup.skill().probation.unwrap().runs, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_cannot_join_a_flock_or_pin_a_skill_with_its_own_tools() {
    let setup = setup(Duration::ZERO).await;
    setup
        .run(
            config(5),
            &["Write a greeting note for alice"],
            Some("greetings"),
        )
        .await;
    let agent = setup.agent_in(None).await;
    for (key, value) in [
        (kernel::context::MEMORY_PROJECT_KV_KEY, FLOCK),
        (kernel::skills::PINNED_SKILL_KV_KEY, SKILL),
    ] {
        let outcome = setup
            .rig
            .port
            .call_tool(agent, "kv_put", json!({"key": key, "value": value}))
            .await
            .unwrap();
        assert!(
            !matches!(outcome, ToolOutcome::Success(_)),
            "{key}: {outcome:?}"
        );
    }
    assert_eq!(
        setup
            .rig
            .kernel
            .context_manager
            .memory_project(agent)
            .unwrap(),
        None
    );
    assert!(setup
        .rig
        .kernel
        .record_flock_trial(agent, FLOCK, SKILL, &setup.signed(agent, None))
        .is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_done_check_on_one_tasks_file_is_sent_back_to_the_lead() {
    let setup = setup(Duration::ZERO).await;
    *setup.behaviour.checks.lock().unwrap() = json!([
        {"id": "made", "kind": "file_exists", "path": "notes/alice.txt"},
        {"id": "abs", "kind": "file_exists", "path": "/tmp/greeting.txt", "why": "always there"},
    ]);
    *setup.behaviour.repaired.lock().unwrap() = Some(json!([
        {"id": "greeting", "kind": "file_contains", "path": "greeting.txt", "pattern": "hello",
         "why": "the guide puts every greeting in greeting.txt"},
    ]));
    let report = setup
        .run(
            config(5),
            &["Write a greeting note for alice"],
            Some("greetings"),
        )
        .await;
    assert_eq!(
        events(&report),
        ["opened greetings", "written 1.0.0"],
        "{report:?}"
    );
    // The reason reaches the lead, which writes checks for the family.
    let repair = setup.lead.transcripts_for("repair");
    let asked = repair.last().expect("a repair request");
    assert!(
        asked.contains("done-check made checks notes/alice.txt"),
        "{asked}"
    );
    assert!(asked.contains("every task of the family"), "{asked}");
    let skill = setup.skill();
    assert_eq!(
        skill.done_checks().into_keys().collect::<Vec<_>>(),
        ["greeting"]
    );
    let body = setup
        .rig
        .port
        .kv_get(setup.rig.agent, "flock:skill-body:greetings")
        .unwrap()
        .unwrap();
    assert!(
        body.contains("greeting.txt (the guide puts every greeting in greeting.txt)"),
        "{body}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_check_passes_only_when_every_cited_path_holds_its_quote() {
    let setup = setup(Duration::ZERO).await;
    *setup.behaviour.checks.lock().unwrap() = json!([{"id": "cited", "kind": "answer_cites"}]);
    let mut seen = Vec::new();
    for sources in [
        json!([{"path": "guide.md", "quote": "start with hello"}]),
        json!(["./guide.md"]),
        // Two passages joined in one quote are each looked for.
        json!([{"path": "guide.md", "quote": "Greetings live in greeting.txt; start with hello"}]),
        json!([{"path": "guide.md", "quote": "start with goodbye"}]),
        json!(["missing.md"]),
        json!([]),
    ] {
        *setup.behaviour.answer.lock().unwrap() = Some(json!({
            "answer": "Greetings start with hello (guide.md).",
            "sources": sources,
        }));
        let report = setup
            .run(
                FlockConfig {
                    refine: false,
                    ..config(50)
                },
                &["What does a greeting start with?"],
                Some("greetings"),
            )
            .await;
        let run = report.runs.last().unwrap();
        assert_eq!(run.checks.len(), 1, "{run:?}");
        seen.push((run.checks[0].status, run.checks[0].evidence.clone()));
    }
    let statuses: Vec<CheckStatus> = seen.iter().map(|(status, _)| *status).collect();
    assert_eq!(
        statuses,
        [
            CheckStatus::Passed,
            CheckStatus::Passed,
            CheckStatus::Passed,
            CheckStatus::Failed,
            CheckStatus::Failed,
            CheckStatus::Failed
        ],
        "{seen:?}"
    );
    assert!(
        seen[3].1.contains("does not contain the cited value"),
        "{seen:?}"
    );
    assert!(seen[4].1.contains("missing.md does not exist"), "{seen:?}");
    assert!(seen[5].1.contains("cites no workspace path"), "{seen:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_given_as_an_object_keeps_the_reports_sources() {
    let setup = setup(Duration::ZERO).await;
    *setup.behaviour.checks.lock().unwrap() = json!([{"id": "cited", "kind": "answer_cites"}]);
    *setup.behaviour.answer.lock().unwrap() = Some(json!({
        "answer": {"greeting": "starts with hello", "file": "guide.md"},
        "sources": [{"path": "guide.md", "quote": "start with hello"}],
    }));
    let report = setup
        .run(
            FlockConfig {
                refine: false,
                ..config(50)
            },
            &["What does a greeting start with?"],
            Some("greetings"),
        )
        .await;
    let run = report.runs.last().unwrap();
    assert_eq!(run.checks[0].status, CheckStatus::Passed, "{run:?}");
    assert!(run.answer.contains("starts with hello"), "{run:?}");
    assert!(
        run.deviations
            .iter()
            .all(|deviation| !deviation.contains("could not be read")),
        "{run:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn command_checks_are_run_on_the_workspace_before_the_skill_is_accepted() {
    // The checks run in the verifier's process sandbox where this host has
    // one that makes a private workspace copy; elsewhere nothing can be
    // run, so nothing is refused.
    let commands = verifier_commands_run();
    let isolation = if cfg!(target_os = "linux") {
        kernel::IsolationLevel::Process
    } else {
        kernel::IsolationLevel::Filesystem
    };
    let setup = setup_with(isolation, Duration::ZERO).await;
    let fixed = json!({"id": "fixed", "kind": "command_succeeds", "command": "test",
                       "args": ["-f", "fixed.txt"], "fails_before": true});
    *setup.behaviour.checks.lock().unwrap() = json!([
        {"id": "tests", "kind": "tests_pass", "command": "no-such-test-runner", "args": ["-q"]},
        {"id": "added", "kind": "command_succeeds", "command": "test", "args": ["-f", "notes/alice.txt"]},
        fixed,
    ]);
    *setup.behaviour.repaired.lock().unwrap() = Some(json!([
        {"id": "guide", "kind": "command_succeeds", "command": "test", "args": ["-f", "guide.md"]},
        fixed,
    ]));
    let mut config = FlockConfig {
        refine: false,
        run_check_commands: true,
        ..config(50)
    };
    config.harness.verifier.allow_commands = true;
    let report = setup
        .run(
            config,
            &["Write a greeting note for alice"],
            Some("greetings"),
        )
        .await;
    assert_eq!(
        events(&report),
        ["opened greetings", "written 1.0.0"],
        "{report:?}"
    );
    // The lead is told how to find the project's own test command.
    let research = setup.lead.transcripts_for("flock-research");
    assert!(research[0].contains("pyproject.toml"), "{}", research[0]);
    let checks: Vec<String> = setup.skill().done_checks().into_keys().collect();
    if !commands {
        assert_eq!(checks, ["added", "fixed", "tests"]);
        return;
    }
    let repair = setup.lead.transcripts_for("repair");
    let asked = repair.last().expect("a repair request");
    assert!(asked.contains("done-check tests cannot run"), "{asked}");
    assert!(asked.contains("not installed"), "{asked}");
    assert!(
        asked.contains("done-check added fails on the task's workspace"),
        "{asked}"
    );
    assert!(!asked.contains("done-check fixed"), "{asked}");
    assert_eq!(checks, ["fixed", "guide"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_check_that_holds_on_one_tasks_workspace_only_is_not_accepted() {
    let setup = setup(Duration::ZERO).await;
    // The first task's project lists its additions in registry.txt.
    std::fs::write(setup.rig.workspace.join("registry.txt"), "alice\n").unwrap();
    *setup.behaviour.checks.lock().unwrap() = json!([
        {"id": "registry", "kind": "file_exists", "path": "registry.txt",
         "why": "every addition is listed in registry.txt"},
    ]);
    let first = setup
        .run(
            config(5),
            &["Write a greeting note for alice"],
            Some("greetings"),
        )
        .await;
    assert_eq!(events(&first), ["opened greetings", "written 1.0.0"]);
    assert!(first.runs[0].passed, "{first:?}");

    // The next task comes from another project, which has no registry.txt.
    std::fs::remove_file(setup.rig.workspace.join("registry.txt")).unwrap();
    std::fs::write(setup.rig.workspace.join("other.md"), "another project\n").unwrap();
    *setup.behaviour.checks.lock().unwrap() = json!([
        {"id": "greeting", "kind": "file_contains", "path": "greeting.txt", "pattern": "hello",
         "why": "the guide puts every greeting in greeting.txt"},
    ]);
    let second = setup
        .run(
            config(5),
            &["Write a greeting note for bob"],
            Some("greetings"),
        )
        .await;
    assert_eq!(
        events(&second),
        ["refined 1.0.0", "written 2.0.0"],
        "{second:?}"
    );
    // The lead learns why, and the followers run the version that holds.
    let research = setup.lead.transcripts_for("flock-research");
    let asked = research.last().unwrap();
    assert!(
        asked.contains("done-check registry fails here but held on the first task's workspace"),
        "{asked}"
    );
    assert_eq!(second.runs[0].version, "2.0.0");
    assert!(second.runs[0].passed, "{second:?}");
    assert_eq!(
        setup.skill().done_checks().into_keys().collect::<Vec<_>>(),
        ["greeting"]
    );

    // Once tried on two workspaces, the version is not tried again.
    std::fs::write(setup.rig.workspace.join("third.md"), "a third project\n").unwrap();
    let researched = setup.lead.count("flock-research");
    let third = setup
        .run(
            config(5),
            &["Write a greeting note for carol"],
            Some("greetings"),
        )
        .await;
    assert!(events(&third).is_empty(), "{third:?}");
    assert_eq!(setup.lead.count("flock-research"), researched);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn followers_are_not_given_again_the_memories_their_skill_cites() {
    let setup = setup(Duration::ZERO).await;
    // The skill cites the first finding only.
    *setup.behaviour.cites.lock().unwrap() = Some("start with hello");
    let report = setup
        .run(
            config(5),
            &[
                "Write a greeting note for alice",
                "Write a greeting note for bob",
            ],
            Some("greetings"),
        )
        .await;
    assert_eq!(report.runs.len(), 2);
    let cited = setup
        .skill()
        .provenance
        .expect("the skill's provenance")
        .kb_entries;
    assert_eq!(cited.len(), 1);
    let followers: Vec<String> = setup
        .lead
        .transcripts_for("flock-follow")
        .into_iter()
        .chain(setup.follower.transcripts_for("flock-follow"))
        .collect();
    assert!(!followers.is_empty());
    for transcript in followers {
        let memories: Vec<&str> = transcript
            .lines()
            .filter(|line| line.contains("| confidence "))
            .collect();
        // The entry the skill cites is not in the memory block (the
        // knowledge base's findings are read by the flock, not added to
        // every prompt, so the one it does not cite is not either).
        assert!(
            memories
                .iter()
                .all(|line| !line.contains("Greetings go in greeting.txt")),
            "{transcript}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_patch_whose_operations_come_as_json_text_is_applied() {
    let setup = setup(Duration::ZERO).await;
    *setup.behaviour.tools.lock().unwrap() = vec!["apply_patch"];
    setup.behaviour.patch_as_text.store(true, Ordering::SeqCst);
    let report = setup
        .run(
            config(5),
            &["Write a greeting note for alice"],
            Some("greetings"),
        )
        .await;
    let run = &report.runs[0];
    assert!(run.denials.is_empty(), "{run:?}");
    assert!(run.passed, "{run:?}");
    assert_eq!(run.files_changed, ["greeting.txt"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_lead_is_told_whether_the_workspace_is_a_git_repository() {
    // The lead runs no commands off Linux. Followers work in private copies,
    // whose commands run in this host's process sandbox wherever its backend
    // passes its self-test, so whether they are offered git depends on that,
    // not on the OS name.
    let linux = cfg!(target_os = "linux");
    let isolation = if linux {
        kernel::IsolationLevel::Process
    } else {
        kernel::IsolationLevel::Filesystem
    };
    let setup = setup_with(isolation, Duration::ZERO).await;
    // The first task of a family runs on the lead's model, the rest on the
    // followers'.
    let offers_git = |phase: &str| {
        setup
            .lead
            .tools_for(phase)
            .into_iter()
            .chain(setup.follower.tools_for(phase))
            .any(|offered| offered.iter().any(|tool| tool.starts_with("git_")))
    };
    setup
        .run(
            config(5),
            &["Write a greeting note for alice"],
            Some("greetings"),
        )
        .await;
    let research = setup.lead.transcripts_for("flock-research");
    assert!(
        research[0].contains("The workspace is not a git repository"),
        "{}",
        research[0]
    );
    let skill = setup.lead.transcripts_for("flock-skill");
    let listed = skill[0]
        .lines()
        .find(|line| line.starts_with("Tools that change state"))
        .unwrap();
    assert!(!listed.contains("git_commit"), "{listed}");
    // No git tool is offered to the lead or its followers there.
    assert!(!offers_git("flock-research") && !offers_git("flock-follow"));

    // In a repository the lead is told so, and the git tools are offered.
    std::fs::create_dir(setup.rig.workspace.join(".git")).unwrap();
    std::fs::write(
        setup.rig.workspace.join(".git/HEAD"),
        "ref: refs/heads/main\n",
    )
    .unwrap();
    assert!(setup.rig.port.workspace_is_git_repository(setup.rig.agent));
    setup
        .run(config(5), &["Write a short note for dave"], Some("notes"))
        .await;
    let research = setup.lead.transcripts_for("flock-research");
    assert!(
        research
            .last()
            .unwrap()
            .contains("The workspace is a git repository"),
        "{research:?}"
    );
    // Git is offered to followers exactly where their private copies run
    // commands.
    assert_eq!(offers_git("flock-follow"), verifier_commands_run());
}
