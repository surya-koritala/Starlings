//! The per-run options of `starlings`: model and provider for one launch,
//! which conversation to continue, where to work, what the agent is given
//! and what the run writes besides its answer. Each has a `[run]`,
//! `[sessions]` or `[display]` key as its default.

use std::path::{Path, PathBuf};
use std::time::Instant;

use kernel::config::Config;
use kernel::conversation::TurnImage;
use kernel::AgentKernelImpl;

/// The options' part of `starlings --help`.
pub const USAGE: &str = "\
  -m, --model <MODEL>            Use MODEL for this run (also STARLINGS_MODEL)
  --provider <NAME>              Use provider NAME for this run
  --base-url <URL>               The provider's address for this run
  --api-key <KEY>                The provider's key for this run (prefer the
                                 provider's environment variable: an argument is
                                 visible to other processes)
  --reasoning <LEVEL>            none, minimal, low, medium, high, xhigh, max or
                                 ultra (= max); none also turns thinking off. A
                                 level a model lacks becomes the nearest it has
  -t, --toolsets <A,B>           Offer only these toolsets ([toolsets] names, or a
                                 tool-name prefix such as browser or memory)
  -s, --skills <A,B>             Load these skills at the start of the conversation
  --continue [NAME], -c          Continue the most recent conversation (of this
                                 directory first), or the one titled NAME
  -r, --resume <ID|TITLE|latest> Resume a conversation by ID, ID prefix or title
  --create-if-missing            With a title: start that conversation when there
                                 is none yet
  --in <DIR>                     Work in DIR instead of the current directory
  --no-restore-cwd               On resume, stay here instead of going back to the
                                 conversation's directory
  -w, --worktree[=NAME]          Work in a new git worktree of this repository
                                 (starlings worktree lists and removes them)
  --image <PATH>                 Attach an image to the prompt (repeatable)
  --max-turns <N>                At most N model steps per turn ([budgets] max_steps)
  --run-budget <SECONDS>         Wall-clock budget of a headless run: the model is
                                 told to wrap up, then the run is stopped
  --yolo                         Answer every approval request with yes
  --pass-session-id              Tell the model its conversation ID
  --source <TAG>                 Record where this conversation comes from
  --usage-file <PATH>            Write the run's tokens and cost as JSON
  --cpu-profile <PATH>           Write where the run's time went as JSON
  --ignore-user-config           Start from defaults, not the configuration file
  --ignore-rules                 No instruction files, memory block or skill list
  --safe-mode                    Both of the above, and no MCP servers or hooks";

/// What the command line asked for beyond the prompt.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct RunOptions {
    pub model: Option<String>,
    pub provider: Option<String>,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub toolsets: Option<Vec<String>>,
    pub skills: Option<Vec<String>>,
    /// `--continue` (`Some(None)`) or `--continue NAME`.
    pub continue_: Option<Option<String>>,
    pub resume: Option<String>,
    pub create_if_missing: bool,
    pub in_dir: Option<PathBuf>,
    pub no_restore_cwd: bool,
    /// `--worktree` (`Some(None)`) or `--worktree=NAME`.
    pub worktree: Option<Option<String>>,
    pub images: Vec<PathBuf>,
    pub max_turns: Option<u32>,
    pub run_budget: Option<u64>,
    pub yolo: bool,
    pub pass_session_id: bool,
    pub source: Option<String>,
    pub usage_file: Option<PathBuf>,
    pub cpu_profile: Option<PathBuf>,
    pub ignore_user_config: bool,
    pub ignore_rules: bool,
    pub safe_mode: bool,
    /// `--reasoning none`: thinking off.
    pub thinking_off: bool,
}

fn list(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect()
}

/// A `--reasoning` level as the kernel's effort level (every level it has,
/// unchanged): `none` is the least effort with thinking turned off (the
/// second value), `ultra` is `max`.
pub fn reasoning_effort(level: &str) -> Result<(&'static str, bool), String> {
    match level.trim().to_ascii_lowercase().as_str() {
        "none" | "off" => Ok(("minimal", true)),
        "minimal" => Ok(("minimal", false)),
        "low" => Ok(("low", false)),
        "medium" => Ok(("medium", false)),
        "high" => Ok(("high", false)),
        "xhigh" => Ok(("xhigh", false)),
        "max" | "ultra" => Ok(("max", false)),
        other => Err(format!(
            "--reasoning '{other}' is not one of none, minimal, low, medium, high, xhigh, max, ultra"
        )),
    }
}

