//! `starlings flock run` — route tasks to task families, have a lead write
//! each family's skill and followers run it (see docs/FLOCK.md).
//!
//! The flock's state (families, skills, knowledge, run evidence) belongs to
//! one durable root agent, `flock-root`, working in the directory of the
//! first run; later runs from that directory reuse it, runs from any other
//! are refused. Followers work in private copies of that directory, so
//! nothing they change reaches it.

use std::sync::Arc;

use harness::flock::{Flock, FlockConfig, FlockEvent, FlockReport, FlockTask};
use harness::{HarnessConfig, InProcessKernel};
use kernel::agent::AgentKernel as _;
use kernel::config::Config;
use kernel::skills::ProbationState;
use kernel::{AgentConfig, AgentKernelImpl, Priority};
use starlings_cli::providers::{register_providers, register_role_provider};

const ROOT_NAME: &str = "flock-root";

const USAGE: &str = "\
Usage:
  starlings flock run [OPTIONS] TASK...

Route each task to a task family. A family without a usable skill gets a lead
first: read-only research into the knowledge base, then a skill with steps,
declared tools and done-checks. Followers then run the tasks with the skill
loaded, in private workspaces; an independent verifier runs the done-checks.

OPTIONS:
  --family-hint NAME         The family every task belongs to
  --followers N              Followers run at once (default 4)
  --passes K                 Verified passes before a skill on probation is
                             enabled in its own flock (default 5)
  --lead-provider P          Provider of the lead (default: [provider])
  --lead-model M             Model the lead's provider serves
  --lead-base-url URL        Endpoint of the lead's provider
  --follower-provider P      Provider of the followers (default: [provider])
  --follower-model M         Model the followers' provider serves
  --follower-base-url URL    Endpoint of the followers' provider
  --run-check-commands       Let the verifier run the skill's command and test
                             done-checks (also needs [orchestrator.verifier]
                             allow_commands, and a sandbox that runs commands:
                             [sandbox] isolation = \"process\" or
                             [sandbox.contained_commands] approve)
  --no-refine                Keep each skill's first version: no refinement
                             or retirement from scores
  --json                     Print the report as JSON
  -h, --help                 Print this help

Exit status: 0 when every run passed its done-checks, 1 when one did not or
the flock failed, 2 for bad arguments.";

