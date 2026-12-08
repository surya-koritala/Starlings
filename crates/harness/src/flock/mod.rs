//! The flock: one lead researches a kind of task and writes a skill; many
//! followers run that skill; their verified runs score it, and the lead
//! refines it from the runs that failed or deviated.
//!
//! - **Route** a task to a family: the family named by a hint, else the
//!   family whose skill or knowledge matches it best, else a new family.
//! - **Lead**: read-only research (the gate's run mode), findings stored in
//!   the knowledge base with the source each came from, then a skill with
//!   steps, pitfalls, declared tools and done-checks that cites them.
//! - **Follow**: the plain agent loop with the skill loaded into every turn
//!   (the kernel narrows the turn to the tools it declares), in a private
//!   workspace, `max_parallel` at a time. The independent verifier runs the
//!   skill's done-checks; the follower reports deviations.
//! - **Evidence** per run, kept in the flock's storage and as a run result in
//!   the knowledge base. A skill on probation is enabled in its own flock by
//!   the kernel after `required_passes` verified passes with no policy
//!   denial; sharing it any further needs a person.
//! - **Score** per skill version: refine below a pass rate or when deviating
//!   runs pass more often; retire when refinements do not recover it.
//!
//! The flock is user space: it reaches the kernel only through
//! [`KernelPort`]. See `docs/FLOCK.md`.

mod evidence;
mod follow;
mod lead;
mod route;

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use kernel::skills::{ProbationState, SkillRecord};
use serde::{Deserialize, Serialize};

pub use evidence::{CheckOutcome, Decision, Evidence, Score, ScoreRules};
pub use route::{Family, Route, FLOCK_PREFIX};

use crate::config::HarnessConfig;
use crate::port::{AgentId, ApprovalDecision, KernelPort, PortError, RequestKind, TurnOutcome};
use crate::wait::{CancelHandle, RateLimitWaiter};

const EVIDENCE_PREFIX: &str = "flock:evidence:";
const NO_ANSWERS: &str = "No one can answer questions during a flock run. Follow the skill; report what you could not do as a deviation.";

/// Flock settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlockConfig {
    /// Provider of the lead (research and skill writing); `None` uses the
    /// root agent's.
    pub lead_provider: Option<String>,
    /// Provider of the followers; `None` uses the root agent's.
    pub follower_provider: Option<String>,
    /// Verified passes before a skill on probation is enabled in its flock.
    pub required_passes: u32,
    /// Followers run at once.
    pub max_parallel: usize,
    /// Lowest match score (0-1000) that routes a task to a known family.
    pub route_threshold: u32,
    /// When a skill is refined or retired.
    pub rules: ScoreRules,
    /// Refine and retire skills by `rules`. Off keeps every skill version
    /// the lead wrote first, whatever its score.
    pub refine: bool,
    /// Let the verifier run command done-checks: each follower's run is
    /// approved by configuration as its own plan. Needs
    /// `harness.verifier.allow_commands` too; otherwise command checks are
    /// reported as not verified.
    pub run_check_commands: bool,
    /// Budgets of the lead and the followers, the verifier, rate-limit waits.
    pub harness: HarnessConfig,
}

impl Default for FlockConfig {
    fn default() -> Self {
        Self {
            lead_provider: None,
            follower_provider: None,
            required_passes: 5,
            max_parallel: 4,
            route_threshold: 450,
            rules: ScoreRules::default(),
            refine: true,
            run_check_commands: false,
            harness: HarnessConfig::default(),
        }
    }
}

/// One task for the flock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlockTask {
    /// The task as typed.
    pub text: String,
    /// The family it belongs to, when the caller knows.
    #[serde(default)]
    pub family_hint: Option<String>,
}

/// What happened to a family's skill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum FlockEvent {
    /// A task opened a new family.
    FamilyOpened {
        /// The family.
        family: String,
    },
    /// The lead wrote a version of the family's skill.
    SkillWritten {
        /// The family.
        family: String,
        /// The skill.
        skill: String,
        /// Its version.
        version: String,
        /// Findings stored in the knowledge base.
        findings: usize,
        /// Findings dropped because they named no source the lead used.
        unsourced: usize,
        /// Knowledge-base entries the skill cites.
        cites: usize,
    },
    /// The kernel enabled the skill in its flock.
    Promoted {
        /// The family.
        family: String,
        /// The skill.
        skill: String,
        /// Its version.
        version: String,
    },
    /// The skill was refined into its next version.
    Refined {
        /// The family.
        family: String,
        /// The skill.
        skill: String,
        /// The version refined.
        from: String,
        /// Why.
        reason: String,
    },
    /// The skill was retired; the family goes back to the lead.
    Retired {
        /// The family.
        family: String,
        /// The skill.
        skill: String,
        /// The version retired.
        version: String,
        /// Why.
        reason: String,
    },
    /// The lead could not write a skill; the family's tasks were not run.
    LeadFailed {
        /// The family.
        family: String,
        /// Why.
        error: String,
        /// Tasks left unrun.
        skipped: usize,
    },
}

