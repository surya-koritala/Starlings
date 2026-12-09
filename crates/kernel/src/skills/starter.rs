//! The starter skill library shipped inside the `starlings` binary.
//!
//! Linux analogue: in-tree modules. They are built into the same artefact as
//! the kernel, so the binary itself is what vouches for them: they install
//! `Bundled` and trusted, without a separate signature. Like every skill they
//! grant nothing; and because they are unsigned they cannot be exported.

use super::*;

/// `(name, SKILL.md)` of every starter skill.
pub const STARTER_SKILLS: [(&str, &str); 44] = [
    (
        "write-tests",
        include_str!("../../starter-skills/write-tests/SKILL.md"),
    ),
    (
        "fix-failing-test",
        include_str!("../../starter-skills/fix-failing-test/SKILL.md"),
    ),
    (
        "debug-issue",
        include_str!("../../starter-skills/debug-issue/SKILL.md"),
    ),
    (
        "refactor-safely",
        include_str!("../../starter-skills/refactor-safely/SKILL.md"),
    ),
    (
        "code-review",
        include_str!("../../starter-skills/code-review/SKILL.md"),
    ),
    (
        "changelog-entry",
        include_str!("../../starter-skills/changelog-entry/SKILL.md"),
    ),
    (
        "release-notes",
        include_str!("../../starter-skills/release-notes/SKILL.md"),
    ),
    (
        "write-docs",
        include_str!("../../starter-skills/write-docs/SKILL.md"),
    ),
    (
        "commit-hygiene",
        include_str!("../../starter-skills/commit-hygiene/SKILL.md"),
    ),
    (
        "git-branch-workflow",
        include_str!("../../starter-skills/git-branch-workflow/SKILL.md"),
    ),
    (
        "shell-safety",
        include_str!("../../starter-skills/shell-safety/SKILL.md"),
    ),
    (
        "dependency-update",
        include_str!("../../starter-skills/dependency-update/SKILL.md"),
    ),
    (
        "performance-investigation",
        include_str!("../../starter-skills/performance-investigation/SKILL.md"),
    ),
    (
        "research-with-citations",
        include_str!("../../starter-skills/research-with-citations/SKILL.md"),
    ),
    (
        "explore-codebase",
        include_str!("../../starter-skills/explore-codebase/SKILL.md"),
    ),
    (
        "implement-feature",
        include_str!("../../starter-skills/implement-feature/SKILL.md"),
    ),
    (
        "ci-failure",
        include_str!("../../starter-skills/ci-failure/SKILL.md"),
    ),
    (
        "security-review",
        include_str!("../../starter-skills/security-review/SKILL.md"),
    ),
    (
        "pull-request-description",
        include_str!("../../starter-skills/pull-request-description/SKILL.md"),
    ),
    (
        "write-script",
        include_str!("../../starter-skills/write-script/SKILL.md"),
    ),
    (
        "analyze-tabular-data",
        include_str!("../../starter-skills/analyze-tabular-data/SKILL.md"),
    ),
    (
        "compare-options",
        include_str!("../../starter-skills/compare-options/SKILL.md"),
    ),
    (
        "draft-email",
        include_str!("../../starter-skills/draft-email/SKILL.md"),
    ),
    (
        "fact-check",
        include_str!("../../starter-skills/fact-check/SKILL.md"),
    ),
    (
        "meeting-notes",
        include_str!("../../starter-skills/meeting-notes/SKILL.md"),
    ),
    (
        "organize-files",
        include_str!("../../starter-skills/organize-files/SKILL.md"),
    ),
    (
        "plan-a-task",
        include_str!("../../starter-skills/plan-a-task/SKILL.md"),
    ),
    (
        "recurring-task",
        include_str!("../../starter-skills/recurring-task/SKILL.md"),
    ),
    (
        "summarize-document",
        include_str!("../../starter-skills/summarize-document/SKILL.md"),
    ),
    (
        "write-a-skill",
        include_str!("../../starter-skills/write-a-skill/SKILL.md"),
    ),
    (
        "compare-sources",
        include_str!("../../starter-skills/compare-sources/SKILL.md"),
    ),
    (
        "day-plan",
        include_str!("../../starter-skills/day-plan/SKILL.md"),
    ),
    (
        "email-export-triage",
        include_str!("../../starter-skills/email-export-triage/SKILL.md"),
    ),
    (
        "follow-up-sequence",
        include_str!("../../starter-skills/follow-up-sequence/SKILL.md"),
    ),
    (
        "goal-to-delegated-subtasks",
        include_str!("../../starter-skills/goal-to-delegated-subtasks/SKILL.md"),
    ),
    (
        "knowledge-note",
        include_str!("../../starter-skills/knowledge-note/SKILL.md"),
    ),
    (
        "macos-notes-tidy",
        include_str!("../../starter-skills/macos-notes-tidy/SKILL.md"),
    ),
    (
        "macos-shortcuts-run",
        include_str!("../../starter-skills/macos-shortcuts-run/SKILL.md"),
    ),
    (
        "poem-to-brief",
        include_str!("../../starter-skills/poem-to-brief/SKILL.md"),
    ),
    (
        "prioritize-task-list",
        include_str!("../../starter-skills/prioritize-task-list/SKILL.md"),
    ),
    (
        "short-story-draft",
        include_str!("../../starter-skills/short-story-draft/SKILL.md"),
    ),
    (
        "social-post-thread",
        include_str!("../../starter-skills/social-post-thread/SKILL.md"),
    ),
    (
        "title-and-tagline-ideas",
        include_str!("../../starter-skills/title-and-tagline-ideas/SKILL.md"),
    ),
    (
        "week-ahead-plan",
        include_str!("../../starter-skills/week-ahead-plan/SKILL.md"),
    ),
];

