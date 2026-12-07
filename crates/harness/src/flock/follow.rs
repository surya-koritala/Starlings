//! A follower: the plain loop with the family's skill loaded, in a private
//! workspace, checked by the independent verifier.

use std::collections::BTreeMap;

use kernel::context::{FactCategory, MemoryScope, MemorySource, NewMemory};
use kernel::skills::{ProbationState, SkillCheck, SkillCheckKind, SkillRecord};
use serde::Deserialize;

use super::evidence::{one_line, CheckOutcome, Evidence};
use super::route::Family;
use super::Flock;
use crate::docs::{Check, CheckKind, CheckStatus, DoneContract};
use crate::port::{AgentId, ChildSpec, TurnOutcome};
use crate::prompts;
use crate::state::{CheckResult, EvidenceKind};
use crate::structured::{lenient_list, lenient_text, parse_reply};
use crate::verify::{Answer, Citation, IndependentVerifier, Verifier, VerifyRequest};

/// The follower's report. Read leniently: a mistyped field is rendered,
/// not a reason to lose the others.
#[derive(Deserialize)]
struct FollowReply {
    #[serde(default, deserialize_with = "lenient_list")]
    deviations: Vec<serde_json::Value>,
    #[serde(default, deserialize_with = "lenient_text")]
    answer: String,
    #[serde(default, deserialize_with = "lenient_list")]
    sources: Vec<serde_json::Value>,
}

/// A cited path, written alone or as `{path, quote}`.
fn citation(value: &serde_json::Value) -> Option<Citation> {
    let (path, quote) = match value {
        serde_json::Value::String(path) => (path.as_str(), None),
        other => (
            other.get("path")?.as_str()?,
            other.get("quote").and_then(|quote| quote.as_str()),
        ),
    };
    (!path.trim().is_empty()).then(|| Citation {
        path: path.trim().to_string(),
        quote: quote.map(str::to_string),
    })
}

/// The skill's done-checks as a done-contract for the verifier.
pub(super) fn contract(skill: &SkillRecord) -> DoneContract {
    contract_of(skill.done_checks())
}

/// Done-checks as a done-contract for the verifier.
pub(super) fn contract_of(checks: BTreeMap<String, SkillCheck>) -> DoneContract {
    DoneContract {
        checks: checks
            .into_iter()
            .map(|(id, check)| Check {
                description: format!(
                    "{} {}",
                    check.kind.label(),
                    check
                        .path
                        .clone()
                        .or(check.command.clone())
                        .unwrap_or_default()
                )
                .trim_end()
                .to_string(),
                verify: "run by the verifier".into(),
                kind: match check.kind {
                    SkillCheckKind::FileExists => CheckKind::FileExists,
                    SkillCheckKind::FileAbsent => CheckKind::FileAbsent,
                    SkillCheckKind::FileContains => CheckKind::FileContains,
                    SkillCheckKind::CommandSucceeds => CheckKind::CommandSucceeds,
                    SkillCheckKind::TestsPass => CheckKind::TestsPass,
                    SkillCheckKind::AnswerCites => CheckKind::AnswerCites,
                },
                manual: false,
                command: check.command,
                args: check.args,
                path: check.path,
                pattern: check.pattern,
                regex: check.regex,
                baseline: None,
                status: CheckStatus::Pending,
                evidence: None,
                id,
            })
            .collect(),
    }
}

fn deviation_text(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => one_line(text, 400),
        serde_json::Value::Object(fields) => one_line(
            &["step", "what", "why"]
                .iter()
                .filter_map(|key| fields.get(*key).and_then(|v| v.as_str()))
                .filter(|text| !text.trim().is_empty())
                .collect::<Vec<_>>()
                .join(" / "),
            400,
        ),
        other => one_line(&other.to_string(), 400),
    }
}

fn verdict(results: &[CheckResult]) -> &'static str {
    if results.iter().any(|r| r.status == CheckStatus::Failed) {
        "failed"
    } else if !results.is_empty() && results.iter().all(|r| r.status == CheckStatus::Passed) {
        "verified"
    } else {
        "partially_verified"
    }
}

