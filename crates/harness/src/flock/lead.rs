//! The lead: read-only research into the knowledge base, then the skill.

use std::collections::{BTreeMap, BTreeSet};

use kernel::context::{FactCategory, MemoryQuery, MemoryScope, MemorySource, NewMemory};
use kernel::skills::{
    render_skill_md, ProbationState, SkillCheck, SkillDeclaration, SkillManifest, SkillProvenance,
    SkillRecord,
};
use serde::Deserialize;

use super::evidence::{one_line, Evidence};
use super::route::{slug, Family};
use super::{Flock, FlockError};
use crate::docs::CheckStatus;
use crate::port::{ChildSpec, TurnOutcome, TurnShape};
use crate::prompts;
use crate::structured::parse_reply;
use crate::verify::{IndependentVerifier, Verifier, VerifyRequest};

/// What the lead is asked to do.
pub(super) struct LeadInput<'a> {
    pub family: &'a Family,
    pub task: &'a str,
    /// Failing and deviating runs to refine from (empty for a first skill).
    pub runs: &'a [Evidence],
    /// The family's current skill, when there is one.
    pub previous: Option<&'a SkillRecord>,
}

/// What the lead produced.
pub(super) struct LeadOutput {
    pub skill: SkillRecord,
    pub findings: usize,
    pub unsourced: usize,
}

#[derive(Deserialize)]
struct ResearchReply {
    #[serde(default)]
    findings: Vec<RawFinding>,
}

#[derive(Deserialize)]
struct RawFinding {
    #[serde(default)]
    kind: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    source: String,
}

#[derive(Deserialize)]
struct SkillReply {
    /// The skill's name. Not `name`: a top-level `name` makes the reply look
    /// like a plain-text tool call to the kernel's function-calling shim.
    #[serde(default)]
    skill: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    steps: Vec<String>,
    #[serde(default)]
    pitfalls: Vec<String>,
    #[serde(default)]
    tools: Vec<String>,
    #[serde(default)]
    done_checks: Vec<serde_json::Value>,
    #[serde(default)]
    sources: Vec<String>,
}

fn skill_body_key(family: &str) -> String {
    format!("flock:skill-body:{family}")
}

/// A file check must name a path that every task of the family has: never
/// an absolute path, and only with the reason every task has it.
fn family_path(id: &str, path: &str, explained: bool) -> Result<(), String> {
    let path = path.trim();
    if path.starts_with(['/', '\\', '~']) || path.get(1..2) == Some(":") {
        return Err(format!(
            "done-check {id} names the absolute path {path}: checks run in each follower's own copy of the workspace, so use a workspace-relative path that every task of the family has, or a `tests_pass` / `command_succeeds` check"
        ));
    }
    if !explained {
        return Err(format!(
            "done-check {id} checks {path}, a file of this one task, but a done-check must hold for every task of the family: prefer `tests_pass` or `command_succeeds` with the project's own test command (or `answer_cites` for questions), and keep a file check only for a path every task of the family has, with `why` saying why"
        ));
    }
    Ok(())
}

/// Whether a command check's outcome says its program is not where the
/// check ran.
fn program_missing(evidence: &str) -> bool {
    let evidence = evidence.to_ascii_lowercase();
    evidence.contains("execvp")
        || evidence.contains("command not found")
        || evidence.contains("exited with code 126")
        || evidence.contains("exited with code 127")
        || (evidence.contains("could not be run") && evidence.contains("no such file"))
}

fn render_runs(runs: &[Evidence]) -> String {
    if runs.is_empty() {
        return "_none_\n".into();
    }
    runs.iter()
        .map(|run| format!("- run {}: {}\n", run.id, run.summary()))
        .collect()
}

