//! `starlings project`, `verify`, `clipboard`, `checkpoints` and `tools`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use kernel::config::Config;
use serde::{Deserialize, Serialize};

fn fail(error: impl std::fmt::Display) -> i32 {
    eprintln!("starlings: {error}");
    1
}

fn words(args: &[String]) -> Vec<&str> {
    args.iter()
        .map(String::as_str)
        .filter(|argument| !argument.starts_with("--"))
        .collect()
}

// ─── Projects ────────────────────────────────────────────────────────────────

/// Named directories: `projects.toml` beside the configuration.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Projects {
    /// The project `--in @` stands for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
    #[serde(default)]
    pub projects: BTreeMap<String, PathBuf>,
}

impl Projects {
    fn file() -> PathBuf {
        kernel::config::config_file_path().with_file_name("projects.toml")
    }

    pub fn load_from(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        std::fs::write(
            path,
            toml::to_string_pretty(self).map_err(|error| error.to_string())?,
        )
        .map_err(|error| format!("{}: {error}", path.display()))
    }

    /// The directory of `name` (the project in use for an empty name).
    pub fn path(&self, name: &str) -> Option<PathBuf> {
        let name = if name.is_empty() {
            self.current.as_deref()?
        } else {
            name
        };
        self.projects.get(name).cloned()
    }

    pub fn create(&mut self, name: &str, directory: &Path) -> Result<PathBuf, String> {
        kernel::config::validate_profile_name(name)
            .map_err(|error| error.replace("profile", "project"))?;
        let directory = directory
            .canonicalize()
            .map_err(|error| format!("{}: {error}", directory.display()))?;
        if !directory.is_dir() {
            return Err(format!("{} is not a directory", directory.display()));
        }
        self.projects.insert(name.to_string(), directory.clone());
        Ok(directory)
    }

    pub fn select(&mut self, name: &str) -> Result<PathBuf, String> {
        let path = self
            .projects
            .get(name)
            .cloned()
            .ok_or_else(|| format!("there is no project '{name}' (starlings project ls)"))?;
        self.current = Some(name.to_string());
        Ok(path)
    }

    pub fn remove(&mut self, name: &str) -> bool {
        if self.current.as_deref() == Some(name) {
            self.current = None;
        }
        self.projects.remove(name).is_some()
    }
}

/// The directory `@NAME` (or `@`) stands for in `--in`.
pub fn project_path(name: &str) -> Option<PathBuf> {
    Projects::load_from(&Projects::file()).path(name)
}

/// Run `starlings project ...`.
pub fn project(args: &[String]) -> i32 {
    let file = Projects::file();
    let mut projects = Projects::load_from(&file);
    let result = match words(args).as_slice() {
        ["ls" | "list"] | [] if !args.iter().any(|argument| argument == "--help") => {
            if projects.projects.is_empty() {
                println!("No projects. Add one with: starlings project create NAME [DIR]");
            }
            for (name, path) in &projects.projects {
                println!(
                    "{} {name:<20} {}",
                    if projects.current.as_deref() == Some(name) {
                        "*"
                    } else {
                        " "
                    },
                    path.display()
                );
            }
            return 0;
        }
        ["create", name] => projects.create(name, Path::new(".")),
        ["create", name, directory] => {
            let _ = std::fs::create_dir_all(directory);
            projects.create(name, Path::new(directory))
        }
        ["use", name] => projects.select(name),
        ["path", name] => {
            return match projects.path(name) {
                Some(path) => {
                    println!("{}", path.display());
                    0
                }
                None => fail(format!("there is no project '{name}'")),
            }
        }
        ["rm" | "remove", name] => {
            if !projects.remove(name) {
                return fail(format!("there is no project '{name}'"));
            }
            Ok(PathBuf::new())
        }
        _ => {
            println!("Usage:\n  starlings project create <NAME> [DIR]  Name a directory (the current one without DIR)\n  starlings project ls                   The projects; * marks the one in use\n  starlings project use <NAME>           Make NAME the project `--in @` stands for\n  starlings project path <NAME>          Print its directory\n  starlings project rm <NAME>            Forget the name (the directory is not touched)\n\nWork in one with: starlings --in @NAME   (or --in @ for the project in use)");
            return 0;
        }
    };
    match result.and_then(|path| projects.save_to(&file).map(|()| path)) {
        Ok(path) => {
            if !path.as_os_str().is_empty() {
                println!("{}", path.display());
            }
            0
        }
        Err(error) => fail(error),
    }
}