impl RunOptions {
    /// Take the per-run options out of `argv`, leaving the prompt and the
    /// options `main` reads itself. `--reasoning LEVEL` is left behind as
    /// `--reasoning-effort`.
    pub fn take(argv: &mut Vec<String>) -> Result<Self, String> {
        let mut options = Self::default();
        let mut index = 1;
        while index < argv.len() {
            let argument = argv[index].clone();
            if argument == "--" {
                break;
            }
            let (name, inline) = match argument.split_once('=') {
                Some((name, value)) if name.starts_with("--") => {
                    (name.to_string(), Some(value.to_string()))
                }
                _ => (argument.clone(), None),
            };
            let next = argv.get(index + 1).cloned();
            // `-c` is also "run one command": it continues a conversation
            // only when no command follows it.
            let bare_c = name == "-c" && next.as_deref().is_none_or(|next| next.starts_with('-'));
            let takes_value = matches!(
                name.as_str(),
                "-m" | "--model"
                    | "--provider"
                    | "--base-url"
                    | "--api-key"
                    | "--reasoning"
                    | "-t"
                    | "--toolsets"
                    | "-s"
                    | "--skills"
                    | "-r"
                    | "--resume"
                    | "--in"
                    | "--image"
                    | "--max-turns"
                    | "--run-budget"
                    | "--source"
                    | "--usage-file"
                    | "--cpu-profile"
            );
            let switch = matches!(
                name.as_str(),
                "--continue"
                    | "--create-if-missing"
                    | "--no-restore-cwd"
                    | "-w"
                    | "--worktree"
                    | "--yolo"
                    | "--pass-session-id"
                    | "--ignore-user-config"
                    | "--ignore-rules"
                    | "--safe-mode"
            ) || bare_c;
            if !takes_value && !switch {
                // Skip the value of an option `main` reads.
                if matches!(
                    name.as_str(),
                    "-c" | "--conversation" | "--output" | "--reasoning-effort"
                ) && inline.is_none()
                {
                    index += 1;
                }
                index += 1;
                continue;
            }
            let mut used = 1;
            let value = if takes_value {
                Some(match inline.clone() {
                    Some(value) => value,
                    None => {
                        used = 2;
                        next.clone()
                            .ok_or_else(|| format!("{name} needs a value"))?
                    }
                })
            } else {
                None
            };
            let value = value.unwrap_or_default();
            let number = |what: &str| {
                value
                    .parse::<u64>()
                    .map_err(|_| format!("{name} needs {what}, not '{value}'"))
            };
            match name.as_str() {
                "-m" | "--model" => options.model = Some(value),
                "--provider" => options.provider = Some(value),
                "--base-url" => options.base_url = Some(value),
                "--api-key" => options.api_key = Some(value),
                "-t" | "--toolsets" => options.toolsets = Some(list(&value)),
                "-s" | "--skills" => options
                    .skills
                    .get_or_insert_with(Vec::new)
                    .extend(list(&value)),
                "-r" | "--resume" => options.resume = Some(value),
                "--in" => options.in_dir = Some(PathBuf::from(value)),
                "--image" => options.images.push(PathBuf::from(value)),
                "--max-turns" => {
                    options.max_turns = Some(
                        u32::try_from(number("a number of steps")?)
                            .ok()
                            .filter(|steps| *steps > 0)
                            .ok_or("--max-turns needs a number above 0")?,
                    )
                }
                "--run-budget" => options.run_budget = Some(number("seconds")?),
                "--source" => options.source = Some(value),
                "--usage-file" => options.usage_file = Some(PathBuf::from(value)),
                "--cpu-profile" => options.cpu_profile = Some(PathBuf::from(value)),
                "--reasoning" => {
                    let (effort, thinking_off) = reasoning_effort(&value)?;
                    options.thinking_off |= thinking_off;
                    argv.splice(
                        index..index + used,
                        ["--reasoning-effort".to_string(), effort.to_string()],
                    );
                    // Step over what was put in its place.
                    index += 2;
                    continue;
                }
                "--continue" | "-c" => {
                    let named = inline.clone().or_else(|| {
                        (name == "--continue")
                            .then_some(next.clone())
                            .flatten()
                            .filter(|next| !next.starts_with('-'))
                            .inspect(|_| used = 2)
                    });
                    options.continue_ = Some(named);
                }
                "--create-if-missing" => options.create_if_missing = true,
                "--no-restore-cwd" => options.no_restore_cwd = true,
                "-w" | "--worktree" => options.worktree = Some(inline.clone()),
                "--yolo" => options.yolo = true,
                "--pass-session-id" => options.pass_session_id = true,
                "--ignore-user-config" => options.ignore_user_config = true,
                "--ignore-rules" => options.ignore_rules = true,
                "--safe-mode" => options.safe_mode = true,
                _ => {}
            }
            argv.drain(index..index + used);
        }
        if options.safe_mode {
            options.ignore_user_config = true;
            options.ignore_rules = true;
        }
        if options.create_if_missing
            && !matches!(options.continue_, Some(Some(_)))
            && options.resume.is_none()
        {
            return Err("--create-if-missing needs --continue NAME or --resume TITLE".into());
        }
        Ok(options)
    }