/// What a flock run did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlockReport {
    /// How each task was routed.
    pub routes: Vec<Route>,
    /// One record per follower run, in the order they finished.
    pub runs: Vec<Evidence>,
    /// What happened to the skills.
    pub events: Vec<FlockEvent>,
    /// Where each family's skill stands after the run.
    pub families: Vec<FamilyStatus>,
}

/// A family's skill and its score after a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FamilyStatus {
    /// The family.
    pub family: String,
    /// Its skill, when one was written.
    pub skill: Option<String>,
    /// The skill's version.
    pub version: Option<String>,
    /// Where the skill stands.
    pub state: Option<ProbationState>,
    /// Verified passes counted on probation, and how many are required.
    pub passes: Option<(u32, u32)>,
    /// The score of that version over its recent runs.
    pub score: Score,
}

/// Why a flock run stopped.
#[derive(Debug, thiserror::Error)]
pub enum FlockError {
    /// The kernel refused or failed.
    #[error(transparent)]
    Port(#[from] PortError),
    /// A model's reply could not be used.
    #[error("{what} could not be used: {error}")]
    Model {
        /// Whose reply.
        what: &'static str,
        /// Why.
        error: String,
    },
    /// Anything else.
    #[error("{0}")]
    Invalid(String),
}

/// The flock driver. `root` is the agent the lead and the followers are
/// started from: their workspace, tenant and capabilities derive from it.
pub struct Flock {
    port: Arc<dyn KernelPort>,
    root: AgentId,
    config: FlockConfig,
    waiter: RateLimitWaiter,
}

impl Flock {
    /// A flock over `port`, rooted at `root`.
    pub fn new(port: Arc<dyn KernelPort>, root: AgentId, config: FlockConfig) -> Self {
        let waiter = RateLimitWaiter::new(
            config.harness.max_rate_limit_wait,
            None,
            CancelHandle::default(),
        );
        Self {
            port,
            root,
            config,
            waiter,
        }
    }

    /// The families this flock knows.
    pub fn families(&self) -> Result<Vec<Family>, FlockError> {
        Ok(route::load(self.port.as_ref(), self.root)?)
    }

    /// Every run of `family`, oldest first.
    pub fn evidence(&self, family: &str) -> Result<Vec<Evidence>, FlockError> {
        let prefix = format!("{EVIDENCE_PREFIX}{family}:");
        let mut runs = Vec::new();
        for key in self.port.kv_list(self.root, &prefix)? {
            if let Some(text) = self.port.kv_get(self.root, &key)? {
                if let Ok(run) = serde_json::from_str(&text) {
                    runs.push(run);
                }
            }
        }
        Ok(runs)
    }

    /// The family's skill when one can be followed (on probation or
    /// promoted), and its last record either way.
    fn skill_of(
        &self,
        family: &Family,
    ) -> Result<(Option<SkillRecord>, Option<SkillRecord>), FlockError> {
        let Some(name) = &family.skill else {
            return Ok((None, None));
        };
        let record = self.port.flock_skill(self.root, &family.key(), name)?;
        let usable = record.clone().filter(|record| {
            record
                .probation
                .as_ref()
                .is_some_and(|probation| probation.state != ProbationState::Retired)
        });
        Ok((usable, record))
    }

    /// Run `agent`'s turn on `message`, answering questions it pauses on with
    /// a refusal, a bounded number of times. Every outcome is returned.
    async fn drive(&self, agent: AgentId, message: &str) -> Result<Vec<TurnOutcome>, PortError> {
        let wall = self.config.harness.child_budget.wall_time;
        let first = bounded(wall, self.waiter.retry(|| self.port.turn(agent, message))).await?;
        let mut outcomes = vec![first];
        for _ in 0..self.config.harness.max_question_rounds {
            let Some(pending) = outcomes.last().and_then(|outcome| outcome.pending.clone()) else {
                break;
            };
            let next = if pending.kind == RequestKind::ToolApproval {
                let refuse = || ApprovalDecision::Denied {
                    reason: "no approvals are given during flock runs".into(),
                };
                bounded(
                    wall,
                    self.waiter
                        .retry(|| self.port.answer_approval(agent, &pending.id, refuse())),
                )
                .await?
            } else {
                bounded(
                    wall,
                    self.waiter
                        .retry(|| self.port.answer(agent, &pending.id, NO_ANSWERS)),
                )
                .await?
            };
            outcomes.push(next);
        }
        Ok(outcomes)
    }