// ─── Verify ──────────────────────────────────────────────────────────────────

/// One command of a project's recipe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub label: &'static str,
    pub program: String,
    pub args: Vec<String>,
}

fn step(label: &'static str, command: &[&str]) -> Step {
    Step {
        label,
        program: command[0].to_string(),
        args: command[1..].iter().map(|word| word.to_string()).collect(),
    }
}

/// The build and test commands of the project in `directory`, from the
/// files that say how it is built.
pub fn recipe(directory: &Path) -> Vec<Step> {
    let has = |name: &str| directory.join(name).exists();
    let read = |name: &str| std::fs::read_to_string(directory.join(name)).unwrap_or_default();
    let mut steps = Vec::new();
    if has("Cargo.toml") {
        steps.push(step("build", &["cargo", "build", "--quiet"]));
        steps.push(step("test", &["cargo", "test", "--quiet"]));
    } else if has("package.json") {
        let package: serde_json::Value =
            serde_json::from_str(&read("package.json")).unwrap_or_default();
        let runner = if has("pnpm-lock.yaml") {
            "pnpm"
        } else if has("yarn.lock") {
            "yarn"
        } else if has("bun.lockb") || has("bun.lock") {
            "bun"
        } else {
            "npm"
        };
        for (label, script) in [("build", "build"), ("test", "test")] {
            if package["scripts"][script].is_string() {
                steps.push(step(label, &[runner, "run", script]));
            }
        }
    } else if has("go.mod") {
        steps.push(step("build", &["go", "build", "./..."]));
        steps.push(step("test", &["go", "test", "./..."]));
    } else if has("pyproject.toml") || has("setup.py") || has("pytest.ini") || has("tox.ini") {
        let runner: &[&str] = if has("uv.lock") {
            &["uv", "run", "pytest", "-q"]
        } else {
            &["python3", "-m", "pytest", "-q"]
        };
        steps.push(step("test", runner));
    } else if has("pom.xml") {
        steps.push(step("test", &["mvn", "-q", "test"]));
    } else if has("build.gradle") || has("build.gradle.kts") {
        let gradle = if has("gradlew") {
            "./gradlew"
        } else {
            "gradle"
        };
        steps.push(step("test", &[gradle, "test"]));
    } else if has("Makefile") {
        let makefile = read("Makefile");
        let target = |name: &str| {
            makefile
                .lines()
                .any(|line| line.starts_with(&format!("{name}:")))
        };
        if target("build") {
            steps.push(step("build", &["make", "build"]));
        }
        if target("test") {
            steps.push(step("test", &["make", "test"]));
        } else if target("check") {
            steps.push(step("test", &["make", "check"]));
        }
    }
    steps
}

