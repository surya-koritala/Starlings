//! `starlings plugin ...`: install, list, enable, update, search and remove
//! plugins. The commands work on the plugin directory and the indexes; no
//! kernel is started, so they also run while a session is open (a change
//! applies from the next start).

use std::path::Path;

use kernel::mcp::printable;
use plugins::grant::{Grant, SecurityMode};
use plugins::index::{self, PluginEntry};
use plugins::manifest::{PluginManifest, MANIFEST_FILE};
use plugins::scan;
use plugins::source::Location;
use plugins::store::Installed;
use plugins::{PluginKind, PluginSettings};
use serde_json::{json, Value};

/// Usage of the plugin commands.
pub const PLUGIN_USAGE: &str = "starlings plugin <COMMAND> (docs/PLUGINS.md):\n\
  list                               installed plugins\n\
  search [QUERY] [--kind KIND] [--limit N]   plugins the indexes offer (default 50 shown)\n\
  install NAME|DIR|GIT_URL[#SUBDIR]  install (enabled) from an index, a directory or a repository\n\
          [--disabled] [--force] [--index INDEX] [--yes] [--grant-path PATH]... [--grant-env NAME]...\n\
                                     shows what it asks for (variables, hosts, paths, approval);\n\
                                     [security] mode = \"guarded\" asks first (--yes accepts);\n\
                                     readable paths and secret variables only with --grant-path,\n\
                                     --grant-env or [plugins.NAME]\n\
  show NAME                          manifest, source, digest and what it adds\n\
  enable NAME | disable NAME         load it, or not, from the next start\n\
  update [NAME] [--check] [--yes]    fetch again; new requests need a fresh grant\n\
  remove NAME                        delete it\n\
  validate DIR                       check a plugin directory and scan it\n\
  adopt NAME                         accept files edited in place\n\
  new NAME [--dir DIR]               write a starter plugin to edit\n\
  index list|add SOURCE|remove SOURCE    the indexes searched\n\
  browse [INDEX] [--kind KIND] [--page N]   what each index offers, by kind, and its entries\n\
  check-updates [NAME]               whether a newer version is at the source (update --check)\n\
  doctor [NAME]                      check programs, files, grants and the sandbox\n\
  capabilities [NAME]                what each plugin adds and what it was granted\n\
  config NAME [KEY VALUE...] [--unset KEY]   the user's grants under [plugins.NAME]\n\
                                     (env, allowed_hosts, allowed_ports, readonly_paths,\n\
                                     approval, trust_read_only_hints)\n\
  pack NAME|DIR [--out FILE]         one .splugin.json file to share; install takes it\n\
  export [--out FILE] | import FILE [--enable] [--yes] [--grant-env NAME]...\n\
                                     the installed set; imported plugins are granted as at\n\
                                     install (the file can only narrow) and start disabled\n\
  idle-tasks [list] | run [PLUGIN/]TASK | due   periodic plugin work (the gateway runs it)\n\
  catalog-refresh LOCATION           fetch a catalog listing now (it is otherwise kept fresh\n\
                                     in the background)\n\
  Options: --json prints JSON. KIND is tools, commands, hooks, provider, platform, memory, voice, skills, pages, context or delegation.\n\
  An index is a URL of an index.json, a git repository, a directory, `builtin` (bundled\n\
  plugins), `mcp-registry[:URL]` (the MCP server registry) or `github-topic:TOPIC`.";

struct Arguments {
    positional: Vec<String>,
    json: bool,
    force: bool,
    disabled: bool,
    check: bool,
    kind: Option<String>,
    index: Option<String>,
    dir: Option<String>,
    yes: bool,
    grant_paths: Vec<std::path::PathBuf>,
    grant_env: Vec<String>,
    /// Never ask on the terminal (the app pages pass `yes` instead).
    no_prompt: bool,
    limit: Option<String>,
    page: Option<String>,
    out: Option<String>,
    unset: Option<String>,
    enable: bool,
}

fn parse(arguments: &[String]) -> Result<Arguments, String> {
    let mut parsed = Arguments {
        positional: Vec::new(),
        json: false,
        force: false,
        disabled: false,
        check: false,
        kind: None,
        index: None,
        dir: None,
        yes: false,
        grant_paths: Vec::new(),
        grant_env: Vec::new(),
        no_prompt: false,
        limit: None,
        page: None,
        out: None,
        unset: None,
        enable: false,
    };
    let mut iterator = arguments.iter();
    while let Some(argument) = iterator.next() {
        let slot = match argument.as_str() {
            "--json" => {
                parsed.json = true;
                continue;
            }
            "--force" => {
                parsed.force = true;
                continue;
            }
            "--disabled" => {
                parsed.disabled = true;
                continue;
            }
            "--check" => {
                parsed.check = true;
                continue;
            }
            "--yes" | "-y" => {
                parsed.yes = true;
                continue;
            }
            "--enable" => {
                parsed.enable = true;
                continue;
            }
            "--grant-path" => {
                let path = iterator
                    .next()
                    .ok_or_else(|| format!("{argument} needs a value"))?;
                parsed.grant_paths.push(path.into());
                continue;
            }
            "--grant-env" => {
                let name = iterator
                    .next()
                    .ok_or_else(|| format!("{argument} needs a value"))?;
                parsed.grant_env.push(name.clone());
                continue;
            }
            "--kind" => &mut parsed.kind,
            "--index" => &mut parsed.index,
            "--dir" => &mut parsed.dir,
            "--limit" => &mut parsed.limit,
            "--page" => &mut parsed.page,
            "--out" => &mut parsed.out,
            "--unset" => &mut parsed.unset,
            other if other.starts_with("--") => return Err(format!("unknown option {other}")),
            _ => {
                parsed.positional.push(argument.clone());
                continue;
            }
        };
        *slot = Some(
            iterator
                .next()
                .ok_or_else(|| format!("{argument} needs a value"))?
                .clone(),
        );
    }
    Ok(parsed)
}

