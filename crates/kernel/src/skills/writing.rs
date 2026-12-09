//! Skills an agent writes for its user, their writing rules, and curation by
//! disuse.
//!
//! A background review (see `crate::context::review`) may write a skill after
//! tool-heavy turns, or patch one it wrote when a run that used it failed.
//! Such a skill is `AgentAuthored`, unsigned, untrusted and **on probation**:
//! it is enabled in the tenant's global scope, so the same user's agents can
//! load it, and loading it always restricts the turn to read-only tools and
//! the tools it declares. Only the user ends the probation (`skill trust`);
//! exporting it still needs a signature.

use super::*;

/// Largest body of a self-written skill: a procedure and its rules, not a log.
pub const MAX_SELF_WRITTEN_BODY_BYTES: usize = 8 * 1024;
/// Longest description of a self-written skill; it is listed in every prompt.
pub const MAX_SELF_WRITTEN_DESCRIPTION_CHARS: usize = 160;

/// A skill a review wants to write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelfWrittenSkill {
    /// Skill name: the class of task.
    pub name: String,
    /// When to use it, one line.
    pub description: String,
    /// The procedure and its rules.
    pub body: String,
    /// State-changing tools it uses. The kernel narrows this to the tools the
    /// reviewed run actually used.
    pub tools: Vec<String>,
}

/// What the writing rules check a self-written skill against.
#[derive(Debug, Clone, Default)]
pub struct SkillWritingContext {
    /// Words and paths that name the user's project or machine (workspace
    /// path, its directory name, the home directory). A skill must not
    /// contain them.
    pub project_terms: Vec<String>,
    /// Text of the project's convention files (`AGENTS.md`, `CLAUDE.md`). A
    /// skill points to them; it does not copy them.
    pub conventions: String,
    /// Conversation the skill was written from, recorded as provenance.
    pub conversation: Option<String>,
}

impl SkillWritingContext {
    /// The terms that name the project at `workspace` on this machine.
    pub fn for_workspace(workspace: Option<&Path>) -> Self {
        let mut terms = Vec::new();
        if let Some(workspace) = workspace {
            terms.push(workspace.to_string_lossy().into_owned());
            if let Some(name) = workspace.file_name() {
                terms.push(name.to_string_lossy().into_owned());
            }
        }
        if let Some(home) = dirs::home_dir() {
            terms.push(home.to_string_lossy().into_owned());
        }
        terms.retain(|term| term.chars().count() >= 4 && term != "/");
        Self {
            project_terms: terms,
            ..Self::default()
        }
    }
}

const NARRATIVE_PHRASES: [&str; 10] = [
    "this session",
    "in this conversation",
    "earlier today",
    "yesterday",
    "last time",
    "we tried",
    "i tried",
    "i then",
    "as discussed",
    "it turned out",
];

fn contains_word(haystack: &str, word: &str) -> bool {
    let haystack = haystack.to_lowercase();
    let word = word.to_lowercase();
    haystack.match_indices(&word).any(|(start, _)| {
        let before = haystack[..start].chars().next_back();
        let after = haystack[start + word.len()..].chars().next();
        let boundary = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric() && c != '_');
        boundary(before) && boundary(after)
    })
}

fn has_date(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.windows(10).any(|window| {
        window.iter().enumerate().all(|(index, byte)| match index {
            4 | 7 => *byte == b'-',
            _ => byte.is_ascii_digit(),
        })
    })
}

fn has_ticket_reference(text: &str) -> bool {
    text.match_indices('#').any(|(index, _)| {
        text[index + 1..]
            .chars()
            .take_while(char::is_ascii_digit)
            .count()
            >= 2
    })
}