/// Run `step` in `directory`; `Err` carries the end of its output.
pub fn run_step(directory: &Path, step: &Step, timeout: Duration) -> Result<Duration, String> {
    let started = Instant::now();
    let output = tempfile::NamedTempFile::new().map_err(|error| error.to_string())?;
    let mut child = Command::new(&step.program)
        .args(&step.args)
        .current_dir(directory)
        .stdin(std::process::Stdio::null())
        .stdout(output.reopen().map_err(|error| error.to_string())?)
        .stderr(output.reopen().map_err(|error| error.to_string())?)
        .spawn()
        .map_err(|error| format!("could not start {}: {error}", step.program))?;
    let status = loop {
        match child.try_wait().map_err(|error| error.to_string())? {
            Some(status) => break status,
            None if started.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("no result within {} s", timeout.as_secs()));
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    if status.success() {
        return Ok(started.elapsed());
    }
    let text = std::fs::read_to_string(output.path()).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    Err(format!(
        "{status}\n{}",
        lines[lines.len().saturating_sub(30)..].join("\n")
    ))
}

/// Run `starlings verify [PATH] [--dry-run] [--timeout SECONDS]`.
pub fn verify(args: &[String]) -> i32 {
    let flag = |name: &str| args.iter().any(|argument| argument == name);
    if flag("--help") || flag("-h") {
        println!("Usage: starlings verify [PATH] [--dry-run] [--timeout SECONDS]\n\nFind how the project in PATH (default: here) is built and tested, from Cargo.toml,\npackage.json, go.mod, pyproject.toml, pom.xml, build.gradle or a Makefile, and run\nthose commands. The exit status is 0 only when every one passes.");
        return 0;
    }
    let timeout = args
        .iter()
        .position(|argument| argument == "--timeout")
        .and_then(|index| args.get(index + 1))
        .and_then(|seconds| seconds.parse().ok())
        .unwrap_or(1800);
    let mut skip = false;
    let directory = args
        .iter()
        .find(|argument| {
            let value_of_timeout = std::mem::replace(&mut skip, *argument == "--timeout");
            !value_of_timeout && !argument.starts_with('-')
        })
        .map_or_else(|| PathBuf::from("."), PathBuf::from);
    let steps = recipe(&directory);
    if steps.is_empty() {
        return fail(format!(
            "{}: no Cargo.toml, package.json, go.mod, pyproject.toml, pom.xml, build.gradle or Makefile with a build or test target",
            directory.display()
        ));
    }
    let mut failed = 0;
    for step in &steps {
        let command = format!("{} {}", step.program, step.args.join(" "));
        if flag("--dry-run") {
            println!("{:<6} {command}", step.label);
            continue;
        }
        match run_step(&directory, step, Duration::from_secs(timeout)) {
            Ok(elapsed) => println!("ok     {command} ({:.1} s)", elapsed.as_secs_f64()),
            Err(error) => {
                failed += 1;
                println!("FAILED {command}: {error}");
            }
        }
    }
    i32::from(failed > 0)
}

// ─── Clipboard ───────────────────────────────────────────────────────────────

/// The programs that print the clipboard's image as PNG on this platform,
/// in the order they are tried.
fn clipboard_commands() -> Vec<(&'static str, Vec<&'static str>)> {
    if cfg!(target_os = "macos") {
        vec![
            ("pngpaste", vec!["-"]),
            (
                "osascript",
                vec![
                    "-e",
                    "set png to (the clipboard as «class PNGf»)",
                    "-e",
                    "set out to (open for access POSIX file \"/dev/stdout\" with write permission)",
                    "-e",
                    "write png to out",
                    "-e",
                    "close access out",
                ],
            ),
        ]
    } else if cfg!(windows) {
        vec![(
            "powershell.exe",
            vec!["-NoProfile", "-Command", "Add-Type -AssemblyName System.Windows.Forms,System.Drawing; $i=[System.Windows.Forms.Clipboard]::GetImage(); if($i -eq $null){exit 1}; $m=New-Object System.IO.MemoryStream; $i.Save($m,[System.Drawing.Imaging.ImageFormat]::Png); $o=[Console]::OpenStandardOutput(); $b=$m.ToArray(); $o.Write($b,0,$b.Length)"],
        )]
    } else {
        vec![
            ("wl-paste", vec!["--type", "image/png"]),
            ("xclip", vec!["-selection", "clipboard", "-t", "image/png", "-o"]),
            // Under WSL the image is on the Windows clipboard.
            (
                "powershell.exe",
                vec!["-NoProfile", "-Command", "Add-Type -AssemblyName System.Windows.Forms,System.Drawing; $i=[System.Windows.Forms.Clipboard]::GetImage(); if($i -eq $null){exit 1}; $m=New-Object System.IO.MemoryStream; $i.Save($m,[System.Drawing.Imaging.ImageFormat]::Png); $o=[Console]::OpenStandardOutput(); $b=$m.ToArray(); $o.Write($b,0,$b.Length)"],
            ),
        ]
    }
}

/// The image on the clipboard as PNG bytes.
pub fn clipboard_image() -> Result<Vec<u8>, String> {
    let commands = clipboard_commands();
    for (program, args) in &commands {
        let Ok(output) = Command::new(program).args(args).output() else {
            continue;
        };
        if output.status.success() && output.stdout.starts_with(&[0x89, b'P', b'N', b'G']) {
            return Ok(output.stdout);
        }
    }
    Err(format!(
        "there is no image on the clipboard, or none of {} is installed to read it",
        commands
            .iter()
            .map(|(program, _)| *program)
            .collect::<Vec<_>>()
            .join(", ")
    ))
}

/// Run `starlings clipboard image --out FILE`.
pub fn clipboard(args: &[String]) -> i32 {
    let out = args
        .iter()
        .position(|argument| argument == "--out" || argument == "-o")
        .and_then(|index| args.get(index + 1));
    match (args.first().map(String::as_str), out) {
        (Some("image"), Some(out)) => match clipboard_image().and_then(|bytes| {
            std::fs::write(out, &bytes)
                .map(|()| bytes.len())
                .map_err(|error| format!("{out}: {error}"))
        }) {
            Ok(bytes) => {
                println!("{out} ({bytes} bytes)");
                0
            }
            Err(error) => fail(error),
        },
        _ => {
            println!("Usage: starlings clipboard image --out FILE\n\nSave the image on the clipboard as a PNG file, for example to attach it:\n  starlings clipboard image --out shot.png && starlings --image shot.png \"what is this?\"");
            0
        }
    }
}

// ─── Checkpoints ─────────────────────────────────────────────────────────────

/// Run `starlings checkpoints [list [SESSION] | stats | clear SESSION --yes]`.
pub async fn checkpoints(args: &[String]) -> i32 {
    let flag = |name: &str| args.iter().any(|argument| argument == name);
    let words = words(args);
    if flag("--help") || !matches!(words.first(), None | Some(&("list" | "stats" | "clear"))) {
        println!("Usage:\n  starlings checkpoints [list [SESSION]]   File checkpoints, per conversation\n  starlings checkpoints stats              How many there are and what they hold\n  starlings checkpoints clear <SESSION> --yes\n                                           Delete a conversation's checkpoints\n\nRewind to one inside the conversation with /rewind (docs/CHECKPOINTS.md).");
        return 0;
    }
    let store = match crate::sessions_cmd::Store::open() {
        Ok(store) => store,
        Err(error) => return fail(error),
    };
    let kernel = &store.kernel;
    let entries = crate::sessions_cmd::entries(kernel, &store.hub).await;
    match words.as_slice() {
        ["stats"] => {
            let stats = kernel.checkpoint_store().stats();
            println!(
                "{} checkpoint(s), {} file version(s), {:.1} MiB in {}",
                stats.records,
                stats.blobs,
                stats.blob_bytes as f64 / 1_048_576.0,
                kernel.checkpoint_store().root().display()
            );
            0
        }
        ["clear", query] => match crate::sessions_cmd::find(&entries, query) {
            Ok(entry) if flag("--yes") => {
                kernel.checkpoint_store().purge_agent(entry.thread);
                println!("Deleted the checkpoints of {}.", entry.thread);
                0
            }
            Ok(entry) => {
                println!(
                    "{} checkpoint(s) of {} would be deleted: add --yes.",
                    kernel.list_checkpoints(entry.thread, None).len(),
                    entry.thread
                );
                0
            }
            Err(error) => fail(error),
        },
        ["list", query] => match crate::sessions_cmd::find(&entries, query) {
            Ok(entry) => {
                print!(
                    "{}",
                    starlings_tui::chat::sanitize_lines(&crate::rewind::render_checkpoints(
                        &kernel.list_checkpoints(entry.thread, None)
                    ))
                );
                0
            }
            Err(error) => fail(error),
        },
        _ => {
            let mut any = false;
            for entry in &entries {
                let count = kernel.list_checkpoints(entry.thread, None).len();
                if count > 0 {
                    any = true;
                    println!(
                        "{}  {count:>4} checkpoint(s)  {}",
                        &entry.thread.to_string()[..8],
                        starlings_tui::chat::sanitize_lines(
                            &entry.title.chars().take(60).collect::<String>()
                        )
                    );
                }
            }
            if !any {
                println!("No checkpoints.");
            }
            0
        }
    }
}

// ─── Tools ───────────────────────────────────────────────────────────────────

/// A registered tool: its name, whether it is offered by default, and
/// whether `[run] disabled_tools` removes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolLine {
    pub name: String,
    pub description: String,
    pub core: bool,
    pub disabled: bool,
}