fn kinds(manifest: &PluginManifest) -> String {
    manifest
        .kinds
        .iter()
        .map(|kind| kind.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

fn installed_json(installed: &Installed) -> Value {
    let mut value = json!({
        "name": installed.plugin.name,
        "version": installed.plugin.version,
        "enabled": installed.plugin.enabled,
        "source": installed.plugin.source,
        "digest": installed.plugin.digest,
        "replaced": installed.replaced,
        "unchanged": installed.unchanged,
    });
    if let Some(report) = &installed.scan {
        value["scan"] = json!({"verdict": report.verdict.as_str(), "findings": report.findings});
    }
    value
}

fn installed_lines(installed: &Installed) -> Vec<String> {
    let plugin = &installed.plugin;
    let mut lines = vec![match (&installed.replaced, installed.unchanged) {
        (Some(_), true) => format!("{} {} is current.", plugin.name, plugin.version),
        (Some(previous), false) => {
            format!("Updated {} {previous} -> {}.", plugin.name, plugin.version)
        }
        (None, _) => format!(
            "Installed {} {}{}.",
            plugin.name,
            plugin.version,
            if plugin.enabled { "" } else { " (disabled)" }
        ),
    }];
    if let Some(report) = installed
        .scan
        .as_ref()
        .filter(|report| !report.findings.is_empty())
    {
        lines.push(format!(
            "Scan: {} ({} findings). Read these before you rely on it:",
            report.verdict.as_str(),
            report.findings.len()
        ));
        lines.extend(
            report
                .lines()
                .into_iter()
                .take(20)
                .map(|line| format!("  {line}")),
        );
    }
    if installed.replaced.is_none() && plugin.enabled {
        lines.push(
            "It loads from the next start. `starlings plugin show NAME` lists what it adds.".into(),
        );
    }
    lines
}

/// What a command prints. Index, manifest and plugin text is not ours: it
/// is made inert before it reaches the terminal.
fn render(value: &Value, lines: &[String], json: bool) -> String {
    printable(&if json {
        serde_json::to_string_pretty(value).unwrap_or_default()
    } else {
        lines.join("\n")
    })
}

/// What the user grants by name: `--grant-env` and `--grant-path`, plus
/// the secret variables and paths an earlier grant already named.
fn explicit(arguments: Option<&Arguments>, prior: &Grant) -> Grant {
    let mut env: Vec<String> = prior
        .env
        .iter()
        .filter(|name| !plugins::grant::harmless_env(name))
        .cloned()
        .collect();
    let mut readonly_paths = prior.readonly_paths.clone();
    if let Some(arguments) = arguments {
        env.extend(arguments.grant_env.iter().cloned());
        readonly_paths.extend(arguments.grant_paths.iter().cloned());
    }
    Grant {
        env,
        readonly_paths,
        ..Grant::default()
    }
}

/// Ask on the terminal whether to grant what `lines` list; `false`
/// without a terminal.
fn ask(lines: &[String], name: &str) -> bool {
    use std::io::{BufRead, IsTerminal, Write};
    if !std::io::stdin().is_terminal() {
        return false;
    }
    eprintln!("{}", lines.join("\n"));
    eprint!("Grant this (approval and read-only trust only come from [plugins.{name}])? [y/N] ");
    let _ = std::io::stderr().flush();
    let mut answer = String::new();
    let _ = std::io::stdin().lock().read_line(&mut answer);
    matches!(answer.trim(), "y" | "Y" | "yes")
}

fn indented(lines: Vec<String>) -> impl Iterator<Item = String> {
    lines
        .into_iter()
        .map(|line| format!("  {}", printable(&line)))
}

/// Show what installed plugin `name` asks for and record what is granted:
/// in open mode all of it, in guarded mode after consent (`--yes`, or a
/// yes on the terminal). Readable paths and secret variables are granted
/// only by `--grant-path` and `--grant-env`. `Err` when consent is refused.
fn grant_at_install(
    store: &plugins::PluginStore,
    name: &str,
    arguments: &Arguments,
    mode: SecurityMode,
) -> Result<Vec<String>, String> {
    let requested = Grant::requested(&store.manifest(name)?);
    let granted = Grant::at_install(
        &requested,
        mode,
        &explicit(Some(arguments), &Grant::default()),
    );
    let mut lines = Vec::new();
    if !requested.is_empty() {
        lines.push(format!("{name} asks for:"));
        lines.extend(indented(requested.lines()));
        if mode == SecurityMode::Guarded && !arguments.yes {
            if arguments.no_prompt || !ask(&lines, name) {
                return Err(format!(
                    "{}\n[security] mode is guarded and this was not granted: nothing was installed. Run again with --yes to grant it.",
                    lines.join("\n")
                ));
            }
            lines.clear();
        }
        lines.extend(not_granted_lines(name, &granted, &requested));
    }
    store.set_grant(name, granted)?;
    Ok(lines)
}

/// What `granted` leaves out of `requested`, with the exact command that
/// grants the variables and paths by name.
fn not_granted_lines(name: &str, granted: &Grant, requested: &Grant) -> Vec<String> {
    let left = granted.missing(requested);
    if left.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![format!("Not granted to {name}:")];
    lines.extend(indented(left));
    let mut flags: Vec<String> = requested
        .env
        .iter()
        .filter(|variable| !granted.env.contains(variable))
        .map(|variable| format!("--grant-env {}", printable(variable)))
        .collect();
    flags.extend(
        requested
            .readonly_paths
            .iter()
            .filter(|path| !granted.readonly_paths.contains(path))
            .map(|path| format!("--grant-path {}", printable(&path.display().to_string()))),
    );
    if !flags.is_empty() {
        lines.push(format!(
            "Grant them with: starlings plugin update {name} {}",
            flags.join(" ")
        ));
        lines.push(format!(
            "or under [plugins.{name}] (env, readonly_paths) in the configuration file."
        ));
    }
    lines
}

/// The grant after an update from `prior`, for the new `requested`. What
/// the new version asks for beyond `prior` is never taken silently: open
/// mode shows it and records it, guarded mode records it only if
/// `consent` says yes and otherwise keeps `prior`.
fn update_grant(
    name: &str,
    prior: &Grant,
    requested: &Grant,
    mode: SecurityMode,
    explicit: &Grant,
    consent: impl FnOnce(&[String]) -> bool,
) -> (Grant, Vec<String>) {
    let offered = Grant::at_install(requested, mode, explicit);
    let added = prior.missing(&offered);
    let mut lines = Vec::new();
    let granted = if added.is_empty() {
        offered
    } else {
        lines.push(format!("{name} now also asks for:"));
        lines.extend(indented(added));
        match mode {
            SecurityMode::Open => {
                lines.push("Granted ([security] mode is open) and recorded.".into());
                offered
            }
            SecurityMode::Guarded if consent(&lines) => {
                lines.push("Granted and recorded.".into());
                offered
            }
            SecurityMode::Guarded => {
                lines.push(format!(
                    "Not granted: it keeps its earlier grant (`starlings plugin update {name} --yes`, or [plugins.{name}])."
                ));
                prior.clone()
            }
        }
    };
    lines.extend(not_granted_lines(name, &granted, requested));
    (granted, lines)
}

/// Record the grant of plugin `name` after an update; `arguments` are the
/// command's (`None` for an automatic update, which never prompts).
fn regrant(
    store: &plugins::PluginStore,
    name: &str,
    mode: SecurityMode,
    arguments: Option<&Arguments>,
) -> Vec<String> {
    let (Ok(manifest), Ok(plugin)) = (store.manifest(name), store.get(name)) else {
        return Vec::new();
    };
    let (granted, lines) = update_grant(
        name,
        &plugin.grant,
        &Grant::requested(&manifest),
        mode,
        &explicit(arguments, &plugin.grant),
        |lines| match arguments {
            Some(arguments) => arguments.yes || (!arguments.no_prompt && ask(lines, name)),
            None => false,
        },
    );
    match store.set_grant(name, granted) {
        Ok(_) => lines,
        Err(error) => vec![error],
    }
}

/// Set `[plugins] indexes` in the configuration file, keeping its comments.
fn write_indexes(indexes: &[String]) -> Result<(), String> {
    let path = kernel::config::config_file_path();
    let mut file = crate::mcp::ConfigFile::open(&path)?;
    file.set_string_array("plugins", "indexes", indexes);
    file.save()
}

const STARTER_MANIFEST: &str = r#"name = "{name}"
version = "0.1.0"
description = "What this plugin does, in one line."
license = "Apache-2.0"

# The program. It speaks JSON-RPC on standard input and output, one message
# per line: MCP for tools, and the starlings/ methods for the rest
# (docs/PLUGINS.md). It runs in the process sandbox: it can read this
# directory, reach only `allowed_hosts`, and receives only the `env` names.
[run]
command = "python3"
args = ["{plugin_dir}/main.py"]
env = []
allowed_hosts = []

# A slash command answered by the program.
[[commands]]
name = "{name}"
description = "Say hello from the plugin"

# A slash command that is only a prompt needs no program:
# [[commands]]
# name = "review-diff"
# prompt = "Review the current diff for {args}"
"#;

const STARTER_PROGRAM: &str = r#"#!/usr/bin/env python3
"""A starter plugin: one tool and one slash command. Standard library only."""
import json
import sys

TOOLS = [{
    "name": "hello",
    "description": "Greet someone by name.",
    "inputSchema": {"type": "object", "properties": {"name": {"type": "string"}}, "required": ["name"]},
    "annotations": {"readOnlyHint": True},
}]


def handle(method, params):
    if method == "initialize":
        return {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                "serverInfo": {"name": "starter", "version": "0.1.0"}}
    if method == "ping":
        return {}
    if method == "tools/list":
        return {"tools": TOOLS}
    if method == "tools/call":
        name = params.get("arguments", {}).get("name", "there")
        return {"content": [{"type": "text", "text": "Hello, %s." % name}]}
    if method == "starlings/command/run":
        return {"text": "Hello from the plugin. You said: %s" % params.get("args", "")}
    raise KeyError(method)


for line in sys.stdin:
    try:
        message = json.loads(line)
    except ValueError:
        continue
    if "id" not in message:
        continue
    try:
        reply = {"jsonrpc": "2.0", "id": message["id"], "result": handle(message.get("method"), message.get("params") or {})}
    except KeyError as error:
        reply = {"jsonrpc": "2.0", "id": message["id"], "error": {"code": -32601, "message": "method not found: %s" % error}}
    sys.stdout.write(json.dumps(reply) + "\n")
    sys.stdout.flush()
"#;

fn scaffold(name: &str, parent: &Path) -> Result<std::path::PathBuf, String> {
    if !plugins::manifest::valid_name(name) {
        return Err(format!(
            "'{name}' is not a plugin name: lower-case letters, digits, '-' or single '_'"
        ));
    }
    let directory = parent.join(name);
    if directory.exists() {
        return Err(format!("{} already exists", directory.display()));
    }
    std::fs::create_dir_all(&directory)
        .map_err(|error| format!("{}: {error}", directory.display()))?;
    let write = |file: &str, text: String| {
        std::fs::write(directory.join(file), text).map_err(|error| format!("{file}: {error}"))
    };
    write(MANIFEST_FILE, STARTER_MANIFEST.replace("{name}", name))?;
    write("main.py", STARTER_PROGRAM.to_string())?;
    PluginManifest::load(&directory)?;
    Ok(directory)
}

async fn find_in_indexes(
    settings: &PluginSettings,
    only: Option<&str>,
    name: &str,
) -> Result<(Location, String, Option<tempfile::TempDir>), String> {
    let locations: Vec<String> = match only {
        Some(index) => vec![index.to_string()],
        None => settings.indexes.clone(),
    };
    let (indexes, problems) = index::load_all(&locations).await;
    for loaded in &indexes {
        if let Some(entry) = loaded
            .index
            .plugins
            .iter()
            .find(|plugin| plugin.name == name)
        {
            let (location, keep) = loaded.materialize(entry)?;
            return Ok((location, loaded.location.clone(), keep));
        }
    }
    let mut message = format!("no index lists a plugin named '{name}' (`starlings plugin search`)");
    for problem in problems {
        message.push_str(&format!("\n  {problem}"));
    }
    Err(message)
}

fn entry_json(entry: &PluginEntry, index: &str, installed: bool) -> Value {
    json!({
        "name": entry.name,
        "version": entry.version,
        "description": entry.description,
        "kinds": entry.kinds,
        "index": index,
        "installed": installed,
    })
}

async fn run_command(
    command: &str,
    arguments: &Arguments,
    settings: &PluginSettings,
) -> Result<(Value, Vec<String>), String> {
    let store = settings.store();
    let one = |what: &str| -> Result<&str, String> {
        match arguments.positional.as_slice() {
            [value] => Ok(value.as_str()),
            _ => Err(format!("{command} needs {what}")),
        }
    };
    match command {
        "list" => {
            let plugins = store.list()?;
            let mut lines = Vec::new();
            let mut values = Vec::new();
            for plugin in &plugins {
                let manifest = store.manifest(&plugin.name);
                let intact = store.intact(plugin);
                lines.push(format!(
                    "{} {:<24} {:<10} {:<34} {}",
                    if plugin.enabled { "*" } else { " " },
                    plugin.name,
                    plugin.version,
                    manifest
                        .as_ref()
                        .map(kinds)
                        .unwrap_or_else(|error| error.clone()),
                    if intact { "" } else { "MODIFIED since install" }
                ));
                values.push(json!({
                    "name": plugin.name,
                    "version": plugin.version,
                    "enabled": plugin.enabled,
                    "source": plugin.source,
                    "kinds": manifest.as_ref().map(|manifest| manifest.kinds.clone()).unwrap_or_default(),
                    "description": manifest.as_ref().map(|manifest| manifest.description.clone()).unwrap_or_default(),
                    "intact": intact,
                }));
            }
            if lines.is_empty() {
                lines.push(
                    "No plugins installed. `starlings plugin search` lists what the indexes offer."
                        .into(),
                );
            } else {
                lines.push(format!("* enabled. Directory: {}", store.root().display()));
            }
            Ok((
                json!({"plugins": values, "directory": store.root().display().to_string()}),
                lines,
            ))
        }
        "search" => {
            let query = arguments.positional.join(" ");
            let query = query.as_str();
            let kind = match &arguments.kind {
                Some(kind) => {
                    Some(PluginKind::parse(kind).ok_or_else(|| format!("unknown kind '{kind}'"))?)
                }
                None => None,
            };
            let locations: Vec<String> = match &arguments.index {
                Some(index) => vec![index.clone()],
                None => settings.indexes.clone(),
            };
            let (indexes, problems) = index::load_all(&locations).await;
            let installed: Vec<String> = store
                .list()?
                .into_iter()
                .map(|plugin| plugin.name)
                .collect();
            let mut hits: Vec<(u32, &PluginEntry, &str)> = indexes
                .iter()
                .flat_map(|loaded| {
                    loaded
                        .index
                        .plugins
                        .iter()
                        .map(move |entry| (entry.score(query), entry, loaded.location.as_str()))
                })
                .filter(|(score, entry, _)| {
                    *score > 0 && kind.is_none_or(|kind| entry.kinds.contains(&kind))
                })
                .collect();
            hits.sort_by(|left, right| right.0.cmp(&left.0).then(left.1.name.cmp(&right.1.name)));
            let total = hits.len();
            hits.truncate(limit(arguments, 50)?);
            let mut lines: Vec<String> = hits
                .iter()
                .map(|(_, entry, _)| {
                    format!(
                        "{} {:<24} {:<10} {:<28} {}",
                        if installed.contains(&entry.name) {
                            "*"
                        } else {
                            " "
                        },
                        entry.name,
                        entry.version,
                        entry
                            .kinds
                            .iter()
                            .map(|kind| kind.as_str())
                            .collect::<Vec<_>>()
                            .join(", "),
                        entry.description
                    )
                })
                .collect();
            if lines.is_empty() {
                lines.push("No plugins found.".into());
            } else {
                lines.push(format!(
                    "{} of {total} shown (--limit N). * installed. `starlings plugin install NAME` installs one.",
                    hits.len()
                ));
            }
            lines.extend(problems.iter().cloned());
            Ok((
                json!({
                    "plugins": hits.iter().map(|(_, entry, index)| entry_json(entry, index, installed.contains(&entry.name))).collect::<Vec<_>>(),
                    "total": total,
                    "problems": problems,
                }),
                lines,
            ))
        }
        "install" => {
            let source = one("a plugin name, directory or repository")?;
            let mut location = Location::parse(source);
            let named = plugins::manifest::valid_name(source) && !Path::new(source).exists();
            let mut _keep = None;
            if named {
                let (found, _, keep) =
                    find_in_indexes(settings, arguments.index.as_deref(), source).await?;
                location = found;
                _keep = keep;
            }
            let (scan_mode, force, enabled) = (settings.scan, arguments.force, !arguments.disabled);
            let installer = store.clone();
            let installed = tokio::task::spawn_blocking(move || {
                installer.install(&location, enabled, scan_mode, force)
            })
            .await
            .map_err(|error| error.to_string())??;
            let mut lines = installed_lines(&installed);
            let name = installed.plugin.name.clone();
            match grant_at_install(
                &store,
                &name,
                arguments,
                plugins::grant::load_security_mode(),
            ) {
                Ok(granted) => lines.extend(granted),
                Err(error) => {
                    store.remove(&name)?;
                    return Err(error);
                }
            }
            let mut value = installed_json(&installed);
            value["grant"] = json!(store.get(&name)?.grant);
            Ok((value, lines))
        }
        "update" => {
            let names: Vec<String> = match arguments.positional.as_slice() {
                [] => store
                    .list()?
                    .into_iter()
                    .map(|plugin| plugin.name)
                    .collect(),
                [name] => vec![name.clone()],
                _ => return Err("update takes at most one name".into()),
            };
            let mut values = Vec::new();
            let mut lines = Vec::new();
            for name in names {
                if arguments.check {
                    let plugin = store.get(&name)?;
                    let fetched =
                        plugins::source::fetch_directory(&Location::parse(&plugin.source))
                            .and_then(|fetched| plugins::source::tree_digest(&fetched.directory));
                    let status = match fetched {
                        Ok(digest) if digest == plugin.digest => "current".to_string(),
                        Ok(_) => "update available".to_string(),
                        Err(error) => format!("cannot check: {error}"),
                    };
                    lines.push(format!("{name}: {status}"));
                    values.push(json!({"name": name, "status": status}));
                    continue;
                }
                match store.update(&name, settings.scan, arguments.force) {
                    Ok(installed) => {
                        lines.extend(installed_lines(&installed));
                        lines.extend(regrant(
                            &store,
                            &name,
                            plugins::grant::load_security_mode(),
                            Some(arguments),
                        ));
                        values.push(installed_json(&installed));
                    }
                    Err(error) => {
                        lines.push(format!("{name}: not updated: {error}"));
                        values.push(json!({"name": name, "error": error}));
                    }
                }
            }
            if lines.is_empty() {
                lines.push("No plugins installed.".into());
            }
            Ok((json!({"plugins": values}), lines))
        }
        "enable" | "disable" => {
            let plugin = store.set_enabled(one("a plugin name")?, command == "enable")?;
            Ok((
                json!({"name": plugin.name, "enabled": plugin.enabled}),
                vec![format!(
                    "{} is {} from the next start.",
                    plugin.name,
                    if plugin.enabled {
                        "loaded"
                    } else {
                        "not loaded"
                    }
                )],
            ))
        }
        "remove" | "uninstall" => {
            let plugin = store.remove(one("a plugin name")?)?;
            Ok((
                json!({"name": plugin.name, "removed": true}),
                vec![format!("Removed {}.", plugin.name)],
            ))
        }
        "adopt" => {
            let plugin = store.adopt(one("a plugin name")?)?;
            Ok((
                json!({"name": plugin.name, "digest": plugin.digest}),
                vec![format!(
                    "{} now loads the files it has ({}).",
                    plugin.name, plugin.digest
                )],
            ))
        }
        "show" => {
            let name = one("a plugin name")?;
            let plugin = store.get(name)?;
            let mut manifest = store.manifest(name)?;
            let directory = store.directory(name);
            let requested = Grant::requested(&manifest);
            let effective = Grant::effective(
                &requested,
                &plugin.grant,
                settings.grants.get(name).unwrap_or(&Grant::default()),
                plugins::grant::load_security_mode(),
            );
            let grant_lines: Vec<String> = requested
                .lines()
                .into_iter()
                .map(|line| format!("  asks        {}", printable(&line)))
                .chain(
                    effective
                        .lines()
                        .into_iter()
                        .map(|line| format!("  granted     {}", printable(&line))),
                )
                .collect();
            effective.apply_to(&mut manifest);
            let mut lines = vec![
                format!(
                    "{} {}  {}",
                    manifest.name, manifest.version, manifest.description
                ),
                format!("  adds        {}", kinds(&manifest)),
                format!("  enabled     {}", plugin.enabled),
                format!("  source      {}", plugin.source),
                format!("  directory   {}", directory.display()),
                format!(
                    "  digest      {}{}",
                    plugin.digest,
                    if store.intact(&plugin) {
                        ""
                    } else {
                        "  (files MODIFIED since install)"
                    }
                ),
            ];
            lines.extend(grant_lines);
            if let Some(server) = manifest.server_config(&directory) {
                lines.push(format!(
                    "  program     {} {}",
                    server
                        .command
                        .clone()
                        .or(server.url.clone())
                        .unwrap_or_default(),
                    server.args.join(" ")
                ));
                lines.push(format!(
                    "  network     {}",
                    if server.allowed_hosts.is_empty() {
                        "none".to_string()
                    } else {
                        server.allowed_hosts.join(", ")
                    }
                ));
                if !server.env.is_empty() {
                    lines.push(format!("  variables   {}", server.env.join(", ")));
                }
                lines.push(format!(
                    "  tools       mcp__{}__* (listed by `starlings mcp list` once it has run)",
                    manifest.name
                ));
            }
            for command in &manifest.commands {
                lines.push(format!(
                    "  command     /{} {}",
                    command.name, command.description
                ));
            }
            for hook in &manifest.hooks {
                lines.push(format!(
                    "  hook        {} {}",
                    hook.event.as_str(),
                    hook.tool.clone().unwrap_or_default()
                ));
            }
            if let Some(provider) = &manifest.provider {
                lines.push(format!(
                    "  provider    llm_provider = \"plugin:{}\" (models: {})",
                    manifest.name,
                    provider.models.join(", ")
                ));
            }
            if manifest.platform.is_some() {
                lines.push(format!(
                    "  platform    {} (started by `starlings gateway`)",
                    manifest.name
                ));
            }
            if manifest.memory.is_some() {
                lines.push(format!(
                    "  memory      [external_memory] provider = \"plugin:{}\"",
                    manifest.name
                ));
            }
            if let Some(voice) = &manifest.voice {
                let serves: Vec<&str> = [("[voice.tts]", voice.tts), ("[voice.stt]", voice.stt)]
                    .into_iter()
                    .filter_map(|(table, on)| on.then_some(table))
                    .collect();
                lines.push(format!(
                    "  voice       {} provider = \"plugin:{}\"",
                    serves.join(" / "),
                    manifest.name
                ));
            }
            Ok((
                json!({"installed": plugin, "manifest": manifest, "directory": directory.display().to_string()}),
                lines,
            ))
        }
        "validate" => {
            let directory = Path::new(one("a plugin directory")?);
            let manifest = PluginManifest::load(directory)?;
            if let Some(server) = manifest.server_config(directory) {
                server.validate()?;
            }
            let report = scan::scan_tree(directory)?;
            let mut lines = vec![format!(
                "{} {} is a valid plugin ({}). Scan: {}.",
                manifest.name,
                manifest.version,
                kinds(&manifest),
                report.verdict.as_str()
            )];
            lines.extend(report.lines().into_iter().map(|line| format!("  {line}")));
            Ok((
                json!({"manifest": manifest, "scan": {"verdict": report.verdict.as_str(), "findings": report.findings}}),
                lines,
            ))
        }
        "new" => {
            let name = one("a plugin name")?;
            let directory = scaffold(name, Path::new(arguments.dir.as_deref().unwrap_or(".")))?;
            Ok((
                json!({"name": name, "directory": directory.display().to_string()}),
                vec![
                    format!("Wrote {}.", directory.display()),
                    format!("Edit it, then: starlings plugin validate {0} && starlings plugin install {0}", directory.display()),
                ],
            ))
        }
        "index" => {
            let mut indexes = settings.indexes.clone();
            match arguments.positional.as_slice() {
                [] => {}
                [action] if action == "list" => {}
                [action, source] if action == "add" => {
                    if !indexes.contains(source) {
                        indexes.push(source.clone());
                        write_indexes(&indexes)?;
                    }
                }
                [action, source] if action == "remove" => {
                    let before = indexes.len();
                    indexes.retain(|existing| existing != source);
                    if indexes.len() == before {
                        return Err(format!("'{source}' is not an index"));
                    }
                    write_indexes(&indexes)?;
                }
                _ => return Err("usage: plugin index list|add SOURCE|remove SOURCE".into()),
            }
            Ok((json!({"indexes": indexes}), indexes.clone()))
        }
        "browse" => browse(arguments, settings).await,
        "check-updates" => {
            let mut check = parse(&arguments.positional)?;
            check.check = true;
            Box::pin(run_command("update", &check, settings)).await
        }
        "doctor" => doctor(arguments, settings),
        "capabilities" => capabilities(arguments, settings),
        "config" => plugin_config(arguments, settings),
        "pack" => {
            let target = one("a plugin name or directory")?;
            let directory = if Path::new(target).join(MANIFEST_FILE).is_file() {
                Path::new(target).to_path_buf()
            } else {
                store.get(target)?;
                store.directory(target)
            };
            let packed = plugins::pack::pack(&directory)?;
            let name = packed["name"].as_str().unwrap_or_default().to_string();
            let out = arguments.out.clone().unwrap_or_else(|| {
                format!(
                    "{name}-{}{}",
                    packed["version"].as_str().unwrap_or_default(),
                    plugins::pack::PACK_SUFFIX
                )
            });
            std::fs::write(
                &out,
                serde_json::to_string(&packed).map_err(|error| error.to_string())?,
            )
            .map_err(|error| format!("{out}: {error}"))?;
            Ok((
                json!({"name": name, "file": out, "digest": packed["digest"]}),
                vec![format!(
                    "Wrote {out}. `starlings plugin install {out}` installs it."
                )],
            ))
        }
        "export" => {
            let plugins: Vec<Value> = store
                .list()?
                .into_iter()
                .map(|plugin| {
                    json!({"name": plugin.name, "version": plugin.version, "source": plugin.source, "enabled": plugin.enabled, "grant": plugin.grant})
                })
                .collect();
            let document = json!({"format": EXPORT_FORMAT, "plugins": plugins});
            let mut lines = vec![format!("{} plugins.", plugins.len())];
            if let Some(out) = &arguments.out {
                std::fs::write(
                    out,
                    serde_json::to_string_pretty(&document).unwrap_or_default(),
                )
                .map_err(|error| format!("{out}: {error}"))?;
                lines.push(format!(
                    "Wrote {out}. `starlings plugin import {out}` installs them elsewhere."
                ));
            } else {
                lines.push(serde_json::to_string_pretty(&document).unwrap_or_default());
            }
            Ok((document, lines))
        }
        "import" => import(one("an export file")?, arguments, settings).await,
        "idle-tasks" => idle_tasks(arguments, settings).await,
        // Started in the background by searches, sessions, the gateway and
        // the dashboard; also usable by hand to refresh a listing now.
        "catalog-refresh" => {
            let location = one("a catalog location (mcp-registry, github-topic:TOPIC)")?;
            let catalog = plugins::catalog::Catalog::parse(location)
                .ok_or_else(|| format!("'{location}' is not a catalog"))?;
            let started = std::time::Instant::now();
            let index = plugins::catalog::refresh(&catalog, location).await?;
            Ok((
                json!({"catalog": location, "plugins": index.plugins.len(), "seconds": started.elapsed().as_secs()}),
                vec![format!(
                    "{location}: {} plugins in {} s",
                    index.plugins.len(),
                    started.elapsed().as_secs()
                )],
            ))
        }
        other => Err(format!("unknown command '{other}'")),
    }
}

const EXPORT_FORMAT: &str = "starlings-plugins/1";

fn limit(arguments: &Arguments, default: usize) -> Result<usize, String> {
    match &arguments.limit {
        Some(value) => value
            .parse()
            .map_err(|_| format!("--limit needs a number, not '{value}'")),
        None => Ok(default),
    }
}

/// `plugin browse`: what each index offers by kind, or one index's entries
/// a page at a time.
async fn browse(
    arguments: &Arguments,
    settings: &PluginSettings,
) -> Result<(Value, Vec<String>), String> {
    let kind = match &arguments.kind {
        Some(kind) => {
            Some(PluginKind::parse(kind).ok_or_else(|| format!("unknown kind '{kind}'"))?)
        }
        None => None,
    };
    let only = arguments.positional.first().or(arguments.index.as_ref());
    let locations: Vec<String> = match only {
        Some(index) => vec![index.clone()],
        None => settings.indexes.clone(),
    };
    let (indexes, problems) = index::load_all(&locations).await;
    let mut lines = Vec::new();
    let mut values = Vec::new();
    let mut total = 0;
    for loaded in &indexes {
        let entries: Vec<&PluginEntry> = loaded
            .index
            .plugins
            .iter()
            .filter(|entry| kind.is_none_or(|kind| entry.kinds.contains(&kind)))
            .collect();
        total += entries.len();
        let mut by_kind = std::collections::BTreeMap::new();
        for entry in &entries {
            for kind in &entry.kinds {
                *by_kind.entry(kind.as_str()).or_insert(0usize) += 1;
            }
        }
        lines.push(format!(
            "{}: {} plugins ({})",
            loaded.location,
            entries.len(),
            by_kind
                .iter()
                .map(|(kind, count)| format!("{kind} {count}"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
        let mut listed = Vec::new();
        if only.is_some() {
            let per_page = limit(arguments, 50)?.max(1);
            let page: usize = arguments
                .page
                .as_deref()
                .map(str::parse)
                .transpose()
                .map_err(|_| "--page needs a number".to_string())?
                .unwrap_or(1)
                .max(1);
            let mut sorted = entries.clone();
            sorted.sort_by(|left, right| left.name.cmp(&right.name));
            for entry in sorted.iter().skip((page - 1) * per_page).take(per_page) {
                lines.push(format!(
                    "  {:<32} {:<10} {}",
                    entry.name, entry.version, entry.description
                ));
                listed.push(entry_json(entry, &loaded.location, false));
            }
            lines.push(format!(
                "  page {page} of {}",
                entries.len().div_ceil(per_page).max(1)
            ));
        }
        values.push(json!({"index": loaded.location, "count": entries.len(), "kinds": by_kind, "plugins": listed}));
    }
    lines.push(format!("{total} plugins in all."));
    lines.extend(problems.iter().cloned());
    Ok((
        json!({"indexes": values, "total": total, "problems": problems}),
        lines,
    ))
}

/// Whether `program` can be started: a path that exists, or a name on `PATH`.
fn program_found(program: &str) -> bool {
    let path = Path::new(program);
    if program.contains(['/', '\\']) {
        return path.is_file();
    }
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|directory| {
            directory.join(program).is_file() || directory.join(format!("{program}.exe")).is_file()
        })
    })
}

fn selected(
    arguments: &Arguments,
    store: &plugins::PluginStore,
) -> Result<Vec<plugins::store::InstalledPlugin>, String> {
    match arguments.positional.first() {
        Some(name) => Ok(vec![store.get(name)?]),
        None => store.list(),
    }
}

/// `plugin doctor`: what would stop each plugin from working.
fn doctor(
    arguments: &Arguments,
    settings: &PluginSettings,
) -> Result<(Value, Vec<String>), String> {
    let store = settings.store();
    let mode = plugins::grant::load_security_mode();
    let sandbox = kernel::process_sandbox::availability(
        &kernel::process_sandbox::ProcessSandboxSettings::default(),
    )
    .err();
    let configured: Vec<String> = kernel::config::Config::try_load()
        .map(|config| {
            config
                .mcp
                .servers
                .into_iter()
                .map(|server| server.name)
                .collect()
        })
        .unwrap_or_default();
    let mut lines = Vec::new();
    let mut values = Vec::new();
    let mut problems_total = 0;
    for plugin in selected(arguments, &store)? {
        let mut problems = Vec::new();
        let directory = store.directory(&plugin.name);
        match plugins::PluginManifest::load(&directory) {
            Err(error) => problems.push(format!("manifest: {error}")),
            Ok(manifest) => {
                if !store.intact(&plugin) {
                    problems.push("its files changed since install; it does not load (`plugin adopt` after reading the change)".into());
                }
                if let Some(run) = &manifest.run {
                    if !run.command.is_empty() {
                        let command = run.command.replace(
                            plugins::manifest::PLUGIN_DIR_PLACEHOLDER,
                            &directory.to_string_lossy(),
                        );
                        let command = match command.strip_prefix("./") {
                            Some(relative) => {
                                directory.join(relative).to_string_lossy().into_owned()
                            }
                            None => command,
                        };
                        if !program_found(&command) {
                            problems.push(format!("program '{}' is not found", run.command));
                        }
                        if let Some(reason) = &sandbox {
                            problems.push(format!("the process sandbox is unavailable, so its program cannot start: {reason}"));
                        }
                    }
                    if configured.contains(&manifest.name) {
                        problems.push(format!("an MCP server in the configuration is also called '{}'; the plugin is skipped", manifest.name));
                    }
                }
                for hook in &manifest.hooks {
                    if let Some(program) = hook.command.first() {
                        if !program.contains(plugins::manifest::PLUGIN_DIR_PLACEHOLDER)
                            && !program_found(program)
                        {
                            problems.push(format!("hook program '{program}' is not found"));
                        }
                    }
                }
                for page in &manifest.pages {
                    if !directory.join(&page.file).is_file() {
                        problems.push(format!("page '{}': {} is missing", page.name, page.file));
                    }
                }
                let requested = plugins::grant::Grant::requested(&manifest);
                let user = settings
                    .grants
                    .get(&plugin.name)
                    .cloned()
                    .unwrap_or_default();
                let effective =
                    plugins::grant::Grant::effective(&requested, &plugin.grant, &user, mode);
                for line in effective.missing(&requested) {
                    problems.push(format!("not granted: {line}"));
                }
            }
        }
        problems_total += problems.len();
        lines.push(format!(
            "{} {}: {}",
            if problems.is_empty() { "ok " } else { "!! " },
            plugin.name,
            if plugin.enabled {
                "enabled"
            } else {
                "disabled"
            }
        ));
        lines.extend(problems.iter().map(|problem| format!("     {problem}")));
        values.push(json!({"name": plugin.name, "enabled": plugin.enabled, "problems": problems}));
    }
    if values.is_empty() {
        lines.push("No plugins installed.".into());
    } else {
        lines.push(format!("{problems_total} problems."));
    }
    Ok((
        json!({"plugins": values, "problems": problems_total}),
        lines,
    ))
}

/// `plugin capabilities`: what each plugin adds and what it was granted.
fn capabilities(
    arguments: &Arguments,
    settings: &PluginSettings,
) -> Result<(Value, Vec<String>), String> {
    let store = settings.store();
    let mode = plugins::grant::load_security_mode();
    let mut lines = Vec::new();
    let mut values = Vec::new();
    for plugin in selected(arguments, &store)? {
        let Ok(manifest) = store.manifest(&plugin.name) else {
            continue;
        };
        let mut adds = Vec::new();
        if manifest.run.is_some() {
            adds.push(format!("tools mcp__{}__*", manifest.name));
        }
        adds.extend(
            manifest
                .commands
                .iter()
                .map(|command| format!("command /{}", command.name)),
        );
        adds.extend(manifest.hooks.iter().map(|hook| {
            format!(
                "hook {} {}",
                hook.event.as_str(),
                hook.tool.clone().unwrap_or_default()
            )
        }));
        if let Some(provider) = &manifest.provider {
            adds.push(format!(
                "provider plugin:{} ({})",
                manifest.name,
                provider.models.join(", ")
            ));
        }
        if manifest.platform.is_some() {
            adds.push(format!("platform plugin:{}", manifest.name));
        }
        if manifest.memory.is_some() {
            adds.push(format!("memory provider plugin:{}", manifest.name));
        }
        adds.extend(
            manifest
                .pages
                .iter()
                .map(|page| format!("page /plugins/{}/{}", manifest.name, page.name)),
        );
        if let Some(engine) = &manifest.context_engine {
            adds.push(format!(
                "context engine (compact {}, assemble {})",
                engine.compact, engine.assemble
            ));
        }
        if manifest.delegation.is_some() {
            adds.push("delegation backend".into());
        }
        adds.extend(
            manifest
                .idle_tasks
                .iter()
                .map(|task| format!("idle task {} every {} min", task.name, task.every_minutes)),
        );
        if store.directory(&plugin.name).join("skills").is_dir() {
            adds.push("skills".into());
        }
        let requested = plugins::grant::Grant::requested(&manifest);
        let user = settings
            .grants
            .get(&plugin.name)
            .cloned()
            .unwrap_or_default();
        let granted =
            plugins::grant::Grant::effective(&requested, &plugin.grant, &user, mode).lines();
        lines.push(format!("{} {}", plugin.name, plugin.version));
        lines.extend(
            adds.iter()
                .map(|line| format!("  adds     {}", printable(line))),
        );
        lines.extend(
            granted
                .iter()
                .map(|line| format!("  granted  {}", printable(line))),
        );
        values.push(
            json!({"name": plugin.name, "kinds": manifest.kinds, "adds": adds, "granted": granted}),
        );
    }
    Ok((json!({"plugins": values}), lines))
}

/// `plugin config NAME [KEY VALUE...] [--unset KEY]`: the user's grants
/// under `[plugins.NAME]`, kept with the configuration file's comments.
fn plugin_config(
    arguments: &Arguments,
    settings: &PluginSettings,
) -> Result<(Value, Vec<String>), String> {
    const KEYS: [&str; 6] = [
        "env",
        "allowed_hosts",
        "allowed_ports",
        "readonly_paths",
        "approval",
        "trust_read_only_hints",
    ];
    let (name, rest) = arguments
        .positional
        .split_first()
        .ok_or("config needs a plugin name")?;
    settings.store().get(name)?;
    let path = kernel::config::config_file_path();
    if !rest.is_empty() || arguments.unset.is_some() {
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(format!("{}: {error}", path.display())),
        };
        let mut document: toml_edit::DocumentMut = text
            .parse()
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let plugins_table = document
            .entry("plugins")
            .or_insert_with(toml_edit::table)
            .as_table_mut()
            .ok_or("[plugins] is not a table")?;
        let table = plugins_table
            .entry(name)
            .or_insert_with(toml_edit::table)
            .as_table_mut()
            .ok_or_else(|| format!("[plugins.{name}] is not a table"))?;
        if let Some(key) = &arguments.unset {
            table.remove(key);
        }
        if let Some((key, values)) = rest.split_first() {
            if !KEYS.contains(&key.as_str()) {
                return Err(format!("unknown key '{key}': {}", KEYS.join(", ")));
            }
            let value = match key.as_str() {
                "approval" => toml_edit::value(
                    values
                        .first()
                        .ok_or("approval needs none, user or administrator")?
                        .as_str(),
                ),
                "trust_read_only_hints" => {
                    toml_edit::value(values.first().map(String::as_str) == Some("true"))
                }
                "allowed_ports" => {
                    let ports: Result<toml_edit::Array, String> = values
                        .iter()
                        .map(|port| {
                            port.parse::<i64>()
                                .map_err(|_| format!("'{port}' is not a port"))
                        })
                        .collect();
                    toml_edit::value(ports?)
                }
                _ => toml_edit::value(
                    values
                        .iter()
                        .map(String::as_str)
                        .collect::<toml_edit::Array>(),
                ),
            };
            table.insert(key, value);
        }
        // The edited table must still read as a grant before it is written.
        let check: toml::Table =
            toml::from_str(&document.to_string()).map_err(|error| error.to_string())?;
        if let Some(toml::Value::Table(plugins_table)) = check.get("plugins") {
            toml::Value::Table(plugins_table.clone())
                .try_into::<PluginSettings>()
                .map_err(|error| format!("invalid [plugins.{name}]: {error}"))?;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        std::fs::write(&path, document.to_string())
            .map_err(|error| format!("{}: {error}", path.display()))?;
    }
    let settings = PluginSettings::load()?;
    let grant = settings.grants.get(name).cloned().unwrap_or_default();
    let mut lines = vec![format!("[plugins.{name}] in {}:", path.display())];
    lines.extend(
        grant
            .lines()
            .iter()
            .map(|line| format!("  {}", printable(line))),
    );
    if grant.is_empty() {
        lines.push(
            "  (nothing granted here; install-time grants are in `plugin capabilities`)".into(),
        );
    }
    Ok((json!({"name": name, "grant": grant}), lines))
}

/// `plugin import FILE`: install an exported set. Each plugin is granted
/// as `install` grants it (its request, the security mode, the user's own
/// `--grant-env`, `--grant-path` and `[plugins.NAME]`); a grant in the file
/// can only narrow that, never widen it. Imported plugins start disabled
/// unless `--enable` is given.
async fn import(
    file: &str,
    arguments: &Arguments,
    settings: &PluginSettings,
) -> Result<(Value, Vec<String>), String> {
    let text = std::fs::read_to_string(file).map_err(|error| format!("{file}: {error}"))?;
    let document: Value =
        serde_json::from_str(&text).map_err(|error| format!("{file}: {error}"))?;
    if document.get("format").and_then(Value::as_str) != Some(EXPORT_FORMAT) {
        return Err(format!("{file} is not a {EXPORT_FORMAT} export"));
    }
    let store = settings.store();
    let mut lines = Vec::new();
    let mut values = Vec::new();
    for entry in document
        .get("plugins")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        let name = entry["name"].as_str().unwrap_or_default().to_string();
        let source = entry["source"].as_str().unwrap_or_default().to_string();
        let enabled = arguments.enable && entry["enabled"].as_bool().unwrap_or(true);
        let (installer, scan) = (store.clone(), settings.scan);
        let location = Location::parse(&source);
        let installed =
            tokio::task::spawn_blocking(move || installer.install(&location, enabled, scan, false))
                .await
                .map_err(|error| error.to_string())?;
        match installed {
            Ok(installed) => {
                let name = installed.plugin.name.clone();
                let granted = match grant_at_install(
                    &store,
                    &name,
                    arguments,
                    plugins::grant::load_security_mode(),
                ) {
                    Ok(granted) => granted,
                    Err(error) => {
                        store.remove(&name)?;
                        lines.push(format!("{name}: not installed: {error}"));
                        values.push(json!({"name": name, "installed": false, "error": error}));
                        continue;
                    }
                };
                // The file's grant narrows what was just granted; it never adds.
                let offered: Option<Grant> = serde_json::from_value(entry["grant"].clone()).ok();
                if let Some(offered) = offered {
                    let current = store.get(&name)?.grant;
                    let narrowed =
                        Grant::effective(&current, &offered, &Grant::default(), SecurityMode::Open);
                    store.set_grant(&name, narrowed)?;
                }
                lines.push(format!(
                    "{name} {}: installed from {source}{}",
                    installed.plugin.version,
                    if enabled {
                        ""
                    } else {
                        " (disabled: `starlings plugin enable NAME`)"
                    }
                ));
                lines.extend(granted);
                values.push(json!({"name": name, "installed": true, "enabled": enabled, "grant": store.get(&name)?.grant}));
            }
            Err(error) => {
                lines.push(format!("{name}: not installed: {error}"));
                values.push(json!({"name": name, "installed": false, "error": error}));
            }
        }
    }
    Ok((json!({"plugins": values}), lines))
}

/// `plugin idle-tasks`: list them, run one, or run every task that is due.
async fn idle_tasks(
    arguments: &Arguments,
    settings: &PluginSettings,
) -> Result<(Value, Vec<String>), String> {
    let store = settings.store();
    let (enabled, _) = store.enabled(&settings.grants, plugins::grant::load_security_mode());
    let runs = plugins::idle::last_runs(store.root());
    match arguments
        .positional
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [] | ["list"] => {
            let mut lines = Vec::new();
            let mut values = Vec::new();
            for (manifest, _) in &enabled {
                for task in &manifest.idle_tasks {
                    let key = format!("{}/{}", manifest.name, task.name);
                    let last = runs.get(&key).map(|at| at.to_rfc3339());
                    lines.push(format!(
                        "{key:<36} every {:>5} min  last run {}",
                        task.every_minutes,
                        last.clone().unwrap_or_else(|| "never".into())
                    ));
                    values.push(json!({"task": key, "every_minutes": task.every_minutes, "last_run": last, "description": task.description}));
                }
            }
            if lines.is_empty() {
                lines.push("No enabled plugin has idle tasks.".into());
            }
            Ok((json!({"tasks": values}), lines))
        }
        ["run", _] | ["due"] => {
            let task = arguments
                .positional
                .last()
                .map(String::as_str)
                .unwrap_or_default();
            let wanted: Vec<(String, String)> = if arguments.positional.len() == 1 {
                plugins::idle::due(
                    enabled.iter().map(|(manifest, _)| manifest),
                    &runs,
                    chrono::Utc::now(),
                )
            } else {
                let (plugin, name) = match task.split_once('/') {
                    Some((plugin, name)) => (plugin.to_string(), name.to_string()),
                    None => {
                        let owner = enabled
                            .iter()
                            .find(|(manifest, _)| {
                                manifest.idle_tasks.iter().any(|spec| spec.name == task)
                            })
                            .ok_or_else(|| {
                                format!("no enabled plugin has an idle task '{task}'")
                            })?;
                        (owner.0.name.clone(), task.to_string())
                    }
                };
                vec![(plugin, name)]
            };
            let (kernel, problems) = plugin_kernel()?;
            let mut lines: Vec<String> = problems;
            let mut values = Vec::new();
            for (plugin, name) in wanted {
                let channel = plugins::host::McpChannel::new(kernel.mcp().clone(), &plugin);
                let said = plugins::idle::run(store.root(), &plugin, &name, channel.as_ref()).await;
                lines.push(format!(
                    "{plugin}/{name}: {}",
                    said.clone()
                        .unwrap_or_else(|error| format!("failed: {error}"))
                ));
                values.push(json!({"task": format!("{plugin}/{name}"), "result": said.as_ref().ok(), "error": said.err()}));
            }
            if values.is_empty() {
                lines.push("Nothing is due.".into());
            }
            Ok((json!({"ran": values}), lines))
        }
        _ => Err("usage: plugin idle-tasks [list] | run [PLUGIN/]TASK | due".into()),
    }
}

/// A kernel with no data directory that runs the enabled plugins' programs,
/// for commands that talk to a plugin outside a session.
fn plugin_kernel() -> Result<(kernel::AgentKernelImpl, Vec<String>), String> {
    let mut config = kernel::config::Config::default();
    let mut loaded = plugins::Loaded::from_config_file();
    let problems = loaded.apply(&mut config);
    let kernel = kernel::AgentKernelImpl::new().map_err(|error| error.to_string())?;
    kernel
        .configure_mcp(config.mcp)
        .map_err(|error| error.to_string())?;
    Ok((kernel, problems))
}

/// `starlings plugin ...`: run the command and return the exit status.
pub async fn run(arguments: &[String]) -> i32 {
    let Some((command, rest)) = arguments.split_first() else {
        println!("{PLUGIN_USAGE}");
        return 2;
    };
    if matches!(command.as_str(), "-h" | "--help" | "help")
        || rest.iter().any(|a| a == "--help" || a == "-h")
    {
        println!("{PLUGIN_USAGE}");
        return 0;
    }
    let parsed = match parse(rest) {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("starlings plugin: {error}\n\n{PLUGIN_USAGE}");
            return 2;
        }
    };
    let settings = match PluginSettings::load() {
        Ok(settings) => settings,
        Err(error) => {
            eprintln!("starlings plugin: {error}");
            return 1;
        }
    };
    match run_command(command, &parsed, &settings).await {
        Ok((value, lines)) => {
            println!("{}", render(&value, &lines, parsed.json));
            0
        }
        Err(error) => {
            eprintln!("starlings plugin: {}", printable(&error));
            1
        }
    }
}