fn record(
    skill: &SkillRecord,
    conversation: String,
    results: &[CheckResult],
    run: &crate::verify::VerificationRun,
    files_changed: &[String],
) -> kernel::receipt::VerificationRecord {
    kernel::receipt::VerificationRecord {
        schema_version: 0,
        record_id: String::new(),
        agent_id: String::new(),
        conversation,
        plan_version: skill.version.major,
        plan_digest: skill.digest.clone(),
        done_digest: skill.done_checks_digest(),
        verdict: verdict(results).into(),
        repair_rounds: 0,
        checks: results
            .iter()
            .map(|check| kernel::receipt::VerificationCheck {
                id: check.id.clone(),
                kind: serde_json::to_value(check.kind)
                    .ok()
                    .and_then(|kind| kind.as_str().map(str::to_string))
                    .unwrap_or_default(),
                status: match check.status {
                    CheckStatus::Passed => "passed",
                    CheckStatus::Failed => "failed",
                    _ => "not_verified",
                }
                .into(),
                manual: false,
                reason: check.evidence.clone(),
                evidence: check
                    .refs
                    .iter()
                    .map(|reference| kernel::receipt::VerificationEvidence {
                        kind: match reference.kind {
                            EvidenceKind::ToolCall => "tool_call",
                            EvidenceKind::File => "file",
                            EvidenceKind::Command => "command",
                        }
                        .into(),
                        reference: reference.reference.clone(),
                        digest: reference.digest.clone(),
                    })
                    .collect(),
            })
            .collect(),
        verifier_agent_id: run.verifier.as_ref().map(|info| info.agent.to_string()),
        verifier_provider_id: run.verifier.as_ref().and_then(|info| info.provider.clone()),
        verifier_model_id: run.verifier.as_ref().and_then(|info| info.model.clone()),
        verifier_receipt_ids: run
            .verifier
            .as_ref()
            .map(|info| info.receipt_ids.clone())
            .unwrap_or_default(),
        files_changed: files_changed.to_vec(),
        run_receipt_id: None,
        run_receipt_hash: None,
        created_at: String::new(),
    }
}

impl Flock {
    /// Run one task as a follower of `skill` and return its evidence. The
    /// run is counted as a trial when the skill is on probation.
    pub(super) async fn follow(
        &self,
        family: &Family,
        skill: &SkillRecord,
        task: &str,
        provider: Option<String>,
    ) -> Evidence {
        let budget = self.config.harness.child_budget;
        let mut evidence = Evidence {
            id: uuid::Uuid::new_v4().to_string(),
            family: family.name.clone(),
            skill: skill.name.clone(),
            version: skill.version.to_string(),
            skill_digest: skill.digest.clone(),
            task: task.to_string(),
            agent: uuid::Uuid::nil(),
            provider: None,
            model: None,
            passed: false,
            checks: Vec::new(),
            tokens: 0,
            tool_calls: 0,
            tools_used: Vec::new(),
            denials: Vec::new(),
            deviations: Vec::new(),
            files_changed: Vec::new(),
            changes: None,
            answer: String::new(),
            receipt_ids: Vec::new(),
            record_id: None,
            error: None,
            at: String::new(),
        };
        let spawned = self
            .port
            .spawn_child(
                self.root,
                ChildSpec {
                    name: format!(
                        "flock-follower-{}-{}",
                        family.name,
                        &uuid::Uuid::new_v4().simple().to_string()[..8]
                    ),
                    task: format!("follow skill {}", skill.name),
                    read_only: false,
                    max_steps: budget.max_steps,
                    max_tool_calls: budget.max_tool_calls,
                    turn_deadline: budget.wall_time,
                    tools: None,
                    private_workspace: true,
                    provider,
                },
            )
            .await;
        match spawned {
            Ok(follower) => {
                evidence.agent = follower;
                if let Err(error) = self
                    .follow_with(follower, family, skill, &mut evidence)
                    .await
                {
                    evidence.error = Some(error);
                }
                self.port.retire(follower).await;
            }
            Err(error) => {
                evidence.error = Some(format!("the follower could not be started: {error}"))
            }
        }
        evidence.at = crate::now();
        evidence
    }