/// The built-in tools as `config` leaves them.
pub fn tool_lines(config: &Config) -> Vec<ToolLine> {
    let registry = kernel::tools::ToolRegistry::with_default_toolset();
    let core = registry.core_tool_names();
    let mut lines: Vec<ToolLine> = registry
        .definitions()
        .into_iter()
        .map(|tool| ToolLine {
            core: core.contains(&tool.name),
            disabled: config.run.disabled_tools.contains(&tool.name),
            description: tool
                .description
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .take(70)
                .collect(),
            name: tool.name,
        })
        .collect();
    lines.sort_by(|left, right| left.name.cmp(&right.name));
    lines
}

/// `[run] disabled_tools` after enabling or disabling `names`.
pub fn toggled(config: &Config, names: &[&str], disable: bool) -> Result<Vec<String>, String> {
    let known = tool_lines(config);
    let mut disabled = config.run.disabled_tools.clone();
    for name in names {
        if !known.iter().any(|tool| tool.name == *name) && disable {
            let near =
                crate::config_schema::nearest(name, known.iter().map(|tool| tool.name.as_str()));
            return Err(match near {
                Some(near) => format!("there is no tool '{name}'; did you mean '{near}'?"),
                None => format!("there is no tool '{name}' (starlings tools list)"),
            });
        }
        disabled.retain(|tool| tool != name);
        if disable {
            disabled.push(name.to_string());
        }
    }
    disabled.sort();
    Ok(disabled)
}