/// Where a cited source came from, according to what the lead really did.
fn source_of(cited: &str, turns: &[TurnOutcome], runs: &[Evidence]) -> Option<MemorySource> {
    let cited = cited.trim();
    if cited.is_empty() {
        return None;
    }
    if let Some(run) = runs.iter().find(|run| run.id == cited) {
        return Some(MemorySource::Run { id: run.id.clone() });
    }
    let wanted = cited.strip_prefix("./").unwrap_or(cited);
    turns
        .iter()
        .flat_map(|turn| &turn.tool_events)
        .filter(|event| event.denial.is_none())
        .find_map(|event| {
            let arguments: serde_json::Value = serde_json::from_str(&event.arguments).ok()?;
            if arguments.get("url").and_then(|url| url.as_str()) == Some(cited) {
                return Some(MemorySource::Web {
                    url: cited.to_string(),
                });
            }
            let path = arguments.get("path").and_then(|path| path.as_str())?;
            (path.strip_prefix("./").unwrap_or(path) == wanted).then(|| MemorySource::File {
                path: wanted.to_string(),
                digest: event.result_digest.clone(),
            })
        })
}

impl Flock {
    async fn family_knowledge(&self, family: &Family, task: &str) -> Result<String, FlockError> {
        let mut query = MemoryQuery::new(task);
        query.scopes = Some(vec![MemoryScope::Project(family.key())]);
        query.limit = 16;
        query.record_use = false;
        let hits = self.port.recall(self.root, query).await?;
        if hits.is_empty() {
            return Ok("_none_\n".into());
        }
        Ok(hits
            .iter()
            .map(|hit| {
                format!(
                    "- {} [{} | source {}] {}\n",
                    hit.fact.id,
                    hit.fact.category.label(),
                    hit.fact.source.label(),
                    one_line(&hit.fact.content, 500)
                )
            })
            .collect())
    }

    fn current_skill_text(&self, family: &Family, previous: Option<&SkillRecord>) -> String {
        let Some(skill) = previous else {
            return "_none yet_\n".into();
        };
        let body = self
            .port
            .kv_get(self.root, &skill_body_key(&family.name))
            .ok()
            .flatten()
            .unwrap_or_default();
        let state = skill
            .probation
            .as_ref()
            .map(|probation| match probation.state {
                ProbationState::Probation => format!(
                    "on probation, {} of {} verified passes",
                    probation.passes, probation.required_passes
                ),
                ProbationState::Promoted => "promoted".to_string(),
                ProbationState::Retired => {
                    format!("retired: {}", probation.reason.clone().unwrap_or_default())
                }
            })
            .unwrap_or_default();
        format!(
            "`{}` version {} ({state}): {}\nDeclared tools: {}\n\n{body}\n",
            skill.name,
            skill.version,
            skill.description,
            skill.effective_tools().join(", ")
        )
    }

    /// Research the family read-only, store the findings that carry a
    /// source, and write the next version of the family's skill.
    pub(super) async fn lead(&self, input: LeadInput<'_>) -> Result<LeadOutput, FlockError> {
        let family = input.family;
        let lead = self
            .port
            .spawn_child(
                self.root,
                ChildSpec {
                    name: format!("flock-lead-{}", family.name),
                    task: format!("research the task family {}", family.name),
                    read_only: true,
                    max_steps: self.config.harness.child_budget.max_steps,
                    max_tool_calls: self.config.harness.child_budget.max_tool_calls,
                    turn_deadline: self.config.harness.child_budget.wall_time,
                    provider: self.config.lead_provider.clone(),
                    ..ChildSpec::default()
                },
            )
            .await?;
        let result = self.lead_with(lead, &input).await;
        self.port.retire(lead).await;
        result
    }