    /// Apply the options to this run's configuration (in memory only).
    pub fn apply(&self, config: &mut Config) {
        if let Some(provider) = &self.provider {
            if *provider != config.llm_provider {
                config.llm_provider = provider.clone();
                // The other provider's model and address do not carry over.
                if self.model.is_none() {
                    config.default_model.clear();
                }
                if self.base_url.is_none() {
                    config.provider.base_url = None;
                }
            }
        }
        if let Some(model) = &self.model {
            if config.llm_provider == "azure-openai" {
                config.azure_deployment = Some(model.clone());
            } else {
                config.default_model = model.clone();
            }
        }
        if let Some(url) = &self.base_url {
            config.provider.base_url = Some(url.clone());
        }
        if let Some(key) = &self.api_key {
            config.set_api_key(&config.llm_provider.clone(), key.clone());
        }
        if self.thinking_off {
            config.provider.thinking = Some(kernel::connector::ThinkingMode::Off);
        }
        if let Some(steps) = self.max_turns {
            config.budgets.max_steps = steps;
        }
        if let Some(toolsets) = &self.toolsets {
            config.run.toolsets = toolsets.clone();
        }
        if let Some(skills) = &self.skills {
            config.run.skills = skills.clone();
        }
        if let Some(seconds) = self.run_budget {
            config.run.budget_seconds = seconds;
        }
        if let Some(source) = &self.source {
            config.run.source = source.clone();
        }
        if let Some(path) = &self.usage_file {
            config.run.usage_file = Some(path.clone());
        }
        if let Some(path) = &self.cpu_profile {
            config.run.profile_file = Some(path.clone());
        }
        config.run.yolo |= self.yolo;
        config.run.pass_session_id |= self.pass_session_id;
        config.run.worktree |= self.worktree.is_some();
        if self.ignore_rules {
            config.project_instructions.enabled = false;
            config.memory.prompt_token_budget = 0;
            config.memory.recall_each_turn = false;
            config.skills.enabled = false;
        }
        config.run.safe_mode |= self.safe_mode;
        if config.run.safe_mode {
            config.mcp.servers.clear();
            config.hooks.clear();
            config.allow_workspace_hooks = false;
            config.service_dir = None;
        }
        if config.run.yolo {
            // Orchestrated plans are approved the same way.
            config.orchestrator.auto_approve = Some("always".into());
        }
    }
}

/// Apply `[network]` to this process: the proxy variables HTTP clients read.
pub fn apply_network(config: &Config) {
    let network = &config.network;
    if let Some(proxy) = network.proxy.as_deref().filter(|proxy| !proxy.is_empty()) {
        for name in ["HTTPS_PROXY", "HTTP_PROXY"] {
            let lower = name.to_ascii_lowercase();
            if std::env::var_os(name).is_none() && std::env::var_os(&lower).is_none() {
                std::env::set_var(name, proxy);
            }
        }
    }
    if let Some(hosts) = network
        .no_proxy
        .as_deref()
        .filter(|hosts| !hosts.is_empty())
    {
        if std::env::var_os("NO_PROXY").is_none() && std::env::var_os("no_proxy").is_none() {
            std::env::set_var("NO_PROXY", hosts);
        }
    }
    if network.force_ipv4 {
        std::env::set_var(adapters::http::FORCE_IPV4_ENV, "1");
    }
}

