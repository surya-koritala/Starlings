//! Evidence of follower runs and the per-skill score built from it.

use serde::{Deserialize, Serialize};

use crate::docs::CheckStatus;
use crate::port::AgentId;

/// The outcome of one done-check in one run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckOutcome {
    /// The check's id in the skill.
    pub id: String,
    /// The verifier's verdict.
    pub status: CheckStatus,
    /// What it observed.
    pub evidence: String,
}

/// What one follower run produced: one record per run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Evidence {
    /// Record id; knowledge-base run results cite it as their source.
    pub id: String,
    /// The task family.
    pub family: String,
    /// The skill followed.
    pub skill: String,
    /// Its version.
    pub version: String,
    /// Its digest.
    pub skill_digest: String,
    /// The task.
    pub task: String,
    /// The follower agent.
    pub agent: AgentId,
    /// Provider that served the follower, from its receipt.
    pub provider: Option<String>,
    /// Model that served the follower, from its receipt.
    pub model: Option<String>,
    /// Every done-check passed (the signed record's verdict is `verified`).
    pub passed: bool,
    /// Per-check outcomes.
    pub checks: Vec<CheckOutcome>,
    /// Provider tokens the follower used.
    pub tokens: u32,
    /// Tool calls the follower made.
    pub tool_calls: usize,
    /// Tools the gate admitted, in order of first use.
    pub tools_used: Vec<String>,
    /// Tool calls the gate refused, as `tool: reason`.
    pub denials: Vec<String>,
    /// Where the follower says it left the skill.
    pub deviations: Vec<String>,
    /// Files changed in the follower's private workspace.
    pub files_changed: Vec<String>,
    /// What the follower changed, with an `apply_patch` envelope of the
    /// creations and modifications: the private workspace itself is removed
    /// when the follower finishes. `None` when it changed nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<kernel::overlay::WorkspaceChanges>,
    /// The follower's answer: the `answer` of its report, or its whole last
    /// reply when the report has none or could not be read.
    #[serde(default)]
    pub answer: String,
    /// Receipt ids of the follower's turns.
    pub receipt_ids: Vec<String>,
    /// The signed verification record, when one was signed.
    pub record_id: Option<String>,
    /// Why the run could not be completed or counted, if it could not.
    pub error: Option<String>,
    /// When the run finished (RFC 3339).
    pub at: String,
}

impl Evidence {
    /// The one-line run result kept in the knowledge base.
    pub fn summary(&self) -> String {
        let failing: Vec<&str> = self
            .checks
            .iter()
            .filter(|check| check.status != CheckStatus::Passed)
            .map(|check| check.id.as_str())
            .collect();
        let mut text = format!(
            "Run of skill {} {} on task: {}. {}.",
            self.skill,
            self.version,
            one_line(&self.task, 300),
            if self.passed {
                "Every done-check passed".to_string()
            } else if failing.is_empty() {
                "Not verified".to_string()
            } else {
                format!("Done-checks not passed: {}", failing.join(", "))
            }
        );
        if !self.deviations.is_empty() {
            text.push_str(&format!(
                " Deviations: {}.",
                one_line(&self.deviations.join("; "), 400)
            ));
        }
        if let Some(error) = &self.error {
            text.push_str(&format!(" Error: {}.", one_line(error, 200)));
        }
        text
    }
}

pub(crate) fn one_line(text: &str, limit: usize) -> String {
    let mut line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() > limit {
        line = line.chars().take(limit).collect();
        line.push('…');
    }
    line
}

/// The score of one skill version over its most recent runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Score {
    /// Runs scored.
    pub runs: usize,
    /// Runs whose done-checks all passed.
    pub passes: usize,
    /// Pass rate, percent.
    pub pass_percent: u32,
    /// Mean provider tokens per run.
    pub mean_tokens: u32,
    /// Runs that reported a deviation from the skill.
    pub deviating_runs: usize,
    /// Of those, runs that passed.
    pub deviating_passes: usize,
    /// Tool calls the gate refused, summed.
    pub denials: usize,
}

impl Score {
    /// Score the last `window` runs of `runs` (oldest first).
    pub fn of(runs: &[Evidence], window: usize) -> Self {
        let start = runs.len().saturating_sub(window.max(1));
        let runs = &runs[start..];
        let mut score = Score {
            runs: runs.len(),
            ..Score::default()
        };
        let mut tokens = 0u64;
        for run in runs {
            score.passes += usize::from(run.passed);
            tokens += u64::from(run.tokens);
            score.denials += run.denials.len();
            if !run.deviations.is_empty() {
                score.deviating_runs += 1;
                score.deviating_passes += usize::from(run.passed);
            }
        }
        if score.runs > 0 {
            score.pass_percent = percent(score.passes, score.runs);
            score.mean_tokens = u32::try_from(tokens / score.runs as u64).unwrap_or(u32::MAX);
        }
        score
    }

    /// Pass rate of the runs that followed the skill without deviating.
    pub fn following_percent(&self) -> Option<u32> {
        let runs = self.runs - self.deviating_runs;
        (runs > 0).then(|| percent(self.passes - self.deviating_passes, runs))
    }

    /// Pass rate of the runs that deviated.
    pub fn deviating_percent(&self) -> Option<u32> {
        (self.deviating_runs > 0).then(|| percent(self.deviating_passes, self.deviating_runs))
    }
}

fn percent(part: usize, whole: usize) -> u32 {
    u32::try_from(part * 100 / whole.max(1)).unwrap_or(100)
}