    async fn lead_with(
        &self,
        lead: crate::AgentId,
        input: &LeadInput<'_>,
    ) -> Result<LeadOutput, FlockError> {
        let family = input.family;
        let key = family.key();
        self.port.set_memory_project(lead, Some(&key))?;
        let conversation = self.port.conversation_id(lead).await?;
        self.port.enter_research(lead, &conversation)?;

        let runs = render_runs(input.runs);
        let skill_text = self.current_skill_text(family, input.previous);
        let knowledge = self.family_knowledge(family, input.task).await?;
        let page = prompts::fill(
            prompts::FLOCK_RESEARCH,
            &[
                ("family", &family.name),
                ("task", input.task),
                ("kb", &knowledge),
                ("runs", &runs),
                ("skill", &skill_text),
            ],
        );
        let turns = self.drive(lead, &page).await?;
        let mut reply = parse_reply::<ResearchReply>(
            &turns.last().map(|t| t.content.clone()).unwrap_or_default(),
        );
        let mut all_turns = turns;
        if let Err(error) = &reply {
            let more = self
                .drive(lead, &prompts::repair(&error.to_string(), true))
                .await?;
            reply = parse_reply(&more.last().map(|t| t.content.clone()).unwrap_or_default());
            all_turns.extend(more);
        }
        let reply = reply.map_err(|error| FlockError::Model {
            what: "the lead's research",
            error: error.to_string(),
        })?;
        let (mut findings, mut unsourced) = (0, 0);
        for finding in reply.findings {
            let Some(source) = source_of(&finding.source, &all_turns, input.runs)
                .filter(|_| !finding.summary.trim().is_empty())
            else {
                unsourced += 1;
                continue;
            };
            let kind = if finding.kind.trim() == "document" {
                FactCategory::Document
            } else {
                FactCategory::Finding
            };
            let mut entry = NewMemory::unverified(
                one_line(&finding.summary, 2000),
                kind,
                MemoryScope::Project(key.clone()),
                source,
            );
            entry.source_session = Some(conversation.clone());
            self.port.remember(self.root, entry).await?;
            findings += 1;
        }

        let knowledge = self.family_knowledge(family, input.task).await?;
        let tools: Vec<String> = self
            .port
            .tool_names()
            .into_iter()
            .filter(|name| self.port.tool_is_read_only(name) == Some(false))
            .collect();
        let page = prompts::fill(
            prompts::FLOCK_SKILL,
            &[
                ("family", &family.name),
                ("task", input.task),
                ("kb", &knowledge),
                ("runs", &runs),
                ("skill", &skill_text),
                ("tools", &tools.join(", ")),
            ],
        );
        let mut message = page;
        let mut errors: Vec<String> = Vec::new();
        for _ in 0..2 {
            let outcome = self
                .waiter
                .retry(|| self.port.turn_shaped(lead, &message, TurnShape::no_tools()))
                .await?;
            let written = match parse_reply::<SkillReply>(&outcome.content) {
                Ok(reply) => self.write_skill(lead, input, reply, &tools).await,
                Err(error) => Err(FlockError::Model {
                    what: "the lead's skill",
                    error: error.to_string(),
                }),
            };
            match written {
                Ok(skill) => {
                    return Ok(LeadOutput {
                        skill,
                        findings,
                        unsourced,
                    })
                }
                Err(error) => {
                    let error = match error {
                        FlockError::Model { error, .. } => error,
                        other => other.to_string(),
                    };
                    message = prompts::repair(&error, true);
                    errors.push(error);
                }
            }
        }
        Err(FlockError::Model {
            what: "the lead's skill",
            error: errors.join("; after a repair request: "),
        })
    }