/// Check a self-written skill against the writing rules. A skill describes a
/// class of task, never a specific project; it keeps rules, not stories; and
/// it points to the repository's own convention files instead of copying
/// them. `Err` carries the rule that was broken.
pub fn lint_self_written(
    name: &str,
    description: &str,
    body: &str,
    context: &SkillWritingContext,
) -> Result<(), String> {
    validate_skill_name(name).map_err(|error| error.to_string())?;
    if body.trim().is_empty() {
        return Err("the skill body is empty".into());
    }
    if body.len() > MAX_SELF_WRITTEN_BODY_BYTES {
        return Err(format!(
            "the body is longer than {MAX_SELF_WRITTEN_BODY_BYTES} bytes: keep the procedure and its rules, not a log"
        ));
    }
    if description.trim().is_empty()
        || description.chars().count() > MAX_SELF_WRITTEN_DESCRIPTION_CHARS
        || description.contains('\n')
    {
        return Err(format!(
            "the description must be one line of at most {MAX_SELF_WRITTEN_DESCRIPTION_CHARS} characters"
        ));
    }
    let all = format!("{name}\n{description}\n{body}");
    for term in &context.project_terms {
        let found = if term.contains(['/', '\\']) {
            all.contains(term.as_str())
        } else {
            contains_word(&all, term)
        };
        if found {
            return Err(format!(
                "it names this project or machine (`{term}`): a skill describes the class of task; project facts belong in project memory"
            ));
        }
    }
    for prefix in ["/Users/", "/home/", "C:\\Users\\"] {
        if all.contains(prefix) {
            return Err("it contains a path on this machine: describe the class of task".into());
        }
    }
    let lower = all.to_lowercase();
    if let Some(phrase) = NARRATIVE_PHRASES
        .iter()
        .find(|phrase| lower.contains(*phrase))
    {
        return Err(format!(
            "it tells a story (`{phrase}`): keep rules, each with its reason, not what happened"
        ));
    }
    if has_date(&all) || has_ticket_reference(&all) {
        return Err(
            "it cites a date or a ticket number: a rule must stand without the incident behind it"
                .into(),
        );
    }
    if !context.conventions.is_empty() {
        let copied = body
            .lines()
            .map(str::trim)
            .filter(|line| line.len() >= 60)
            .find(|line| context.conventions.contains(line));
        if let Some(line) = copied {
            let excerpt: String = line.chars().take(60).collect();
            return Err(format!(
                "it copies the project's convention files (`{excerpt}…`): point to the file instead"
            ));
        }
    }
    Ok(())
}

impl SkillStore {
    /// The `skill_manage` tool: `create` drafts a skill (as `skill_propose`);
    /// `edit`, `patch` and `delete` change or remove a skill this agent
    /// wrote. A skill someone installed, trusted or that another agent
    /// wrote is refused; an edit keeps the skill untrusted and its declared
    /// tools, so it can never widen a right. A draft the user enabled goes
    /// back to waiting for the user after an edit (`skill pending`); a
    /// skill on probation from a review stays enabled, as a review's patch
    /// does.
    pub fn tool_manage(
        &self,
        agent: AgentId,
        parameters: &serde_json::Value,
    ) -> Result<serde_json::Value, SkillError> {
        if !self.config().enabled {
            return Err(refused("skills are switched off"));
        }
        let field = |key: &str| {
            parameters
                .get(key)
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        };
        let action = field("action").ok_or_else(|| refused("`action` is required"))?;
        let name = field("name").ok_or_else(|| refused("`name` is required"))?;
        if action == "create" {
            let description = field("description")
                .ok_or_else(|| refused("`description` is required to create a skill"))?;
            let body =
                field("body").ok_or_else(|| refused("`body` is required to create a skill"))?;
            return self.tool_propose(agent, &name, &description, &body);
        }
        let tenant = self.agent_tenant(agent)?;
        let record = self
            .list(&tenant)?
            .into_iter()
            .find(|record| {
                record.name == name
                    && record.proposed_by == Some(agent)
                    && record.source == SkillSource::AgentAuthored
                    && record.trust != SkillTrust::Trusted
            })
            .ok_or_else(|| {
                refused(format!(
                    "`{name}` is not a skill this agent wrote (skills others wrote, installed or trusted cannot be changed)"
                ))
            })?;
        let scope = record.scope.clone();
        if action == "delete" {
            self.remove(&tenant, "agent", Some(&scope), &name)?;
            return Ok(serde_json::json!({"deleted": name}));
        }
        let bundle = self.bundle(&tenant, &record)?;
        let body = match action.as_str() {
            "edit" => field("body").ok_or_else(|| refused("`body` is required to edit"))?,
            "patch" => {
                let (old, new) = (
                    field("old").ok_or_else(|| refused("`old` is required to patch"))?,
                    field("new").unwrap_or_default(),
                );
                if old.is_empty() || bundle.body.matches(old.as_str()).count() != 1 {
                    return Err(refused(
                        "the text to replace must occur exactly once in the skill",
                    ));
                }
                bundle.body.replacen(old.as_str(), &new, 1)
            }
            other => {
                return Err(refused(format!(
                    "unknown action `{other}`: create, edit, patch or delete"
                )))
            }
        };
        let description = field("description").unwrap_or_else(|| record.description.clone());
        if body.trim().is_empty() || body.len() > MAX_PROPOSED_BODY_BYTES {
            return Err(refused(format!(
                "the body must be 1 to {MAX_PROPOSED_BODY_BYTES} bytes"
            )));
        }
        let mut version = record.version.clone();
        version.patch += 1;
        version.pre = semver::Prerelease::EMPTY;
        let skill = SelfWrittenSkill {
            name: name.clone(),
            description: description.trim().to_string(),
            body,
            tools: record.effective_tools(),
        };
        let bundle = self_written_bundle(&skill, version)?;
        let updated = self.install(InstallInput {
            tenant: &tenant,
            actor: "agent",
            bundle: &bundle,
            scope,
            signer: SkillSigner::Unsigned,
            claimed_signer: None,
            trust: SkillTrust::Untrusted,
            source: SkillSource::AgentAuthored,
            enabled: record.enabled && record.probation.is_some(),
            proposed_by: Some(agent),
            archive: None,
            action: "skill-manage",
            probation: record.probation.clone(),
            provenance: record.provenance.clone(),
            replaces_own: true,
        })?;
        Ok(serde_json::json!({
            "updated": updated.name,
            "version": updated.version.to_string(),
            "enabled": updated.enabled,
            "trust": "untrusted",
        }))
    }