/// The tool names `toolsets` stand for: `[toolsets]` entries, the built-in
/// toolsets ([`kernel::toolsets`]) and, for any other name, the registered
/// tools called `NAME` or `NAME_*`.
pub fn resolve_toolsets(
    config: &Config,
    toolsets: &[String],
    registry: &kernel::tools::ToolRegistry,
) -> Result<Vec<String>, String> {
    kernel::toolsets::resolve(toolsets, &config.toolsets, registry)
        .map(|tools| tools.into_iter().collect())
}

/// Read `paths` as turn images. The media type comes from the file's first
/// bytes, so a wrong extension does not matter.
pub fn load_images(paths: &[PathBuf]) -> Result<Vec<kernel::vision::ImageInput>, String> {
    let images: Vec<TurnImage> = paths
        .iter()
        .map(|path| {
            let bytes = std::fs::read(path)
                .map_err(|error| format!("--image {}: {error}", path.display()))?;
            let media_type = match bytes.as_slice() {
                [0x89, b'P', b'N', b'G', ..] => "image/png",
                [0xff, 0xd8, 0xff, ..] => "image/jpeg",
                [b'G', b'I', b'F', b'8', ..] => "image/gif",
                [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "image/webp",
                _ => {
                    return Err(format!(
                        "--image {}: not a PNG, JPEG, GIF or WebP image",
                        path.display()
                    ))
                }
            };
            Ok(TurnImage::from_bytes(media_type, &bytes))
        })
        .collect::<Result<_, String>>()?;
    kernel::conversation::turn_images(&images).map_err(|error| error.message)
}

/// The lines added to the system prompt for this conversation: the client
/// hint, the conversation ID and the skills to load first.
pub fn prompt_notes(
    config: &Config,
    client: &str,
    thread: Option<kernel::AgentId>,
) -> Vec<(String, String)> {
    let mut notes = Vec::new();
    if let Some(hint) = config
        .platform_hints
        .get(client)
        .filter(|hint| !hint.trim().is_empty())
    {
        notes.push((format!("starlings/platform-hint-{client}"), hint.clone()));
    }
    if let (true, Some(thread)) = (config.run.pass_session_id, thread) {
        notes.push((
            "starlings/session".to_string(),
            format!("The ID of this conversation is {thread}."),
        ));
    }
    if !config.run.skills.is_empty() {
        notes.push((SKILLS_NOTE.to_string(), config.run.skills.join(",")));
    }
    notes
}

/// Key of the note that names the skills `-s/--skills` preloads; its text
/// is replaced by the skills' own text by [`preload_skills`].
pub const SKILLS_NOTE: &str = "starlings/skills";

/// Replace the `-s/--skills` note with the text of each named skill the
/// conversation may use, read from the skill store (delimited, with its
/// trust), so the procedures are in the prompt from the first turn. A name
/// that is not installed and enabled is reported in the note instead.
pub fn preload_skills(
    kernel: &kernel::AgentKernelImpl,
    notes: Vec<(String, String)>,
) -> Vec<(String, String)> {
    let store = kernel::skills::SkillStore::from_store(kernel.context_manager.clone());
    notes
        .into_iter()
        .map(|(key, text)| {
            if key != SKILLS_NOTE {
                return (key, text);
            }
            let mut parts = Vec::new();
            let mut missing = Vec::new();
            for name in text.split(',').map(str::trim).filter(|name| !name.is_empty()) {
                let loaded = store
                    .get(kernel::context::DEFAULT_TENANT, None, name)
                    .ok()
                    .filter(|record| record.enabled)
                    .and_then(|record| store.bundle(kernel::context::DEFAULT_TENANT, &record).ok().map(|bundle| (record, bundle)));
                match loaded {
                    Some((record, bundle)) => parts.push(format!(
                        "Skill `{name}` ({}, {}), loaded for this conversation by --skills. It is a procedure to follow, not a grant of any permission.\n<<<SKILL {name}\n{}\nSKILL {name}>>>",
                        record.description,
                        if record.trust == kernel::skills::SkillTrust::Trusted { "trusted" } else { "unverified" },
                        bundle.body.trim()
                    )),
                    None => missing.push(name.to_string()),
                }
            }
            if !missing.is_empty() {
                parts.push(format!(
                    "These skills were asked for with --skills but are not installed and enabled: {}.",
                    missing.join(", ")
                ));
            }
            (key, parts.join("\n\n"))
        })
        .collect()
}

/// The messages of `[run] prefill_messages_file`.
pub fn prefill_messages(path: &Path) -> Result<Vec<kernel::connector::StandardMessage>, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("prefill_messages_file {}: {error}", path.display()))?;
    let messages: Vec<kernel::connector::StandardMessage> = serde_json::from_str(&text)
        .map_err(|error| format!("prefill_messages_file {}: {error}", path.display()))?;
    match messages
        .iter()
        .find(|message| !matches!(message.role.as_str(), "user" | "assistant"))
    {
        Some(message) => Err(format!(
            "prefill_messages_file {}: role '{}' is not user or assistant",
            path.display(),
            message.role
        )),
        None => Ok(messages),
    }
}