    /// Route every task, then run each family's tasks: the lead first when
    /// the family has no usable skill, then followers, `max_parallel` at a
    /// time, with the skill scored after every batch.
    pub async fn run(&self, tasks: Vec<FlockTask>) -> Result<FlockReport, FlockError> {
        let mut report = FlockReport::default();
        let mut families = self.families()?;
        let mut groups: Vec<(String, VecDeque<String>)> = Vec::new();
        for task in tasks {
            let routed = route::route(
                self.port.as_ref(),
                self.root,
                &families,
                &task.text,
                task.family_hint.as_deref(),
                self.config.route_threshold,
            )
            .await?;
            if routed.opened {
                families.push(Family {
                    name: routed.family.clone(),
                    skill: None,
                    refinements: 0,
                    opened_at: crate::now(),
                });
                route::save(self.port.as_ref(), self.root, &families)?;
                report.events.push(FlockEvent::FamilyOpened {
                    family: routed.family.clone(),
                });
            }
            match groups
                .iter_mut()
                .find(|(family, _)| *family == routed.family)
            {
                Some((_, queue)) => queue.push_back(task.text),
                None => groups.push((routed.family.clone(), VecDeque::from([task.text]))),
            }
            report.routes.push(routed);
        }
        for (name, mut queue) in groups {
            while !queue.is_empty() {
                let index = families
                    .iter()
                    .position(|family| family.name == name)
                    .ok_or_else(|| FlockError::Invalid(format!("unknown family {name}")))?;
                if let Err(error) = self
                    .run_batch(&mut families, index, &mut queue, &mut report)
                    .await
                {
                    report.events.push(FlockEvent::LeadFailed {
                        family: name.clone(),
                        error: error.to_string(),
                        skipped: queue.len(),
                    });
                    break;
                }
            }
            report.families.push(self.status(&name)?);
        }
        Ok(report)
    }

    /// Where family `name`'s skill stands, and its score.
    pub fn status(&self, name: &str) -> Result<FamilyStatus, FlockError> {
        let family = self
            .families()?
            .into_iter()
            .find(|family| family.name == name)
            .ok_or_else(|| FlockError::Invalid(format!("unknown family {name}")))?;
        let (_, record) = self.skill_of(&family)?;
        let runs: Vec<Evidence> = match &record {
            Some(record) => self
                .evidence(name)?
                .into_iter()
                .filter(|run| run.skill_digest == record.digest)
                .collect(),
            None => Vec::new(),
        };
        let probation = record.as_ref().and_then(|record| record.probation.clone());
        Ok(FamilyStatus {
            family: family.name,
            skill: record.as_ref().map(|record| record.name.clone()),
            version: record.as_ref().map(|record| record.version.to_string()),
            state: probation.as_ref().map(|probation| probation.state),
            passes: probation.map(|probation| (probation.passes, probation.required_passes)),
            score: Score::of(&runs, self.config.rules.window),
        })
    }

