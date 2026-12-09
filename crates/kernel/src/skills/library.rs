//! The optional skill library shipped inside the `starlings` binary.
//!
//! Linux analogue: in-tree modules built but not loaded at boot
//! (`CONFIG_FOO=m`). Unlike the starter library they are not installed at
//! start-up, so they cost no prompt space until the user installs one
//! (`starlings skill install NAME`). Installed, they are `Bundled` and
//! trusted like the starter skills: the binary vouches for them.

use super::*;

/// `(category, name, SKILL.md)` of every optional skill, by category.
pub const OPTIONAL_SKILLS: [(&str, &str, &str); 65] = [
    (
        "autonomous-ai-agents",
        "agent-eval-design",
        include_str!("../../optional-skills/autonomous-ai-agents/agent-eval-design/SKILL.md"),
    ),
    (
        "autonomous-ai-agents",
        "delegate-to-subagents",
        include_str!("../../optional-skills/autonomous-ai-agents/delegate-to-subagents/SKILL.md"),
    ),
    (
        "autonomous-ai-agents",
        "prompt-writing",
        include_str!("../../optional-skills/autonomous-ai-agents/prompt-writing/SKILL.md"),
    ),
    (
        "blockchain",
        "smart-contract-review",
        include_str!("../../optional-skills/blockchain/smart-contract-review/SKILL.md"),
    ),
    (
        "communication",
        "difficult-message",
        include_str!("../../optional-skills/communication/difficult-message/SKILL.md"),
    ),
    (
        "communication",
        "inbox-triage",
        include_str!("../../optional-skills/communication/inbox-triage/SKILL.md"),
    ),
    (
        "creative",
        "edit-prose",
        include_str!("../../optional-skills/creative/edit-prose/SKILL.md"),
    ),
    (
        "creative",
        "naming-brainstorm",
        include_str!("../../optional-skills/creative/naming-brainstorm/SKILL.md"),
    ),
    (
        "creative",
        "story-outline",
        include_str!("../../optional-skills/creative/story-outline/SKILL.md"),
    ),
    (
        "data-science",
        "ab-test-analysis",
        include_str!("../../optional-skills/data-science/ab-test-analysis/SKILL.md"),
    ),
    (
        "data-science",
        "chart-from-data",
        include_str!("../../optional-skills/data-science/chart-from-data/SKILL.md"),
    ),
    (
        "data-science",
        "data-cleaning",
        include_str!("../../optional-skills/data-science/data-cleaning/SKILL.md"),
    ),
    (
        "data-science",
        "exploratory-data-analysis",
        include_str!("../../optional-skills/data-science/exploratory-data-analysis/SKILL.md"),
    ),
    (
        "data-science",
        "notebook-to-script",
        include_str!("../../optional-skills/data-science/notebook-to-script/SKILL.md"),
    ),
    (
        "devops",
        "backup-restore-drill",
        include_str!("../../optional-skills/devops/backup-restore-drill/SKILL.md"),
    ),
    (
        "devops",
        "ci-pipeline-authoring",
        include_str!("../../optional-skills/devops/ci-pipeline-authoring/SKILL.md"),
    ),
    (
        "devops",
        "docker-compose-stack",
        include_str!("../../optional-skills/devops/docker-compose-stack/SKILL.md"),
    ),
    (
        "devops",
        "dockerfile-authoring",
        include_str!("../../optional-skills/devops/dockerfile-authoring/SKILL.md"),
    ),
    (
        "devops",
        "incident-postmortem",
        include_str!("../../optional-skills/devops/incident-postmortem/SKILL.md"),
    ),
    (
        "devops",
        "kubernetes-debugging",
        include_str!("../../optional-skills/devops/kubernetes-debugging/SKILL.md"),
    ),
    (
        "devops",
        "linux-server-triage",
        include_str!("../../optional-skills/devops/linux-server-triage/SKILL.md"),
    ),
    (
        "devops",
        "log-analysis",
        include_str!("../../optional-skills/devops/log-analysis/SKILL.md"),
    ),
    (
        "devops",
        "systemd-service",
        include_str!("../../optional-skills/devops/systemd-service/SKILL.md"),
    ),
    (
        "devops",
        "terraform-change-review",
        include_str!("../../optional-skills/devops/terraform-change-review/SKILL.md"),
    ),
    (
        "finance",
        "budget-from-statements",
        include_str!("../../optional-skills/finance/budget-from-statements/SKILL.md"),
    ),
    (
        "finance",
        "invoice-from-timesheet",
        include_str!("../../optional-skills/finance/invoice-from-timesheet/SKILL.md"),
    ),
    (
        "gaming",
        "tabletop-session-prep",
        include_str!("../../optional-skills/gaming/tabletop-session-prep/SKILL.md"),
    ),
    (
        "health",
        "habit-tracker",
        include_str!("../../optional-skills/health/habit-tracker/SKILL.md"),
    ),
    (
        "mcp",
        "mcp-server-authoring",
        include_str!("../../optional-skills/mcp/mcp-server-authoring/SKILL.md"),
    ),
    (
        "mcp",
        "mcp-server-debugging",
        include_str!("../../optional-skills/mcp/mcp-server-debugging/SKILL.md"),
    ),
    (
        "media",
        "ffmpeg-recipes",
        include_str!("../../optional-skills/media/ffmpeg-recipes/SKILL.md"),
    ),
    (
        "media",
        "image-batch-processing",
        include_str!("../../optional-skills/media/image-batch-processing/SKILL.md"),
    ),
    (
        "media",
        "podcast-show-notes",
        include_str!("../../optional-skills/media/podcast-show-notes/SKILL.md"),
    ),
    (
        "media",
        "subtitle-timing",
        include_str!("../../optional-skills/media/subtitle-timing/SKILL.md"),
    ),
    (
        "mlops",
        "dataset-card",
        include_str!("../../optional-skills/mlops/dataset-card/SKILL.md"),
    ),
    (
        "mlops",
        "model-evaluation-harness",
        include_str!("../../optional-skills/mlops/model-evaluation-harness/SKILL.md"),
    ),
    (
        "mlops",
        "training-run-triage",
        include_str!("../../optional-skills/mlops/training-run-triage/SKILL.md"),
    ),
    (
        "note-taking",
        "daily-journal",
        include_str!("../../optional-skills/note-taking/daily-journal/SKILL.md"),
    ),
    (
        "note-taking",
        "linked-notes",
        include_str!("../../optional-skills/note-taking/linked-notes/SKILL.md"),
    ),
    (
        "payments",
        "payment-integration-checklist",
        include_str!("../../optional-skills/payments/payment-integration-checklist/SKILL.md"),
    ),
    (
        "productivity",
        "project-status-report",
        include_str!("../../optional-skills/productivity/project-status-report/SKILL.md"),
    ),
    (
        "productivity",
        "spreadsheet-formulas",
        include_str!("../../optional-skills/productivity/spreadsheet-formulas/SKILL.md"),
    ),
    (
        "productivity",
        "weekly-review",
        include_str!("../../optional-skills/productivity/weekly-review/SKILL.md"),
    ),
    (
        "research",
        "competitive-analysis",
        include_str!("../../optional-skills/research/competitive-analysis/SKILL.md"),
    ),
    (
        "research",
        "literature-review",
        include_str!("../../optional-skills/research/literature-review/SKILL.md"),
    ),
    (
        "research",
        "paper-summary",
        include_str!("../../optional-skills/research/paper-summary/SKILL.md"),
    ),
    (
        "security",
        "dependency-vulnerability-audit",
        include_str!("../../optional-skills/security/dependency-vulnerability-audit/SKILL.md"),
    ),
    (
        "security",
        "secret-leak-response",
        include_str!("../../optional-skills/security/secret-leak-response/SKILL.md"),
    ),
    (
        "security",
        "server-hardening-checklist",
        include_str!("../../optional-skills/security/server-hardening-checklist/SKILL.md"),
    ),
    (
        "security",
        "threat-model",
        include_str!("../../optional-skills/security/threat-model/SKILL.md"),
    ),
    (
        "smart-home",
        "home-automation-rule",
        include_str!("../../optional-skills/smart-home/home-automation-rule/SKILL.md"),
    ),
    (
        "social-media",
        "content-calendar",
        include_str!("../../optional-skills/social-media/content-calendar/SKILL.md"),
    ),
    (
        "social-media",
        "thread-from-article",
        include_str!("../../optional-skills/social-media/thread-from-article/SKILL.md"),
    ),
    (
        "software-development",
        "api-design-review",
        include_str!("../../optional-skills/software-development/api-design-review/SKILL.md"),
    ),
    (
        "software-development",
        "database-migration",
        include_str!("../../optional-skills/software-development/database-migration/SKILL.md"),
    ),
    (
        "software-development",
        "git-bisect-regression",
        include_str!("../../optional-skills/software-development/git-bisect-regression/SKILL.md"),
    ),
    (
        "software-development",
        "legacy-code-characterization",
        include_str!(
            "../../optional-skills/software-development/legacy-code-characterization/SKILL.md"
        ),
    ),
    (
        "software-development",
        "merge-conflict-resolution",
        include_str!(
            "../../optional-skills/software-development/merge-conflict-resolution/SKILL.md"
        ),
    ),
    (
        "software-development",
        "python-project-setup",
        include_str!("../../optional-skills/software-development/python-project-setup/SKILL.md"),
    ),
    (
        "software-development",
        "regex-crafting",
        include_str!("../../optional-skills/software-development/regex-crafting/SKILL.md"),
    ),
    (
        "software-development",
        "sql-query-tuning",
        include_str!("../../optional-skills/software-development/sql-query-tuning/SKILL.md"),
    ),
    (
        "software-development",
        "typescript-project-setup",
        include_str!(
            "../../optional-skills/software-development/typescript-project-setup/SKILL.md"
        ),
    ),
    (
        "web-development",
        "accessibility-audit",
        include_str!("../../optional-skills/web-development/accessibility-audit/SKILL.md"),
    ),
    (
        "web-development",
        "rest-api-client",
        include_str!("../../optional-skills/web-development/rest-api-client/SKILL.md"),
    ),
    (
        "web-development",
        "web-performance-audit",
        include_str!("../../optional-skills/web-development/web-performance-audit/SKILL.md"),
    ),
];