/// Parsed `flock run` arguments.
#[derive(Debug, Default, PartialEq, Eq)]
struct Args {
    tasks: Vec<String>,
    family_hint: Option<String>,
    followers: Option<usize>,
    passes: Option<u32>,
    lead: Role,
    follower: Role,
    run_check_commands: bool,
    no_refine: bool,
    json: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Role {
    provider: Option<String>,
    model: Option<String>,
    base_url: Option<String>,
}

fn parse(args: &[String]) -> Result<Option<Args>, String> {
    match args.get(2).map(String::as_str) {
        Some("run") => {}
        Some("--help" | "-h" | "help") | None => return Ok(None),
        Some(other) => return Err(format!("unknown flock command '{other}'")),
    }
    let mut parsed = Args::default();
    let mut index = 3;
    while index < args.len() {
        let flag = args[index].as_str();
        let mut value = || {
            index += 1;
            args.get(index)
                .cloned()
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        match flag {
            "--family-hint" => parsed.family_hint = Some(value()?),
            "--followers" => {
                let count = value()?;
                parsed.followers = Some(count.parse().ok().filter(|count| *count > 0).ok_or_else(
                    || format!("--followers must be a positive number, not {count}"),
                )?);
            }
            "--passes" => {
                let count = value()?;
                parsed.passes = Some(
                    count
                        .parse()
                        .ok()
                        .filter(|count| *count > 0)
                        .ok_or_else(|| {
                            format!("--passes must be a positive number, not {count}")
                        })?,
                );
            }
            "--lead-provider" => parsed.lead.provider = Some(value()?),
            "--lead-model" => parsed.lead.model = Some(value()?),
            "--lead-base-url" => parsed.lead.base_url = Some(value()?),
            "--follower-provider" => parsed.follower.provider = Some(value()?),
            "--follower-model" => parsed.follower.model = Some(value()?),
            "--follower-base-url" => parsed.follower.base_url = Some(value()?),
            "--run-check-commands" => parsed.run_check_commands = true,
            "--no-refine" => parsed.no_refine = true,
            "--json" => parsed.json = true,
            "--help" | "-h" => return Ok(None),
            "--" => {
                parsed.tasks.extend(args[index + 1..].iter().cloned());
                break;
            }
            other if other.starts_with('-') => {
                return Err(format!("unrecognized option '{other}'"))
            }
            task => parsed.tasks.push(task.to_string()),
        }
        index += 1;
    }
    if parsed.tasks.iter().all(|task| task.trim().is_empty()) {
        return Err("give at least one task".into());
    }
    Ok(Some(parsed))
}

/// The flock's durable root agent, created on first use in `directory`.
/// Followers copy the root's workspace, so a run from another directory is
/// refused instead of working on the first directory's files.
async fn root(
    kernel: &AgentKernelImpl,
    config: &Config,
    directory: Option<std::path::PathBuf>,
) -> Result<kernel::AgentId, String> {
    let mut known: Vec<_> = kernel
        .agent_manager
        .list_agents(None)
        .into_iter()
        .filter(|agent| agent.name == ROOT_NAME && agent.state != kernel::AgentState::Stopped)
        .collect();
    known.sort_by_key(|agent| agent.created_at);
    if let Some(agent) = known.first() {
        let workspace = kernel
            .agent_manager
            .get_agent_config(agent.id)
            .and_then(|config| config.sandbox_config)
            .map(|sandbox| sandbox.workspace_dir);
        let real = |path: &std::path::Path| path.canonicalize().unwrap_or(path.to_path_buf());
        if let (Some(workspace), Some(directory)) = (workspace, &directory) {
            if real(&workspace) != real(directory) {
                return Err(format!(
                    "the flock's root agent works in {}, not in the current directory {}: its followers copy that directory, so run the flock there or with another data directory",
                    workspace.display(),
                    directory.display()
                ));
            }
        }
        return Ok(agent.id);
    }
    kernel
        .create_agent_full(AgentConfig {
            name: ROOT_NAME.into(),
            task: "route tasks to task families and run them".into(),
            llm_provider: config.llm_provider.clone(),
            permission_profile: config.permission_profile.clone(),
            priority: Priority::default(),
            sandbox_config: Some(starlings_cli::session::workspace_sandbox(
                kernel.sandbox_manager.default_agent_config(),
                directory,
            )),
        })
        .await
        .map(|handle| handle.id)
        .map_err(|error| format!("the flock's root agent could not be created: {error}"))
}

fn print_text(report: &FlockReport) {
    for route in &report.routes {
        println!(
            "route  {} -> {} ({}, score {}{})",
            route.task,
            route.family,
            route.via,
            route.score,
            if route.opened { ", new family" } else { "" }
        );
    }
    for event in &report.events {
        let line = match event {
            FlockEvent::FamilyOpened { family } => format!("family {family} opened"),
            FlockEvent::SkillWritten {
                family,
                skill,
                version,
                findings,
                unsourced,
                cites,
            } => format!(
                "skill  {family}: {skill} {version} written on probation ({findings} findings stored, {unsourced} without a source dropped, {cites} cited)"
            ),
            FlockEvent::Promoted {
                family,
                skill,
                version,
            } => format!("skill  {family}: {skill} {version} enabled in its flock"),
            FlockEvent::Refined {
                family,
                skill,
                from,
                reason,
            } => format!("skill  {family}: {skill} {from} refined: {reason}"),
            FlockEvent::Retired {
                family,
                skill,
                version,
                reason,
            } => format!("skill  {family}: {skill} {version} retired: {reason}"),
            FlockEvent::LeadFailed {
                family,
                error,
                skipped,
            } => format!("lead   {family}: failed ({error}); {skipped} tasks not run"),
        };
        println!("{line}");
    }
    for status in &report.families {
        println!(
            "family {}: {} {} {}; {} of the last {} runs passed ({}%), {} mean tokens, {} denied calls",
            status.family,
            status.skill.as_deref().unwrap_or("no skill"),
            status.version.as_deref().unwrap_or(""),
            match (status.state, status.passes) {
                (Some(ProbationState::Probation), Some((passes, required))) => {
                    format!("on probation ({passes} of {required} verified passes)")
                }
                (Some(ProbationState::Promoted), _) => "enabled in its flock".to_string(),
                (Some(ProbationState::Retired), _) => "retired".to_string(),
                _ => String::new(),
            },
            status.score.passes,
            status.score.runs,
            status.score.pass_percent,
            status.score.mean_tokens,
            status.score.denials,
        );
    }
    for run in &report.runs {
        let passed = run
            .checks
            .iter()
            .filter(|check| check.status == harness::docs::CheckStatus::Passed)
            .count();
        println!(
            "run    {} {} on {}: {} ({passed}/{} checks, {} tokens, {} tool calls, {} denied, {} deviations){}",
            run.skill,
            run.version,
            run.provider.as_deref().unwrap_or("?"),
            if run.passed { "passed" } else { "not passed" },
            run.checks.len(),
            run.tokens,
            run.tool_calls,
            run.denials.len(),
            run.deviations.len(),
            run.error
                .as_deref()
                .map(|error| format!(": {error}"))
                .unwrap_or_default()
        );
    }
}

/// Run the `flock` subcommand. `args` is the full process argv; this is only
/// called when `args[1] == "flock"`.
pub async fn run(args: &[String]) -> i32 {
    let parsed = match parse(args) {
        Ok(Some(parsed)) => parsed,
        Ok(None) => {
            println!("{USAGE}");
            return 0;
        }
        Err(error) => {
            eprintln!("starlings flock: {error}\n\n{USAGE}");
            return 2;
        }
    };
    match execute(parsed).await {
        Ok(report) => i32::from(!report.runs.iter().all(|run| run.passed)),
        Err(error) => {
            eprintln!("starlings flock: {error}");
            1
        }
    }
}

async fn execute(parsed: Args) -> Result<FlockReport, String> {
    let mut config =
        Config::try_load().map_err(|error| format!("failed to load configuration: {error}"))?;
    if let Some(note) = starlings_cli::providers::complete_for_run(&mut config) {
        eprintln!("{note}");
    }
    let kernel = Arc::new(
        AgentKernelImpl::from_config(&config)
            .map_err(|error| format!("failed to initialize kernel: {error}"))?,
    );
    let _runtime = kernel.start_runtime();
    register_providers(&kernel, &config);
    // Flags win; `[models] flock_lead` / `flock_follower` fill in the rest.
    let role = |id: &str, task: &str, role: &Role| {
        let (configured_provider, configured_model) = config
            .models
            .task(task)
            .map(starlings_cli::providers::split_model_spec)
            .map_or((None, None), |(provider, model)| (provider, Some(model)));
        let flagged = role.provider.is_some() || role.model.is_some();
        register_role_provider(
            &kernel,
            &config,
            id,
            role.provider
                .as_deref()
                .or(configured_provider.filter(|_| !flagged)),
            role.model
                .as_deref()
                .or(configured_model.filter(|_| role.provider.is_none())),
            role.base_url.as_deref(),
        )
    };
    let lead_provider = role("flock-lead", "flock_lead", &parsed.lead)?;
    let follower_provider = role("flock-follower", "flock_follower", &parsed.follower)?;
    let harness = HarnessConfig::from_settings(&config.orchestrator)
        .map_err(|error| format!("invalid [orchestrator] configuration: {error}"))?;
    let defaults = FlockConfig::default();
    let flock = Flock::new(
        Arc::new(InProcessKernel::new(Arc::clone(&kernel))),
        root(&kernel, &config, std::env::current_dir().ok()).await?,
        FlockConfig {
            lead_provider: Some(lead_provider),
            follower_provider: Some(follower_provider),
            required_passes: parsed.passes.unwrap_or(defaults.required_passes),
            max_parallel: parsed.followers.unwrap_or(defaults.max_parallel),
            run_check_commands: parsed.run_check_commands,
            refine: !parsed.no_refine,
            harness,
            ..defaults
        },
    );
    let tasks = parsed
        .tasks
        .into_iter()
        .filter(|task| !task.trim().is_empty())
        .map(|text| FlockTask {
            text,
            family_hint: parsed.family_hint.clone(),
        })
        .collect();
    let report = flock.run(tasks).await.map_err(|error| error.to_string())?;
    if parsed.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?
        );
    } else {
        print_text(&report);
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(text: &str) -> Vec<String> {
        std::iter::once("starlings")
            .chain(text.split_whitespace())
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn run_arguments_parse() {
        let parsed = parse(&argv(
            "flock run --family-hint notes --followers 3 --passes 2 --lead-provider anthropic --lead-model m1 --follower-provider openai-compatible --follower-base-url http://gpu:8000/v1 --follower-model qwen --run-check-commands --no-refine --json first -- --second",
        ))
        .unwrap()
        .unwrap();
        assert_eq!(parsed.tasks, ["first", "--second"]);
        assert_eq!(parsed.family_hint.as_deref(), Some("notes"));
        assert_eq!((parsed.followers, parsed.passes), (Some(3), Some(2)));
        assert_eq!(parsed.lead.provider.as_deref(), Some("anthropic"));
        assert_eq!(parsed.lead.model.as_deref(), Some("m1"));
        assert_eq!(
            parsed.follower,
            Role {
                provider: Some("openai-compatible".into()),
                model: Some("qwen".into()),
                base_url: Some("http://gpu:8000/v1".into()),
            }
        );
        assert!(parsed.json && parsed.run_check_commands && parsed.no_refine);
    }

    #[tokio::test]
    async fn the_root_agent_is_reused_in_its_directory_and_refused_elsewhere() {
        let kernel = AgentKernelImpl::new().unwrap();
        let config = Config::default();
        let (first, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let here = || Some(first.path().to_path_buf());
        let agent = root(&kernel, &config, here()).await.unwrap();
        assert_eq!(root(&kernel, &config, here()).await.unwrap(), agent);
        let error = root(&kernel, &config, Some(other.path().to_path_buf()))
            .await
            .unwrap_err();
        assert!(
            error.contains(&first.path().display().to_string()),
            "{error}"
        );
    }

    #[test]
    fn bad_arguments_are_refused() {
        for (text, why) in [
            ("flock run", "at least one task"),
            ("flock run --followers 0 t", "positive number"),
            ("flock run --passes x t", "positive number"),
            ("flock run --bogus t", "unrecognized option"),
            ("flock run t --lead-model", "needs a value"),
            ("flock walk t", "unknown flock command"),
        ] {
            let error = parse(&argv(text)).unwrap_err();
            assert!(error.contains(why), "{text}: {error}");
        }
        assert_eq!(parse(&argv("flock --help")).unwrap(), None);
        assert_eq!(parse(&argv("flock")).unwrap(), None);
    }
}