    /// Pin skill `name` (keep it out of curation by disuse, and make it
    /// active again), or unpin it.
    pub fn set_pinned(
        &self,
        tenant: &str,
        actor: &str,
        name: &str,
        pinned: bool,
    ) -> Result<SkillRecord, SkillError> {
        self.update(tenant, actor, None, name, "skill-curator-pin", |record| {
            record.pinned = pinned;
            if pinned && record.lifecycle != SkillLifecycle::Active {
                record.lifecycle = SkillLifecycle::Active;
                record.enabled = true;
            }
        })
    }

    /// Archive skill `name` now: disabled and kept, like an archive by
    /// disuse; `skill enable` brings it back.
    pub fn archive(
        &self,
        tenant: &str,
        actor: &str,
        name: &str,
    ) -> Result<SkillRecord, SkillError> {
        self.update(
            tenant,
            actor,
            None,
            name,
            "skill-curator-archive",
            |record| {
                record.lifecycle = SkillLifecycle::Archived;
                record.enabled = false;
                record.pinned = false;
            },
        )
    }

    /// Store a skill a review wrote: global scope of `agent`'s tenant,
    /// `AgentAuthored`, unsigned, untrusted, enabled and on probation. It is
    /// refused when it breaks a writing rule or its name is already taken in
    /// the tenant.
    pub fn write_self_written(
        &self,
        agent: AgentId,
        skill: &SelfWrittenSkill,
        context: &SkillWritingContext,
    ) -> Result<SkillRecord, SkillError> {
        if !self.config().enabled {
            return Err(refused("skills are switched off"));
        }
        lint_self_written(&skill.name, &skill.description, &skill.body, context)
            .map_err(refused)?;
        let tenant = self.agent_tenant(agent)?;
        if self
            .list(&tenant)?
            .iter()
            .any(|record| record.name == skill.name)
        {
            return Err(refused(format!(
                "a skill named `{}` exists; patch the one you wrote or choose a class-level name",
                skill.name
            )));
        }
        let bundle = self_written_bundle(skill, Version::new(1, 0, 0))?;
        self.install_self_written(&tenant, agent, &bundle, context, None)
    }

    /// Patch a skill a review wrote, in place: `old` must occur exactly once
    /// in its body and is replaced by `new`. The result is a new version, on
    /// probation again. Skills a user installed, signed or trusted, and a
    /// flock's skills, are never patched this way.
    pub fn patch_self_written(
        &self,
        agent: AgentId,
        name: &str,
        old: &str,
        new: &str,
        context: &SkillWritingContext,
    ) -> Result<SkillRecord, SkillError> {
        if !self.config().enabled {
            return Err(refused("skills are switched off"));
        }
        let tenant = self.agent_tenant(agent)?;
        let record = self.get(&tenant, Some(&SkillScope::Global), name)?;
        if !record.self_written() || record.trust == SkillTrust::Trusted {
            return Err(refused(
                "only an untrusted skill an agent wrote for this user can be patched by a review",
            ));
        }
        if old.is_empty() || old == new {
            return Err(refused("the patch changes nothing"));
        }
        let bundle = self.bundle(&tenant, &record)?;
        if bundle.body.matches(old).count() != 1 {
            return Err(refused(
                "the text to replace must occur exactly once in the skill",
            ));
        }
        let body = bundle.body.replacen(old, new, 1);
        let skill = SelfWrittenSkill {
            name: record.name.clone(),
            description: record.description.clone(),
            body,
            tools: record.effective_tools(),
        };
        lint_self_written(&skill.name, &skill.description, &skill.body, context)
            .map_err(refused)?;
        let mut version = record.version.clone();
        version.patch += 1;
        version.pre = semver::Prerelease::EMPTY;
        let bundle = self_written_bundle(&skill, version)?;
        self.install_self_written(
            &tenant,
            agent,
            &bundle,
            context,
            Some((record.version.clone(), record.digest.clone())),
        )
    }