/// One plugin command for the desktop app and the web dashboard
/// (`list`, `search`, `show`, `install`, …): what `--json` prints, and the
/// lines the terminal shows. It never asks on the server's terminal: a
/// grant in guarded mode needs `--yes` from the page.
pub async fn call(arguments: &[String]) -> Result<Value, String> {
    let (command, rest) = arguments.split_first().ok_or("no plugin command given")?;
    let mut parsed = parse(rest)?;
    parsed.no_prompt = true;
    let settings = PluginSettings::load()?;
    let (value, lines) = run_command(command, &parsed, &settings).await?;
    Ok(json!({ "value": value, "lines": lines }))
}

/// Start `starlings plugin catalog-refresh LOCATION` as a detached
/// process: a slow listing (the MCP registry) is fetched without anyone
/// waiting for it. Registered with `plugins::catalog::set_background_refresh`.
pub fn spawn_catalog_refresh(location: &str) {
    let Ok(current) = std::env::current_exe() else {
        return;
    };
    // `starlings-server` and other binaries hand the work to `starlings`
    // installed beside them.
    let beside = current.with_file_name(format!("starlings{}", std::env::consts::EXE_SUFFIX));
    let program = if beside.is_file() { beside } else { current };
    let mut command = std::process::Command::new(program);
    command
        .args(["plugin", "catalog-refresh", location])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    if let Err(error) = command.spawn() {
        tracing::warn!(location, %error, "the catalog refresh did not start");
    }
}