/// Run `starlings tools [list|enable|disable] ...`.
pub fn tools(args: &[String]) -> i32 {
    let flag = |name: &str| args.iter().any(|argument| argument == name);
    let config = match Config::try_load() {
        Ok(config) => config,
        Err(error) => return fail(error),
    };
    match words(args).as_slice() {
        [] | ["list"] if !flag("--help") => {
            let lines = tool_lines(&config);
            if flag("--summary") {
                let mut groups: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
                for tool in &lines {
                    let group = tool.name.split('_').next().unwrap_or(&tool.name);
                    let entry = groups.entry(group).or_default();
                    entry.0 += 1;
                    entry.1 += usize::from(tool.disabled);
                }
                for (group, (count, disabled)) in groups {
                    println!(
                        "{group:<16} {count:>3} tool(s){}",
                        if disabled > 0 {
                            format!(", {disabled} disabled")
                        } else {
                            String::new()
                        }
                    );
                }
            } else if flag("--json") {
                let list: Vec<serde_json::Value> = lines
                    .iter()
                    .map(|tool| serde_json::json!({"name": tool.name, "offered_by_default": tool.core, "disabled": tool.disabled, "description": tool.description}))
                    .collect();
                println!(
                    "{}",
                    serde_json::to_string_pretty(&list).unwrap_or_default()
                );
            } else {
                for tool in &lines {
                    println!(
                        "{} {:<28} {}",
                        if tool.disabled {
                            "✗"
                        } else if tool.core {
                            "●"
                        } else {
                            "○"
                        },
                        tool.name,
                        tool.description
                    );
                }
                println!(
                    "\n● offered to the model by default   ○ found with tool_search   ✗ disabled"
                );
                println!("MCP and custom tools are listed by `starlings mcp list` and /mcp.");
            }
            0
        }
        [action @ ("enable" | "disable"), names @ ..] if !names.is_empty() => {
            match toggled(&config, names, *action == "disable").and_then(|disabled| {
                let value = format!(
                    "[{}]",
                    disabled
                        .iter()
                        .map(|tool| format!("{tool:?}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                crate::config_cmd::set(
                    &kernel::config::config_file_path(),
                    "run.disabled_tools",
                    &value,
                )
            }) {
                Ok(()) => {
                    println!("{action}d: {}", names.join(", "));
                    0
                }
                Err(error) => fail(error),
            }
        }
        _ => {
            println!("Usage:\n  starlings tools [list] [--summary] [--json]   The built-in tools\n  starlings tools disable <NAME>...             Take tools out of the registry ([run] disabled_tools)\n  starlings tools enable <NAME>...              Put them back\n\nA run can also be limited to toolsets: starlings -t web,files (see [toolsets]).");
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_are_named_directories_with_one_in_use() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("projects.toml");
        let mut projects = Projects::default();
        let path = projects.create("site", directory.path()).unwrap();
        assert!(projects.create("bad name", directory.path()).is_err());
        assert!(projects.select("missing").is_err());
        projects.select("site").unwrap();
        projects.save_to(&file).unwrap();
        let loaded = Projects::load_from(&file);
        assert_eq!(loaded.path("site"), Some(path.clone()));
        assert_eq!(loaded.path(""), Some(path), "@ is the project in use");
        let mut loaded = loaded;
        assert!(loaded.remove("site"));
        assert_eq!(loaded.path(""), None);
    }

    #[test]
    fn a_recipe_is_read_from_the_projects_files() {
        let directory = tempfile::tempdir().unwrap();
        assert!(recipe(directory.path()).is_empty());
        std::fs::write(
            directory.path().join("package.json"),
            r#"{"scripts": {"test": "vitest", "lint": "eslint ."}}"#,
        )
        .unwrap();
        std::fs::write(directory.path().join("pnpm-lock.yaml"), "").unwrap();
        assert_eq!(
            recipe(directory.path()),
            [step("test", &["pnpm", "run", "test"])]
        );
        std::fs::write(directory.path().join("Cargo.toml"), "[package]\n").unwrap();
        let labels: Vec<&str> = recipe(directory.path())
            .iter()
            .map(|step| step.label)
            .collect();
        assert_eq!(labels, ["build", "test"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_step_passes_fails_with_its_output_or_times_out() {
        let directory = tempfile::tempdir().unwrap();
        let sh = |script: &str| step("test", &["sh", "-c", script]);
        assert!(run_step(directory.path(), &sh("true"), Duration::from_secs(10)).is_ok());
        let error = run_step(
            directory.path(),
            &sh("echo broken-assertion; exit 3"),
            Duration::from_secs(10),
        )
        .unwrap_err();
        assert!(error.contains("broken-assertion"), "{error}");
        let error = run_step(
            directory.path(),
            &sh("sleep 30"),
            Duration::from_millis(200),
        )
        .unwrap_err();
        assert!(error.contains("no result within"), "{error}");
    }

    #[test]
    fn tools_are_disabled_and_enabled_by_name() {
        let mut config = Config::default();
        let disabled = toggled(&config, &["web_search", "read_file"], true).unwrap();
        assert_eq!(disabled, ["read_file", "web_search"]);
        config.run.disabled_tools = disabled;
        assert!(tool_lines(&config)
            .iter()
            .any(|tool| tool.name == "read_file" && tool.disabled));
        assert_eq!(
            toggled(&config, &["read_file"], false).unwrap(),
            ["web_search"]
        );
        assert!(toggled(&config, &["read_fle"], true)
            .unwrap_err()
            .contains("read_file"));
    }
}