    fn install_self_written(
        &self,
        tenant: &str,
        agent: AgentId,
        bundle: &SkillBundle,
        context: &SkillWritingContext,
        previous: Option<(Version, String)>,
    ) -> Result<SkillRecord, SkillError> {
        let (previous_version, previous_digest) = previous.unzip();
        self.install(InstallInput {
            tenant,
            actor: "review",
            bundle,
            scope: SkillScope::Global,
            signer: SkillSigner::Unsigned,
            claimed_signer: None,
            trust: SkillTrust::Untrusted,
            source: SkillSource::AgentAuthored,
            enabled: true,
            proposed_by: Some(agent),
            archive: None,
            action: if previous_version.is_some() {
                "skill-self-patch"
            } else {
                "skill-self-write"
            },
            probation: Some(SkillProbation {
                state: ProbationState::Probation,
                flock: String::new(),
                required_passes: 0,
                passes: 0,
                runs: 0,
                denials: 0,
                trial_agents: Vec::new(),
                records: Vec::new(),
                reason: None,
            }),
            provenance: Some(SkillProvenance {
                family: String::new(),
                kb_entries: Vec::new(),
                runs: context.conversation.iter().cloned().collect(),
                previous_version,
                previous_digest,
            }),
            replaces_own: false,
        })
    }

    /// Record that an agent loaded `record`. A stale skill becomes active
    /// again. Failure to record is not a reason to refuse the load.
    pub(super) fn record_use(&self, tenant: &str, record: &SkillRecord) {
        let scope = record.scope.clone();
        let result = self.update(
            tenant,
            "system",
            Some(&scope),
            &record.name,
            "skill-use",
            |record| {
                record.use_count = record.use_count.saturating_add(1);
                record.last_used_at = Some(Utc::now().to_rfc3339());
                if record.lifecycle == SkillLifecycle::Stale {
                    record.lifecycle = SkillLifecycle::Active;
                }
            },
        );
        if let Err(error) = result {
            tracing::debug!(skill = %record.name, %error, "skill use was not recorded");
        }
    }

    /// Mark self-written skills stale or archived by disuse, and active again
    /// when used. A skill's clock runs from its last use, or from when it was
    /// written if it was never used. Skills a user installed, signed, trusted
    /// or that came with Starlings, and a flock's skills (their verified-pass
    /// rules decide), are never touched. Returns (stale, archived,
    /// reactivated) counts.
    pub fn curate(
        &self,
        tenant: &str,
        now: chrono::DateTime<Utc>,
    ) -> Result<(usize, usize, usize), SkillError> {
        let config = self.config();
        let stale_after = chrono::Duration::days(i64::from(config.stale_after_days));
        let archive_after = chrono::Duration::days(i64::from(config.archive_after_days));
        let mut counts = (0, 0, 0);
        for record in self.list(tenant)? {
            if !record.self_written()
                || record.trust == SkillTrust::Trusted
                || record.pinned
                || record.lifecycle == SkillLifecycle::Archived
            {
                continue;
            }
            let anchor = record
                .last_used_at
                .as_deref()
                .unwrap_or(&record.installed_at);
            let Ok(anchor) = chrono::DateTime::parse_from_rfc3339(anchor) else {
                continue;
            };
            let idle = now - anchor.with_timezone(&Utc);
            let next = if idle >= archive_after {
                SkillLifecycle::Archived
            } else if idle >= stale_after {
                SkillLifecycle::Stale
            } else {
                SkillLifecycle::Active
            };
            if next == record.lifecycle {
                continue;
            }
            match next {
                SkillLifecycle::Archived => counts.1 += 1,
                SkillLifecycle::Stale => counts.0 += 1,
                SkillLifecycle::Active => counts.2 += 1,
            }
            let scope = record.scope.clone();
            self.update(
                tenant,
                "curator",
                Some(&scope),
                &record.name,
                "skill-curate",
                |record| {
                    record.lifecycle = next;
                    if next == SkillLifecycle::Archived {
                        record.enabled = false;
                    }
                },
            )?;
        }
        Ok(counts)
    }