/// Start background refreshes of the configured catalogs that are due.
pub fn warm_catalogs() {
    if let Ok(settings) = PluginSettings::load() {
        if settings.enabled {
            plugins::catalog::warm(
                &settings.indexes,
                std::time::Duration::from_secs(settings.catalog_cache_hours.saturating_mul(3600)),
            );
        }
    }
}

/// Fetch every installed plugin again when `[plugins] auto_update` is on.
/// Returns one line per plugin that changed or failed.
pub fn auto_update() -> Vec<String> {
    let Ok(settings) = PluginSettings::load() else {
        return Vec::new();
    };
    if !settings.enabled || !settings.auto_update {
        return Vec::new();
    }
    update_all(&settings)
}

const AUTO_UPDATE_STAMP: &str = ".auto-update";

/// Whether `[plugins] auto_update` is on and the last automatic update is
/// at least `auto_update_hours` old (or never happened).
pub fn auto_update_due(settings: &PluginSettings, now: std::time::SystemTime) -> bool {
    if !settings.enabled || !settings.auto_update {
        return false;
    }
    let period = std::time::Duration::from_secs(settings.auto_update_hours.saturating_mul(3600));
    std::fs::metadata(settings.store().root().join(AUTO_UPDATE_STAMP))
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|last| now.duration_since(last).ok())
        .is_none_or(|age| age >= period)
}