impl SkillStore {
    /// Install the starter skills `tenant` does not have yet, and upgrade the
    /// ones an earlier release installed when this release ships a newer
    /// version (keeping whether they are enabled). A name the tenant already
    /// uses for another skill is left alone, and so is a starter skill the
    /// user disabled. Returns how many records were written.
    pub fn install_starter(&self, tenant: &str) -> Result<usize, SkillError> {
        if !self.config().enabled || !self.config().starter {
            return Ok(0);
        }
        let existing = self.list(tenant)?;
        let mut written = 0;
        for (name, skill_md) in STARTER_SKILLS {
            let bundle = SkillBundle::from_parts(skill_md, None, Vec::new())?;
            let enabled = match existing.iter().find(|record| record.name == name) {
                None => true,
                Some(record)
                    if record.source == SkillSource::Bundled
                        && record.scope == SkillScope::Global
                        && record.version < bundle.version =>
                {
                    record.enabled
                }
                Some(_) => continue,
            };
            self.install(InstallInput {
                tenant,
                actor: "system",
                bundle: &bundle,
                scope: SkillScope::Global,
                signer: SkillSigner::Unsigned,
                claimed_signer: None,
                trust: SkillTrust::Trusted,
                source: SkillSource::Bundled,
                enabled,
                proposed_by: None,
                archive: None,
                action: "skill-starter",
                probation: None,
                provenance: None,
                replaces_own: false,
            })?;
            written += 1;
        }
        Ok(written)
    }
}

impl crate::AgentKernelImpl {
    /// Start-up maintenance of the local tenant's skills: install the starter
    /// library ([`SkillStore::install_starter`]) and curate self-written
    /// skills by disuse ([`SkillStore::curate`]). Entry points call it once;
    /// it asks no model. Returns the starter records written and the
    /// curation counts (stale, archived, reactivated).
    pub fn maintain_skills(&self) -> Result<(usize, (usize, usize, usize)), SkillError> {
        let store = SkillStore::from_store(self.context_manager.clone());
        let tenant = crate::context::DEFAULT_TENANT;
        let installed = store.install_starter(tenant)?;
        let curated = if store.config().curator {
            store.curate(tenant, Utc::now())?
        } else {
            (0, 0, 0)
        };
        Ok((installed, curated))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_starter_skill_parses_and_is_named_after_its_directory() {
        assert!((40..=60).contains(&STARTER_SKILLS.len()));
        for (name, skill_md) in STARTER_SKILLS {
            let bundle = SkillBundle::from_parts(skill_md, None, Vec::new())
                .unwrap_or_else(|error| panic!("{name}: {error}"));
            assert_eq!(bundle.manifest.name, name);
            assert!(
                bundle.manifest.description.chars().count() <= 100,
                "{name}: the description is listed in every prompt"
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
                "{name} follows the writing rules self-written skills follow"
            );
        }
    }
}