    async fn follow_with(
        &self,
        follower: AgentId,
        family: &Family,
        skill: &SkillRecord,
        evidence: &mut Evidence,
    ) -> Result<(), String> {
        let port = &self.port;
        let text = |error: crate::port::PortError| error.to_string();
        port.set_memory_project(follower, Some(&family.key()))
            .map_err(text)?;
        port.pin_flock_skill(follower, &skill.name).map_err(text)?;
        let conversation = port.conversation_id(follower).await.map_err(text)?;
        let done = contract(skill);
        let wants_commands = done.checks.iter().any(Check::runs_command);
        let plan_digest = crate::digest(format!("{}\n{}", skill.digest, evidence.task).as_bytes());
        if wants_commands
            && self.config.run_check_commands
            && self.config.harness.verifier.allow_commands
        {
            // The follower's run is its plan: the skill version and the task,
            // approved by configuration so the verifier may be granted the
            // skill's check commands. It changes nothing the follower may do.
            port.enter_research(follower, &conversation).map_err(text)?;
            port.record_plan(follower, &conversation, 1, &plan_digest)
                .map_err(text)?;
            port.approve_plan(follower, &conversation, 1, &plan_digest)
                .map_err(text)?;
        }
        let page = prompts::fill(
            prompts::FLOCK_FOLLOW,
            &[
                ("skill", &skill.name),
                ("version", &skill.version.to_string()),
                ("task", &evidence.task),
            ],
        );
        let turns: Vec<TurnOutcome> = self.drive(follower, &page).await.map_err(text)?;
        // An answered question resumes the same turn, and every outcome counts
        // the turn's tokens so far: the last one holds them all.
        evidence.tokens = turns.last().map_or(0, |turn| turn.tokens);
        for turn in &turns {
            evidence.tool_calls += turn.tool_events.len();
            for event in &turn.tool_events {
                match &event.denial {
                    Some(reason) => {
                        evidence
                            .denials
                            .push(format!("{}: {}", event.name, one_line(reason, 200)))
                    }
                    None if !evidence.tools_used.contains(&event.name) => {
                        evidence.tools_used.push(event.name.clone())
                    }
                    None => {}
                }
            }
            if let Ok(Some(receipt)) = port.turn_receipt(follower, &turn.request_id) {
                evidence.provider = Some(receipt.provider_id);
                evidence.model = Some(receipt.model_id);
                evidence.receipt_ids.push(receipt.receipt_id);
            }
        }
        let last = turns.last().map(|turn| turn.content.as_str()).unwrap_or("");
        evidence.answer = last.trim().to_string();
        let mut sources = Vec::new();
        match parse_reply::<FollowReply>(last) {
            Ok(reply) => {
                sources = reply.sources.iter().filter_map(citation).collect();
                evidence.deviations = reply
                    .deviations
                    .iter()
                    .map(deviation_text)
                    .filter(|d| !d.is_empty())
                    .collect();
                if !reply.answer.trim().is_empty() {
                    evidence.answer = reply.answer.trim().to_string();
                }
            }
            Err(error) => evidence
                .deviations
                .push(format!("the follower's report could not be read: {error}")),
        }
        if let Ok(changes) = port.workspace_changes(self.root, follower).await {
            evidence.files_changed = changes.files.iter().map(|file| file.path.clone()).collect();
            evidence.changes = (!changes.is_empty()).then_some(changes);
        }

        let commands_approved = port.plan_approved(follower, 1, &plan_digest);
        let answer = Answer {
            text: evidence.answer.clone(),
            sources,
        };
        let request = VerifyRequest {
            port: &self.port,
            parent: follower,
            config: &self.config.harness,
            waiter: &self.waiter,
            request: &evidence.task,
            brief: None,
            plan: None,
            done: &done,
            files_changed: &evidence.files_changed,
            files_source: "workspace",
            commands_approved,
            on_started: &|_: AgentId| {},
            answer: Some(&answer),
        };
        let run = IndependentVerifier.verify(&request).await;
        evidence.checks = run
            .results
            .iter()
            .map(|result| CheckOutcome {
                id: result.id.clone(),
                status: result.status,
                evidence: one_line(&result.evidence, 300),
            })
            .collect();
        let signed = port
            .sign_verification(
                follower,
                record(
                    skill,
                    conversation,
                    &run.results,
                    &run,
                    &evidence.files_changed,
                ),
            )
            .map_err(text)?;
        evidence.record_id = Some(signed.record_id.clone());
        evidence.passed = verdict(&run.results) == "verified";
        // A trial counts only while the version is on probation; a parallel
        // run may have just promoted it.
        let on_probation = port
            .flock_skill(self.root, &family.key(), &skill.name)
            .ok()
            .flatten()
            .filter(|now| now.digest == skill.digest)
            .and_then(|now| now.probation)
            .is_some_and(|probation| probation.state == ProbationState::Probation);
        if on_probation {
            port.record_flock_trial(follower, &family.key(), &skill.name, &signed)
                .map_err(|error| format!("the trial was not counted: {error}"))?;
        }
        Ok(())
    }

    /// Keep a run's evidence: the full record in the flock's storage and a
    /// one-line run result, sourced to the record, in the family's knowledge.
    pub(super) async fn keep(
        &self,
        family: &Family,
        evidence: &Evidence,
    ) -> Result<(), super::FlockError> {
        let key = format!(
            "{}{}:{:016}-{}",
            super::EVIDENCE_PREFIX,
            family.name,
            chrono::Utc::now().timestamp_micros(),
            &evidence.id[..8]
        );
        let text = serde_json::to_string(evidence)
            .map_err(|error| super::FlockError::Invalid(error.to_string()))?;
        self.port.kv_put(self.root, &key, &text)?;
        self.port
            .remember(
                self.root,
                NewMemory::unverified(
                    evidence.summary(),
                    FactCategory::RunResult,
                    MemoryScope::Project(family.key()),
                    MemorySource::Run {
                        id: evidence.id.clone(),
                    },
                ),
            )
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_with_a_structured_answer_keeps_its_other_fields() {
        let reply: FollowReply = parse_reply(
            r#"{"answer": {"total": 3, "unit": "items"}, "sources": "guide.md",
                "deviations": {"step": "1", "what": "skipped the guide"}}"#,
        )
        .unwrap();
        assert!(reply.answer.contains("\"total\": 3"), "{}", reply.answer);
        assert_eq!(reply.sources.iter().filter_map(citation).count(), 1);
        assert_eq!(
            reply
                .deviations
                .iter()
                .map(deviation_text)
                .collect::<Vec<_>>(),
            ["1 / skipped the guide"]
        );
        let lines: FollowReply =
            parse_reply(r#"{"answer": ["first", "second"], "sources": null}"#).unwrap();
        assert_eq!(lines.answer, "first\nsecond");
        assert!(lines.sources.is_empty() && lines.deviations.is_empty());
    }
}