    async fn write_skill(
        &self,
        lead: crate::AgentId,
        input: &LeadInput<'_>,
        reply: SkillReply,
        tools: &[String],
    ) -> Result<SkillRecord, FlockError> {
        let family = input.family;
        let key = family.key();
        let invalid = |error: String| FlockError::Model {
            what: "the lead's skill",
            error,
        };
        let name = match input.previous {
            Some(previous) => previous.name.clone(),
            None if kernel::skills::validate_skill_name(&reply.skill).is_ok() => {
                reply.skill.clone()
            }
            None => slug(&family.name),
        };
        if reply.steps.iter().all(|step| step.trim().is_empty()) {
            return Err(invalid("the skill has no steps".into()));
        }
        let mut done_checks = BTreeMap::new();
        let mut reasons = BTreeMap::new();
        let mut failing_before = BTreeSet::new();
        for raw in reply.done_checks {
            let mut raw = raw;
            let fails_before = raw
                .as_object_mut()
                .and_then(|object| object.remove("fails_before"))
                .and_then(|value| value.as_bool())
                .unwrap_or(false);
            let mut take = |key: &str| {
                raw.as_object_mut()
                    .and_then(|object| object.remove(key))
                    .and_then(|value| value.as_str().map(str::to_string))
                    .filter(|value| !value.trim().is_empty())
            };
            let id = take("id").unwrap_or_else(|| format!("c{}", done_checks.len() + 1));
            let why = take("why");
            let check: SkillCheck = serde_json::from_value(raw)
                .map_err(|error| invalid(format!("done-check {id}: {error}")))?;
            if let Some(path) = check.path.as_deref() {
                family_path(&id, path, why.is_some()).map_err(invalid)?;
            }
            if let Some(why) = why {
                reasons.insert(id.clone(), one_line(&why, 300));
            }
            if fails_before {
                failing_before.insert(id.clone());
            }
            done_checks.insert(id, check);
        }
        let refused = self
            .dry_run_checks(family, input.task, &done_checks, &failing_before)
            .await?;
        if !refused.is_empty() {
            return Err(invalid(refused.join("; ")));
        }
        let mut declared: Vec<String> = reply
            .tools
            .into_iter()
            .filter(|tool| tools.contains(tool))
            .collect();
        declared.sort();
        declared.dedup();
        let mut kb_entries = Vec::new();
        let mut cited = String::new();
        for source in &reply.sources {
            let Ok(id) = source.trim().parse::<uuid::Uuid>() else {
                continue;
            };
            if let Some(entry) = self.port.memory_entry(self.root, id)? {
                if entry.scope == MemoryScope::Project(key.clone()) && !kb_entries.contains(&id) {
                    kb_entries.push(id);
                    cited.push_str(&format!(
                        "- {id} ({}): {}\n",
                        entry.source.label(),
                        one_line(&entry.content, 160)
                    ));
                }
            }
        }
        let version = input
            .previous
            .map_or(1, |previous| previous.version.major + 1);
        let numbered: String = reply
            .steps
            .iter()
            .filter(|step| !step.trim().is_empty())
            .enumerate()
            .map(|(index, step)| format!("{}. {}\n", index + 1, one_line(step, 1000)))
            .collect();
        let mut body = format!("# {name}\n\n## Steps\n\n{numbered}");
        if !reply.pitfalls.is_empty() {
            body.push_str("\n## Pitfalls\n\n");
            for pitfall in &reply.pitfalls {
                body.push_str(&format!("- {}\n", one_line(pitfall, 1000)));
            }
        }
        body.push_str("\n## Done when\n\n");
        for (id, check) in &done_checks {
            let target = check
                .path
                .clone()
                .or_else(|| {
                    check
                        .command
                        .as_ref()
                        .map(|command| format!("{command} {}", check.args.join(" ")))
                })
                .unwrap_or_default();
            let why = reasons
                .get(id)
                .map(|why| format!(" ({why})"))
                .unwrap_or_default();
            body.push_str(&format!(
                "- {id}: {} {}{why}\n",
                check.kind.label(),
                target.trim()
            ));
        }
        if !cited.is_empty() {
            body.push_str(&format!("\n## Sources\n\n{cited}"));
        }
        let manifest = SkillManifest {
            name: name.clone(),
            description: if reply.description.trim().is_empty() {
                format!("Procedure for the task family {}", family.name)
            } else {
                one_line(&reply.description, 1000)
            },
            metadata: [
                ("version".to_string(), format!("{version}.0.0")),
                ("family".to_string(), family.name.clone()),
            ]
            .into(),
            starlings: Some(SkillDeclaration {
                tools: declared,
                done_checks,
                ..SkillDeclaration::default()
            }),
            ..SkillManifest::default()
        };
        let provenance = SkillProvenance {
            family: family.name.clone(),
            kb_entries,
            runs: input.runs.iter().map(|run| run.id.clone()).collect(),
            previous_version: input.previous.map(|previous| previous.version.clone()),
            previous_digest: input.previous.map(|previous| previous.digest.clone()),
        };
        let skill = self
            .port
            .write_flock_skill(
                lead,
                &render_skill_md(&manifest, &body),
                provenance,
                self.config.required_passes,
            )
            .map_err(|error| invalid(error.message))?;
        self.port
            .kv_put(self.root, &skill_body_key(&family.name), &body)?;
        Ok(skill)
    }