/// The optional skill called `name`: its category and `SKILL.md`.
pub fn optional_skill(name: &str) -> Option<(&'static str, &'static str)> {
    OPTIONAL_SKILLS
        .iter()
        .find(|(_, skill, _)| *skill == name)
        .map(|(category, _, text)| (*category, *text))
}

impl SkillStore {
    /// Install optional skill `name` into `tenant`'s global scope, enabled
    /// and trusted. A name the tenant already uses for a skill that did not
    /// come from the binary is refused; one from the binary is replaced
    /// (which is also how `skill reset` restores a shipped skill).
    pub fn install_shipped(&self, tenant: &str, name: &str) -> Result<SkillRecord, SkillError> {
        let skill_md = optional_skill(name)
            .map(|(_, text)| text)
            .or_else(|| {
                starter::STARTER_SKILLS
                    .iter()
                    .find(|(skill, _)| *skill == name)
                    .map(|(_, text)| *text)
            })
            .ok_or_else(|| refused(&format!("no skill named `{name}` ships with this release")))?;
        if let Some(existing) = self
            .list(tenant)?
            .into_iter()
            .find(|record| record.name == name && record.scope == SkillScope::Global)
        {
            if existing.source != SkillSource::Bundled {
                return Err(refused(&format!(
                    "a skill named `{name}` is already installed from elsewhere; remove it first"
                )));
            }
        }
        let bundle = SkillBundle::from_parts(skill_md, None, Vec::new())?;
        self.install(InstallInput {
            tenant,
            actor: "system",
            bundle: &bundle,
            scope: SkillScope::Global,
            signer: SkillSigner::Unsigned,
            claimed_signer: None,
            trust: SkillTrust::Trusted,
            source: SkillSource::Bundled,
            enabled: true,
            proposed_by: None,
            archive: None,
            action: "skill-shipped",
            probation: None,
            provenance: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_optional_skill_parses_follows_the_writing_rules_and_has_a_unique_name() {
        assert!(OPTIONAL_SKILLS.len() >= 40);
        let mut names = std::collections::BTreeSet::new();
        for (category, name, skill_md) in OPTIONAL_SKILLS {
            let bundle = SkillBundle::from_parts(skill_md, None, Vec::new())
                .unwrap_or_else(|error| panic!("{category}/{name}: {error}"));
            assert_eq!(bundle.manifest.name, name);
            assert!(names.insert(name), "{name} is in two categories");
            assert!(
                !starter::STARTER_SKILLS
                    .iter()
                    .any(|(starter, _)| *starter == name),
                "{name} is also a starter skill"
            );
            assert!(
                bundle.manifest.description.chars().count() <= 100,
                "{name}: description too long"
            );
            assert!(bundle.declaration.is_some(), "{name} declares its tools");
            assert_eq!(
                lint_self_written(
                    name,
                    &bundle.manifest.description,
                    &bundle.body,
                    &SkillWritingContext::default()
                ),
                Ok(()),
                "{category}/{name}"
            );
        }
    }

    #[test]
    fn a_shipped_skill_installs_trusted_and_never_takes_over_another_skill() {
        let store = SkillStore::from_store(std::sync::Arc::new(
            crate::context::SqliteContextManager::in_memory().unwrap(),
        ));
        let (_, name, _) = OPTIONAL_SKILLS[0];
        let record = store
            .install_shipped(crate::context::DEFAULT_TENANT, name)
            .unwrap();
        assert_eq!(record.source, SkillSource::Bundled);
        assert_eq!(record.trust, SkillTrust::Trusted);
        assert!(record.enabled);
        // Installing it again is a reset, not an error.
        assert!(store
            .install_shipped(crate::context::DEFAULT_TENANT, name)
            .is_ok());
        assert!(store
            .install_shipped(crate::context::DEFAULT_TENANT, "no-such-skill")
            .is_err());
    }
}