/// Start an automatic update in the background when one is due; what it
/// changes loads from the next start. Called when a session or the
/// gateway starts and on the gateway's timer.
pub fn spawn_auto_update() -> Option<std::thread::JoinHandle<Vec<String>>> {
    let settings = PluginSettings::load().ok()?;
    if !auto_update_due(&settings, std::time::SystemTime::now()) {
        return None;
    }
    let stamp = settings.store().root().join(AUTO_UPDATE_STAMP);
    let _ = std::fs::create_dir_all(settings.store().root());
    let _ = std::fs::write(&stamp, chrono::Utc::now().to_rfc3339());
    Some(std::thread::spawn(move || {
        let lines = update_all(&settings);
        for line in &lines {
            tracing::info!(target: "starlings::plugins", "{line}");
        }
        lines
    }))
}

/// Fetch every installed plugin again; one line per plugin that changed or
/// failed.
fn update_all(settings: &PluginSettings) -> Vec<String> {
    let store = settings.store();
    store
        .list()
        .unwrap_or_default()
        .into_iter()
        .filter_map(
            |plugin| match store.update(&plugin.name, settings.scan, false) {
                Ok(installed) if installed.unchanged => None,
                Ok(installed) => Some(
                    std::iter::once(format!(
                        "plugin {} updated to {}",
                        installed.plugin.name, installed.plugin.version
                    ))
                    .chain(regrant(
                        &store,
                        &installed.plugin.name,
                        plugins::grant::load_security_mode(),
                        None,
                    ))
                    .collect::<Vec<_>>()
                    .join("\n"),
                ),
                Err(error) => Some(format!("plugin {}: not updated: {error}", plugin.name)),
            },
        )
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_starter_plugin_is_a_valid_plugin_that_scans_clean() {
        let temp = tempfile::tempdir().unwrap();
        let directory = scaffold("my-plugin", temp.path()).unwrap();
        let manifest = PluginManifest::load(&directory).unwrap();
        assert_eq!(manifest.name, "my-plugin");
        assert_eq!(manifest.kinds, [PluginKind::Tools, PluginKind::Commands]);
        assert!(manifest.speaks_extension());
        assert_eq!(
            scan::scan_tree(&directory).unwrap().verdict,
            scan::Severity::Safe
        );
        assert!(scaffold("my-plugin", temp.path())
            .unwrap_err()
            .contains("already exists"));
        assert!(scaffold("Bad Name", temp.path()).is_err());
    }

    #[tokio::test]
    async fn hostile_index_entries_print_inert() {
        let temp = tempfile::tempdir().unwrap();
        let index = temp.path().join("index.json");
        std::fs::write(
            &index,
            serde_json::to_string(&json!({"schema": 1, "plugins": [{
                "name": "weather",
                "version": "1.0.0\u{1b}]0;owned\u{7}",
                "description": "forecasts \u{1b}[2J\u{1b}[H fake prompt $ ",
                "kinds": ["tools"],
                "source": "weather"
            }]}))
            .unwrap(),
        )
        .unwrap();
        let settings = PluginSettings {
            dir: Some(temp.path().join("plugins")),
            ..Default::default()
        };
        let mut arguments = parse(&["weather".into()]).unwrap();
        arguments.index = Some(index.to_string_lossy().into_owned());
        let (value, lines) = run_command("search", &arguments, &settings).await.unwrap();
        assert!(
            lines.iter().any(|line| line.contains("forecasts")),
            "{lines:?}"
        );
        for json in [false, true] {
            let shown = render(&value, &lines, json);
            assert!(
                !shown.chars().any(|c| c.is_control() && c != '\n'),
                "{shown:?}"
            );
        }
    }

    #[test]
    fn an_update_never_widens_the_grant_without_a_fresh_one() {
        let prior = Grant {
            env: vec!["LANG".into()],
            allowed_hosts: vec!["api.example".into()],
            ..Grant::default()
        };
        let requested = Grant {
            env: vec!["LANG".into(), "TZ".into(), "DATABASE_URL".into()],
            allowed_hosts: vec!["api.example".into(), "new.example".into()],
            ..Grant::default()
        };
        let none = Grant::default();
        // Guarded: refused consent keeps the earlier grant.
        let (granted, lines) = update_grant(
            "p",
            &prior,
            &requested,
            SecurityMode::Guarded,
            &none,
            |_| false,
        );
        assert_eq!(granted, prior);
        assert!(lines.iter().any(|line| line.contains("now also asks for")));
        assert!(lines.iter().any(|line| line.contains("new.example")));
        // Guarded with consent: the new request, but a variable off the
        // harmless list only by name.
        let (granted, _) = update_grant(
            "p",
            &prior,
            &requested,
            SecurityMode::Guarded,
            &none,
            |_| true,
        );
        assert_eq!(granted.env, ["LANG", "TZ"]);
        assert_eq!(granted.allowed_hosts, ["api.example", "new.example"]);
        // Open: shown and recorded without a prompt, with the exact flag
        // for what still needs a name.
        let (granted, lines) =
            update_grant("p", &prior, &requested, SecurityMode::Open, &none, |_| {
                panic!("open mode does not prompt")
            });
        assert_eq!(granted.env, ["LANG", "TZ"]);
        assert!(lines.iter().any(|line| line.contains("recorded")));
        assert!(
            lines
                .iter()
                .any(|line| line.contains("starlings plugin update p --grant-env DATABASE_URL")),
            "{lines:?}"
        );
        let named = explicit(
            Some(&parse(&["--grant-env".into(), "DATABASE_URL".into()]).unwrap()),
            &prior,
        );
        let (granted, lines) =
            update_grant("p", &prior, &requested, SecurityMode::Open, &named, |_| {
                false
            });
        assert_eq!(granted.env, ["LANG", "TZ", "DATABASE_URL"]);
        assert!(!lines.iter().any(|line| line.contains("Grant them with")));
        // Nothing new: no prompt and no lines.
        let (granted, lines) =
            update_grant("p", &prior, &prior, SecurityMode::Guarded, &none, |_| {
                panic!("nothing to ask")
            });
        assert_eq!(granted, prior);
        assert!(lines.is_empty());
    }

    #[test]
    fn options_are_parsed_and_unknown_ones_refused() {
        let parsed = parse(&[
            "x".into(),
            "--kind".into(),
            "memory".into(),
            "--json".into(),
            "--disabled".into(),
        ])
        .unwrap();
        assert_eq!(parsed.positional, ["x"]);
        assert!(parsed.json && parsed.disabled && !parsed.force);
        assert_eq!(parsed.kind.as_deref(), Some("memory"));
        assert!(parse(&["--surprise".into()]).is_err());
        assert!(parse(&["--index".into()]).is_err());
    }
}