/// When a skill is refined or retired.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScoreRules {
    /// Runs of a version needed before it is judged.
    pub min_runs: usize,
    /// Most recent runs a score covers.
    pub window: usize,
    /// Refine when the pass rate is below this percentage.
    pub refine_below_percent: u32,
    /// Retire when a refinement would be needed after this many.
    pub max_refinements: u32,
}

impl Default for ScoreRules {
    fn default() -> Self {
        Self {
            min_runs: 3,
            window: 10,
            refine_below_percent: 60,
            max_refinements: 2,
        }
    }
}

/// What to do with a skill version after its latest runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum Decision {
    /// Keep running it.
    Keep,
    /// The lead re-researches with the failing and deviating runs and writes
    /// the next version.
    Refine {
        /// Why.
        reason: String,
    },
    /// Refinement has not recovered it: withdraw it and give the family
    /// back to the lead.
    Retire {
        /// Why.
        reason: String,
    },
}

impl ScoreRules {
    /// Decide from `score`, given how often the family's skill has already
    /// been refined since it was last written from scratch. Promotion is not
    /// decided here: the kernel enables a skill on probation when it has
    /// counted enough verified passes and no policy denial.
    /// A version whose recent runs all passed is kept, and deviating runs are
    /// compared with following ones only when both kinds ran: a model that
    /// reports every adaptation as a deviation leaves no following run to
    /// compare with.
    pub fn decide(&self, score: &Score, refinements: u32) -> Decision {
        if score.runs < self.min_runs.max(1) || score.passes == score.runs {
            return Decision::Keep;
        }
        let reason = if score.pass_percent < self.refine_below_percent {
            format!(
                "{} of the last {} runs passed ({}%, below {}%)",
                score.passes, score.runs, score.pass_percent, self.refine_below_percent
            )
        } else if let Some((deviating, following)) = score
            .deviating_percent()
            .zip(score.following_percent())
            .filter(|(deviating, following)| deviating > following)
        {
            format!(
                "runs that deviated from the skill passed more often ({deviating}%) than runs that followed it ({following}%)"
            )
        } else {
            return Decision::Keep;
        };
        if refinements >= self.max_refinements {
            Decision::Retire {
                reason: format!("{reason}, after {refinements} refinements"),
            }
        } else {
            Decision::Refine { reason }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(passed: bool, deviated: bool) -> Evidence {
        Evidence {
            id: uuid::Uuid::new_v4().to_string(),
            family: "f".into(),
            skill: "s".into(),
            version: "1.0.0".into(),
            skill_digest: "sha256:aa".into(),
            task: "t".into(),
            agent: uuid::Uuid::nil(),
            provider: None,
            model: None,
            passed,
            checks: Vec::new(),
            tokens: 100,
            tool_calls: 2,
            tools_used: Vec::new(),
            denials: Vec::new(),
            deviations: if deviated {
                vec!["step 2: did it differently".into()]
            } else {
                Vec::new()
            },
            files_changed: Vec::new(),
            changes: None,
            answer: String::new(),
            receipt_ids: Vec::new(),
            record_id: None,
            error: None,
            at: String::new(),
        }
    }

    #[test]
    fn a_version_is_judged_only_after_enough_runs() {
        let rules = ScoreRules::default();
        let runs = [run(false, false), run(false, false)];
        assert_eq!(rules.decide(&Score::of(&runs, 10), 0), Decision::Keep);
    }

    #[test]
    fn a_low_pass_rate_refines_and_then_retires() {
        let rules = ScoreRules::default();
        let runs = [run(true, false), run(false, false), run(false, false)];
        let score = Score::of(&runs, 10);
        assert_eq!(score.pass_percent, 33);
        assert!(matches!(rules.decide(&score, 0), Decision::Refine { .. }));
        assert!(matches!(rules.decide(&score, 1), Decision::Refine { .. }));
        assert!(matches!(rules.decide(&score, 2), Decision::Retire { .. }));
    }

    #[test]
    fn deviating_runs_that_pass_more_often_refine() {
        let rules = ScoreRules::default();
        let runs = [
            run(true, true),
            run(true, true),
            run(true, false),
            run(false, false),
        ];
        let score = Score::of(&runs, 10);
        assert_eq!(score.pass_percent, 75);
        assert_eq!(score.deviating_percent(), Some(100));
        assert_eq!(score.following_percent(), Some(50));
        match rules.decide(&score, 0) {
            Decision::Refine { reason } => assert!(reason.contains("deviated"), "{reason}"),
            other => panic!("{other:?}"),
        }
        let steady = [run(true, false), run(true, true), run(true, false)];
        assert_eq!(rules.decide(&Score::of(&steady, 10), 0), Decision::Keep);
    }

    #[test]
    fn runs_that_all_deviate_are_not_compared_with_none() {
        let rules = ScoreRules::default();
        // Every run reports an adaptation and every run passed: kept.
        let passing = [run(true, true), run(true, true), run(true, true)];
        assert_eq!(rules.decide(&Score::of(&passing, 10), 0), Decision::Keep);
        // Every run deviated and most passed: no run followed the skill, so
        // there is nothing to compare with, and the pass rate is above the bar.
        let mostly = [run(true, true), run(true, true), run(false, true)];
        let score = Score::of(&mostly, 10);
        assert_eq!(score.following_percent(), None);
        assert_eq!(rules.decide(&score, 0), Decision::Keep);
    }

    #[test]
    fn the_score_covers_only_the_window() {
        let runs = [
            run(false, false),
            run(false, false),
            run(true, false),
            run(true, false),
            run(true, false),
        ];
        let score = Score::of(&runs, 3);
        assert_eq!((score.runs, score.passes, score.mean_tokens), (3, 3, 100));
    }
}