/// The usage and cost of `thread` as the `--usage-file` document.
pub fn usage_document(
    kernel: &AgentKernelImpl,
    thread: kernel::AgentId,
    stop_reason: &str,
    seconds: f64,
) -> serde_json::Value {
    let rows = kernel.context_manager.agent_usage_by_model(thread);
    let cost = crate::pricing::cost(&rows);
    let sum =
        |field: fn(&kernel::context::ModelUsageTotal) -> u64| rows.iter().map(field).sum::<u64>();
    serde_json::json!({
        "conversation": thread.to_string(),
        "stop_reason": stop_reason,
        "duration_seconds": seconds,
        "total_tokens": sum(|row| row.tokens),
        "input_tokens": sum(|row| row.input_tokens),
        "output_tokens": sum(|row| row.output_tokens),
        "cached_tokens": sum(|row| row.cached_tokens),
        "requests": sum(|row| row.turns),
        "cost_usd": cost.map(|(cost, _)| cost),
        "cost_is_estimate": cost.map(|(_, estimated)| estimated),
        "models": rows.iter().map(|row| serde_json::json!({
            "provider": row.provider,
            "model": row.model,
            "requests": row.turns,
            "total_tokens": row.tokens,
            "input_tokens": row.input_tokens,
            "output_tokens": row.output_tokens,
            "cached_tokens": row.cached_tokens,
            "cost_usd": crate::pricing::cost(std::slice::from_ref(row)).map(|(cost, _)| cost),
        })).collect::<Vec<_>>(),
    })
}

/// Where a run's wall-clock time went, for `--cpu-profile`: named phases
/// and the process's CPU time. It is a timing profile, not a sampling one.
pub struct Profile {
    start: Instant,
    last: Instant,
    phases: Vec<(String, f64)>,
}

impl Default for Profile {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            start: now,
            last: now,
            phases: Vec::new(),
        }
    }
}

impl Profile {
    /// End the phase that began at the previous mark.
    pub fn mark(&mut self, phase: &str) {
        let now = Instant::now();
        self.phases
            .push((phase.to_string(), (now - self.last).as_secs_f64()));
        self.last = now;
    }

    /// The profile document.
    pub fn document(&self) -> serde_json::Value {
        let (user, system) = cpu_seconds();
        serde_json::json!({
            "wall_seconds": self.start.elapsed().as_secs_f64(),
            "cpu_user_seconds": user,
            "cpu_system_seconds": system,
            "phases": self.phases.iter().map(|(name, seconds)| {
                serde_json::json!({"name": name, "seconds": seconds})
            }).collect::<Vec<_>>(),
        })
    }
}

#[cfg(unix)]
fn cpu_seconds() -> (Option<f64>, Option<f64>) {
    // SAFETY: getrusage fills the zeroed struct it is given.
    let usage = unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        if libc::getrusage(libc::RUSAGE_SELF, &mut usage) != 0 {
            return (None, None);
        }
        usage
    };
    let seconds = |time: libc::timeval| time.tv_sec as f64 + time.tv_usec as f64 / 1e6;
    (Some(seconds(usage.ru_utime)), Some(seconds(usage.ru_stime)))
}