    /// Install a skill another agent's configuration held: unsigned,
    /// untrusted and **disabled** until the user enables it, except in open
    /// security mode, where it is enabled at once (and still labelled
    /// untrusted when loaded).
    pub fn install_imported(
        &self,
        tenant: &str,
        bundle: &SkillBundle,
    ) -> Result<SkillRecord, SkillError> {
        if self
            .list(tenant)?
            .iter()
            .any(|record| record.name == bundle.manifest.name)
        {
            return Err(refused(format!(
                "a skill named `{}` exists",
                bundle.manifest.name
            )));
        }
        self.install(InstallInput {
            tenant,
            actor: "import",
            bundle,
            scope: SkillScope::Global,
            signer: SkillSigner::Unsigned,
            claimed_signer: None,
            trust: SkillTrust::Untrusted,
            source: SkillSource::Imported,
            enabled: self.config().open,
            proposed_by: None,
            archive: None,
            action: "skill-import",
            probation: None,
            provenance: None,
            replaces_own: false,
        })
    }
}

fn self_written_bundle(
    skill: &SelfWrittenSkill,
    version: Version,
) -> Result<SkillBundle, SkillError> {
    let mut metadata = BTreeMap::new();
    metadata.insert("version".to_string(), version.to_string());
    let manifest = SkillManifest {
        name: skill.name.clone(),
        description: skill.description.trim().to_string(),
        metadata,
        starlings: Some(
            SkillDeclaration {
                tools: skill.tools.clone(),
                ..SkillDeclaration::default()
            }
            .normalized()?,
        ),
        ..SkillManifest::default()
    };
    manifest.validate()?;
    SkillBundle::from_parts(&render_skill_md(&manifest, &skill.body), None, Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> SkillWritingContext {
        SkillWritingContext {
            project_terms: vec!["/work/acme-billing".into(), "acme-billing".into()],
            conventions: "Commit messages follow Conventional Commits and end with a sign-off line for every author.".into(),
            conversation: None,
        }
    }

    #[test]
    fn writing_rules_refuse_project_facts_stories_and_copied_conventions() {
        let ok = "1. Run the narrowest failing test first.\n2. Read the error before editing.\n\nPitfalls:\n- Do not widen a fix past the failing case: a broad change hides the cause.";
        assert_eq!(
            lint_self_written("fix-failing-test", "Fix a failing test.", ok, &context()),
            Ok(())
        );
        let project = lint_self_written(
            "fix-failing-test",
            "Fix a failing test.",
            "Run cargo test in acme-billing first.",
            &context(),
        );
        assert!(project.unwrap_err().contains("names this project"));
        let path = lint_self_written(
            "fix-failing-test",
            "Fix a failing test.",
            "Open /home/someone/notes.txt",
            &context(),
        );
        assert!(path.unwrap_err().contains("path on this machine"));
        let story = lint_self_written(
            "fix-failing-test",
            "Fix a failing test.",
            "In this session we tried three fixes.",
            &context(),
        );
        assert!(story.unwrap_err().contains("tells a story"));
        let ticket = lint_self_written(
            "fix-failing-test",
            "Fix a failing test.",
            "Fixed in #1234 on 2026-12-01.",
            &context(),
        );
        assert!(ticket.unwrap_err().contains("date or a ticket"));
        let copied = lint_self_written(
            "commit-changes",
            "Commit a change.",
            "Commit messages follow Conventional Commits and end with a sign-off line for every author.",
            &context(),
        );
        assert!(copied.unwrap_err().contains("point to the file"));
        assert!(lint_self_written("x", "", ok, &context()).is_err());
        assert!(lint_self_written(
            "fix-failing-test",
            "Fix.",
            &"a".repeat(MAX_SELF_WRITTEN_BODY_BYTES + 1),
            &context()
        )
        .is_err());
        // A project word inside another word is not a match.
        let mut words = context();
        words.project_terms = vec!["test".into()];
        assert!(lint_self_written("lint-code", "Lint.", "Run the tester.", &words).is_ok());
    }
}