    /// Run each command done-check once on the task's workspace as it is,
    /// the way the verifier runs it after a follower: a follower that takes
    /// no turn is started on a private copy of the workspace, its run is
    /// approved by configuration for these checks alone, and its verifier
    /// runs them contained on a copy of that. The lead stays read-only.
    /// Returns why checks are refused: the program is not there, or the
    /// check fails there although the lead did not say that every task of
    /// the family starts with it failing. Nothing is refused when the flock
    /// may not run check commands.
    async fn dry_run_checks(
        &self,
        family: &Family,
        task: &str,
        checks: &BTreeMap<String, SkillCheck>,
        failing_before: &BTreeSet<String>,
    ) -> Result<Vec<String>, FlockError> {
        let mut done = super::follow::contract_of(checks.clone());
        done.checks.retain(|check| check.runs_command());
        if done.checks.is_empty()
            || !self.config.run_check_commands
            || !self.config.harness.verifier.allow_commands
        {
            return Ok(Vec::new());
        }
        let budget = self.config.harness.child_budget;
        let runner = self
            .port
            .spawn_child(
                self.root,
                ChildSpec {
                    name: format!(
                        "flock-checks-{}-{}",
                        family.name,
                        &uuid::Uuid::new_v4().simple().to_string()[..8]
                    ),
                    task: format!("run the draft done-checks of the family {}", family.name),
                    read_only: false,
                    max_steps: budget.max_steps,
                    max_tool_calls: budget.max_tool_calls,
                    turn_deadline: budget.wall_time,
                    tools: Some(Vec::new()),
                    private_workspace: true,
                    provider: self.config.lead_provider.clone(),
                },
            )
            .await?;
        let run = self.verify_checks(runner, task, &done).await;
        self.port.retire(runner).await;
        let run = run?;
        Ok(run
            .results
            .iter()
            .filter_map(|result| {
                let id = &result.id;
                let evidence = one_line(&result.evidence, 300);
                if program_missing(&result.evidence) {
                    return Some(format!(
                        "done-check {id} cannot run where the verifier runs it ({evidence}): its program is not installed there. Use the command this project runs its own tests with, as its files define it"
                    ));
                }
                match result.status {
                    CheckStatus::Failed if !failing_before.contains(id) => Some(format!(
                        "done-check {id} fails on the task's workspace before any work ({evidence}). A check must run on every task of the family, so it cannot name what one task adds; if every task of the family starts with it failing (the family fixes failing tests), keep it and add \"fails_before\": true"
                    )),
                    CheckStatus::NotVerified if result.evidence.contains("does not say what to run") => {
                        Some(format!("done-check {id} names no command to run"))
                    }
                    _ => None,
                }
            })
            .collect())
    }

    /// Approve `runner`'s run for `done` alone and have its verifier run it.
    async fn verify_checks(
        &self,
        runner: crate::AgentId,
        task: &str,
        done: &crate::docs::DoneContract,
    ) -> Result<crate::verify::VerificationRun, FlockError> {
        let conversation = self.port.conversation_id(runner).await?;
        let digest = crate::digest(
            serde_json::to_string(&done.checks)
                .unwrap_or_default()
                .as_bytes(),
        );
        self.port.enter_research(runner, &conversation)?;
        self.port.record_plan(runner, &conversation, 1, &digest)?;
        self.port.approve_plan(runner, &conversation, 1, &digest)?;
        let request = VerifyRequest {
            port: &self.port,
            parent: runner,
            config: &self.config.harness,
            waiter: &self.waiter,
            request: task,
            brief: None,
            plan: None,
            done,
            files_changed: &[],
            files_source: "workspace",
            commands_approved: true,
            on_started: &|_| {},
            answer: None,
        };
        Ok(IndependentVerifier.verify(&request).await)
    }
}