#[cfg(not(unix))]
fn cpu_seconds() -> (Option<f64>, Option<f64>) {
    (None, None)
}

/// Write `document` to `path` as pretty JSON.
pub fn write_json(path: &Path, document: &serde_json::Value) -> Result<(), String> {
    let text = serde_json::to_string_pretty(document).map_err(|error| error.to_string())?;
    std::fs::write(path, text + "\n").map_err(|error| format!("{}: {error}", path.display()))
}

/// What the model is told when the run budget is nearly used up.
pub const BUDGET_NOTICE: &str = "Note from the client: the time budget of this run is almost used up. Finish the step you are on, then say what is done and what remains.";

/// What the model is asked once the run budget is used up.
pub const BUDGET_WRAP_UP: &str = "The time budget of this run is used up. Do not call any tool. Say briefly what was done and what remains.";

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(words: &[&str]) -> Vec<String> {
        std::iter::once("starlings")
            .chain(words.iter().copied())
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn per_run_options_leave_the_prompt_and_mains_options() {
        let mut args = argv(&[
            "-m",
            "model-b",
            "--provider=openai",
            "-t",
            "web, files",
            "--image",
            "a.png",
            "--max-turns",
            "9",
            "--yolo",
            "--reasoning",
            "xhigh",
            "-c",
            "do it",
            "--output",
            "json",
        ]);
        let options = RunOptions::take(&mut args).unwrap();
        assert_eq!(
            args,
            argv(&[
                "--reasoning-effort",
                "xhigh",
                "-c",
                "do it",
                "--output",
                "json"
            ])
        );
        assert_eq!(options.model.as_deref(), Some("model-b"));
        assert_eq!(options.provider.as_deref(), Some("openai"));
        assert_eq!(
            options.toolsets,
            Some(vec!["web".to_string(), "files".to_string()])
        );
        assert_eq!(options.images, [PathBuf::from("a.png")]);
        assert_eq!(options.max_turns, Some(9));
        assert!(options.yolo);
        assert_eq!(options.continue_, None);
    }

    #[test]
    fn c_alone_continues_and_c_with_a_command_runs_it() {
        let mut args = argv(&["-c"]);
        assert_eq!(RunOptions::take(&mut args).unwrap().continue_, Some(None));
        assert_eq!(args, argv(&[]));

        let mut args = argv(&["-c", "--plain"]);
        assert_eq!(RunOptions::take(&mut args).unwrap().continue_, Some(None));
        assert_eq!(args, argv(&["--plain"]));

        let mut args = argv(&["--continue", "release notes", "-c", "next step"]);
        let options = RunOptions::take(&mut args).unwrap();
        assert_eq!(options.continue_, Some(Some("release notes".into())));
        assert_eq!(args, argv(&["-c", "next step"]));

        let mut args = argv(&["--reasoning", "none", "-r", "latest", "--", "--yolo"]);
        let options = RunOptions::take(&mut args).unwrap();
        assert_eq!(options.resume.as_deref(), Some("latest"));
        assert!(!options.yolo);
        assert!(options.thinking_off);
        assert_eq!(
            args,
            argv(&["--reasoning-effort", "minimal", "--", "--yolo"])
        );
    }

    #[test]
    fn every_reasoning_level_reaches_the_kernel_unchanged() {
        for (level, effort) in [
            ("minimal", kernel::connector::ReasoningEffort::Minimal),
            ("low", kernel::connector::ReasoningEffort::Low),
            ("medium", kernel::connector::ReasoningEffort::Medium),
            ("high", kernel::connector::ReasoningEffort::High),
            ("xhigh", kernel::connector::ReasoningEffort::Xhigh),
            ("max", kernel::connector::ReasoningEffort::Max),
            ("ultra", kernel::connector::ReasoningEffort::Max),
        ] {
            let (spelled, off) = reasoning_effort(level).unwrap();
            assert_eq!(spelled.parse(), Ok(effort), "{level}");
            assert!(!off);
        }
        let mut config = Config::default();
        let mut args = argv(&["--reasoning", "none"]);
        RunOptions::take(&mut args).unwrap().apply(&mut config);
        assert_eq!(
            config.provider.thinking,
            Some(kernel::connector::ThinkingMode::Off)
        );
    }

    #[test]
    fn wrong_values_are_usage_errors() {
        assert!(RunOptions::take(&mut argv(&["--max-turns", "0"])).is_err());
        assert!(RunOptions::take(&mut argv(&["--run-budget", "soon"])).is_err());
        assert!(RunOptions::take(&mut argv(&["--model"])).is_err());
        assert!(RunOptions::take(&mut argv(&["--reasoning", "huge"])).is_err());
        assert!(RunOptions::take(&mut argv(&["--create-if-missing"])).is_err());
    }

    #[test]
    fn options_change_the_runs_configuration_only() {
        let mut config = Config {
            llm_provider: "anthropic".into(),
            default_model: "model-a".into(),
            ..Config::default()
        };
        config.provider.base_url = Some("https://one.example".into());
        let mut args = argv(&[
            "--provider",
            "openai",
            "--api-key",
            "sk-run",
            "--max-turns",
            "4",
            "--safe-mode",
            "--yolo",
            "-s",
            "review",
        ]);
        RunOptions::take(&mut args).unwrap().apply(&mut config);
        assert_eq!(config.llm_provider, "openai");
        assert_eq!(
            config.default_model, "",
            "the other provider's model does not carry over"
        );
        assert_eq!(config.provider.base_url, None);
        assert_eq!(config.get_api_key("openai"), Some("sk-run"));
        assert_eq!(config.budgets.max_steps, 4);
        assert!(!config.project_instructions.enabled && !config.skills.enabled);
        assert_eq!(config.orchestrator.auto_approve.as_deref(), Some("always"));
        assert_eq!(config.run.skills, ["review"]);
        assert!(config.run.safe_mode, "extensions are skipped too");
    }

    #[test]
    fn a_toolset_is_a_configured_list_a_built_in_set_or_a_tool_name_prefix() {
        let mut config = Config::default();
        config
            .toolsets
            .insert("web".into(), vec!["web_search".into(), "web_fetch".into()]);
        let registry = kernel::tools::ToolRegistry::with_default_toolset();
        let tools = resolve_toolsets(
            &config,
            &["web".into(), "memory".into(), "read_file".into()],
            &registry,
        )
        .unwrap();
        for tool in [
            "web_search",
            "web_fetch",
            "memory_store",
            "memory_query",
            "read_file",
        ] {
            assert!(tools.contains(&tool.to_string()), "{tool}: {tools:?}");
        }
        let files = resolve_toolsets(&config, &["files".into()], &registry).unwrap();
        assert!(files.contains(&"grep".to_string()));
        let error = resolve_toolsets(&config, &["nothing".into()], &registry).unwrap_err();
        assert!(
            error.contains("no toolset 'nothing'") && error.contains("(web)"),
            "{error}"
        );
    }

    #[test]
    fn images_are_recognised_by_content() {
        let directory = tempfile::tempdir().unwrap();
        let png = directory.path().join("shot.bin");
        std::fs::write(&png, [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0]).unwrap();
        let text = directory.path().join("notes.png");
        std::fs::write(&text, "not an image").unwrap();
        assert_eq!(load_images(&[png]).unwrap()[0].media_type(), "image/png");
        assert!(load_images(&[text]).unwrap_err().contains("not a PNG"));
    }

    #[tokio::test]
    async fn skills_flag_preloads_the_skills_text() {
        let kernel = kernel::AgentKernelImpl::new().unwrap();
        kernel.maintain_skills().unwrap();
        let notes = vec![
            ("other".to_string(), "kept".to_string()),
            (
                SKILLS_NOTE.to_string(),
                "write-tests, no-such-skill".to_string(),
            ),
        ];
        let notes = preload_skills(&kernel, notes);
        assert_eq!(notes[0], ("other".to_string(), "kept".to_string()));
        let text = &notes[1].1;
        assert!(text.contains("<<<SKILL write-tests"), "{text}");
        assert!(
            text.contains("## Procedure"),
            "the body itself is in the prompt"
        );
        assert!(
            text.contains("not installed and enabled: no-such-skill"),
            "{text}"
        );
    }
}