    async fn run_batch(
        &self,
        families: &mut [Family],
        index: usize,
        queue: &mut VecDeque<String>,
        report: &mut FlockReport,
    ) -> Result<(), FlockError> {
        let (usable, last) = self.skill_of(&families[index])?;
        let task = queue.front().cloned().unwrap_or_default();
        let problems = match &usable {
            Some(skill) => self.accept(&families[index], skill, &task).await?,
            None => Vec::new(),
        };
        let (skill, first_provider) = match usable {
            Some(skill) if problems.is_empty() => (skill, self.config.follower_provider.clone()),
            Some(skill) => {
                // Its done-checks behave differently on this task's workspace:
                // the version is not accepted, and the lead writes the next.
                let output = self
                    .lead(lead::LeadInput {
                        family: &families[index],
                        task: &task,
                        runs: &[],
                        problems: &problems,
                        previous: Some(&skill),
                    })
                    .await?;
                report.events.push(FlockEvent::Refined {
                    family: families[index].name.clone(),
                    skill: skill.name.clone(),
                    from: skill.version.to_string(),
                    reason: format!(
                        "its done-checks do not behave on this task's workspace as on the first: {}",
                        problems.join("; ")
                    ),
                });
                families[index].refinements += 1;
                route::save(self.port.as_ref(), self.root, families)?;
                report.events.push(written(&families[index], &output));
                (output.skill, self.config.lead_provider.clone())
            }
            None => {
                let output = self
                    .lead(lead::LeadInput {
                        family: &families[index],
                        task: &task,
                        runs: &[],
                        problems: &[],
                        previous: last.as_ref(),
                    })
                    .await?;
                let family = &mut families[index];
                family.skill = Some(output.skill.name.clone());
                family.refinements = 0;
                route::save(self.port.as_ref(), self.root, families)?;
                report.events.push(written(&families[index], &output));
                // The lead's own model runs the task first.
                (output.skill, self.config.lead_provider.clone())
            }
        };
        let family = families[index].clone();
        let batch: Vec<String> = (0..self.config.max_parallel.max(1))
            .map_while(|_| queue.pop_front())
            .collect();
        let runs: Vec<Evidence> = futures::stream::iter(batch.iter().enumerate())
            .map(|(position, task)| {
                let provider = if position == 0 {
                    first_provider.clone()
                } else {
                    self.config.follower_provider.clone()
                };
                self.follow(&family, &skill, task, provider)
            })
            .buffer_unordered(self.config.max_parallel.max(1))
            .collect()
            .await;
        for run in runs {
            self.keep(&family, &run).await?;
            report.runs.push(run);
        }

        let Some(now) = self
            .port
            .flock_skill(self.root, &family.key(), &skill.name)?
        else {
            return Ok(());
        };
        let state = |record: &SkillRecord| record.probation.as_ref().map(|p| p.state);
        if state(&skill) == Some(ProbationState::Probation)
            && state(&now) == Some(ProbationState::Promoted)
        {
            report.events.push(FlockEvent::Promoted {
                family: family.name.clone(),
                skill: now.name.clone(),
                version: now.version.to_string(),
            });
        }
        let runs: Vec<Evidence> = self
            .evidence(&family.name)?
            .into_iter()
            .filter(|run| run.skill_digest == now.digest)
            .collect();
        let rules = self.config.rules;
        let decision = if self.config.refine {
            rules.decide(&Score::of(&runs, rules.window), family.refinements)
        } else {
            Decision::Keep
        };
        match decision {
            Decision::Keep => {}
            Decision::Refine { reason } => {
                let start = runs.len().saturating_sub(rules.window.max(1));
                let lessons: Vec<Evidence> = runs[start..]
                    .iter()
                    .filter(|run| !run.passed || !run.deviations.is_empty())
                    .cloned()
                    .collect();
                let task = lessons
                    .first()
                    .map(|run| run.task.clone())
                    .unwrap_or_default();
                let output = self
                    .lead(lead::LeadInput {
                        family: &family,
                        task: &task,
                        runs: &lessons,
                        problems: &[],
                        previous: Some(&now),
                    })
                    .await?;
                report.events.push(FlockEvent::Refined {
                    family: family.name.clone(),
                    skill: now.name.clone(),
                    from: now.version.to_string(),
                    reason,
                });
                families[index].refinements += 1;
                route::save(self.port.as_ref(), self.root, families)?;
                report.events.push(written(&families[index], &output));
            }
            Decision::Retire { reason } => {
                self.port
                    .retire_flock_skill(self.root, &family.key(), &now.name, &reason)?;
                report.events.push(FlockEvent::Retired {
                    family: family.name.clone(),
                    skill: now.name.clone(),
                    version: now.version.to_string(),
                    reason,
                });
            }
        }
        Ok(())
    }
}

/// `future`, failed when it outlasts `wall` plus a grace period.
async fn bounded<T>(
    wall: Duration,
    future: impl std::future::Future<Output = Result<T, PortError>>,
) -> Result<T, PortError> {
    if wall.is_zero() {
        return future.await;
    }
    let grace = (wall / 4).min(Duration::from_secs(30));
    tokio::time::timeout(wall + grace, future)
        .await
        .unwrap_or_else(|_| Err(PortError::new("the turn ran out of time")))
}

fn written(family: &Family, output: &lead::LeadOutput) -> FlockEvent {
    FlockEvent::SkillWritten {
        family: family.name.clone(),
        skill: output.skill.name.clone(),
        version: output.skill.version.to_string(),
        findings: output.findings,
        unsourced: output.unsourced,
        cites: output
            .skill
            .provenance
            .as_ref()
            .map_or(0, |provenance| provenance.kb_entries.len()),
    }
}
