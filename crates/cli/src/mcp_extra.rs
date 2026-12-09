//! `starlings mcp` commands beyond add/list/test: presets, the tool picker,
//! the security scan and the device sign-in.

use std::collections::BTreeSet;
use std::io::Write;

use kernel::mcp::oauth::{start_device_login, LoginError, LOGIN_TIMEOUT};
use kernel::mcp::presets::{self, PRESETS};
use kernel::mcp::scan::{self, Severity};
use kernel::mcp::{printable, McpServerConfig};
use serde_json::json;
use starlings_cli::mcp::{pin_path, security_findings, server_name, ConfigFile};

use super::{confirm, fail, interactive, print_json, take_flag, take_option, AddRequest, Context};

/// `presets`: the well-known servers.
pub(super) fn presets(json: bool) -> i32 {
    if json {
        return print_json(
            &PRESETS
                .iter()
                .map(|preset| {
                    json!({"name": preset.name, "description": preset.description,
                        "target": preset.target(), "env": preset.env,
                        "arguments": preset.arguments})
                })
                .collect::<Vec<_>>(),
        );
    }
    println!("{:<22} {:<52} TARGET", "PRESET", "WHAT IT IS");
    for preset in PRESETS {
        println!(
            "{:<22} {:<52} {}",
            preset.name,
            preset.description,
            preset.target()
        );
    }
    println!("\nAdd one with: starlings mcp add --preset PRESET [NAME] [-- ARG...]");
    0
}

/// `add --preset PRESET [NAME] [--replace] [--no-test] [--disabled] [-- ARG...]`.
pub(super) fn parse_preset(args: &[String]) -> Result<AddRequest, String> {
    let mut args = args.to_vec();
    let preset_name = take_option(&mut args, "--preset")?.ok_or("--preset needs a name")?;
    let replace = take_flag(&mut args, "--replace");
    let test = !take_flag(&mut args, "--no-test");
    let disabled = take_flag(&mut args, "--disabled");
    let preset = presets::find(&preset_name).ok_or_else(|| {
        format!("there is no preset '{preset_name}'; `starlings mcp presets` lists them")
    })?;
    let split = args.iter().position(|argument| argument == "--");
    let (head, extra) = match split {
        Some(at) => (&args[..at], &args[at + 1..]),
        None => (&args[..], &[][..]),
    };
    let name = match head {
        [] => preset.name.to_string(),
        [name] => server_name(name)
            .filter(|normalized| normalized == name)
            .ok_or_else(|| format!("'{name}' is not a valid server name"))?,
        _ => return Err("give at most one NAME before `--`".into()),
    };
    let mut server = preset.server(&name, extra)?;
    server.enabled = !disabled;
    Ok(AddRequest {
        server,
        secrets: Vec::new(),
        replace,
        test,
    })
}

/// Every tool `server` listed: from its remembered list, else by starting
/// it once.
async fn discovered(context: &Context, server: &McpServerConfig) -> Result<Vec<String>, String> {
    let manager = context.manager(vec![server.clone()])?;
    // The manager's copy of the entry (enabled, no group) is what the cache
    // was written for by `test`; look both up.
    let lookup = |manager: &kernel::mcp::McpManager| {
        manager.cached_tools(server).or_else(|| {
            let mut started = server.clone();
            started.group = None;
            started.enabled = true;
            manager.cached_tools(&started)
        })
    };
    let mut tools = lookup(&manager);
    if tools.is_none() {
        let report = manager.test(&server.name).await;
        if let Some(error) = report.error {
            manager.shutdown().await;
            return Err(format!(
                "'{}' could not be started to list its tools: {error}",
                server.name
            ));
        }
        tools = lookup(&manager);
    }
    manager.shutdown().await;
    let mut names: Vec<String> = tools
        .ok_or("the server's tool list is not available")?
        .into_iter()
        .map(|tool| tool.name)
        .collect();
    names.sort();
    Ok(names)
}

/// Pick on the terminal: numbers toggle, `a` all, `n` none, Enter saves.
fn pick(server: &str, tools: &[String], chosen: &mut BTreeSet<String>) -> bool {
    loop {
        eprintln!("\nTools of '{server}' ([x] offered):");
        for (index, tool) in tools.iter().enumerate() {
            let mark = if chosen.contains(tool) { 'x' } else { ' ' };
            eprintln!("  {:>3}. [{mark}] {}", index + 1, printable(tool));
        }
        eprint!("Toggle by number (e.g. 1 3 5-7), a = all, n = none, Enter = save, q = cancel: ");
        let _ = std::io::stderr().flush();
        let mut line = String::new();
        if std::io::stdin().read_line(&mut line).unwrap_or(0) == 0 {
            return false;
        }
        match line.trim() {
            "" => return true,
            "q" => return false,
            "a" => chosen.extend(tools.iter().cloned()),
            "n" => chosen.clear(),
            entered => {
                for part in entered.split([' ', ',']).filter(|part| !part.is_empty()) {
                    let (from, to) = part.split_once('-').unwrap_or((part, part));
                    let (Ok(from), Ok(to)) = (from.parse::<usize>(), to.parse::<usize>()) else {
                        eprintln!("'{part}' is not a number or a range");
                        continue;
                    };
                    for tool in tools.iter().take(to).skip(from.saturating_sub(1)) {
                        if !chosen.remove(tool) {
                            chosen.insert(tool.clone());
                        }
                    }
                }
            }
        }
    }
}

/// `configure NAME [--enable TOOL]... [--disable TOOL]... [--only A,B] [--all]`.
pub(super) async fn configure(
    context: &Context,
    rest: &[String],
    json: bool,
) -> Result<i32, String> {
    let mut rest = rest.to_vec();
    let all = take_flag(&mut rest, "--all");
    let only = take_option(&mut rest, "--only")?;
    let (mut enable, mut disable) = (Vec::new(), Vec::new());
    while let Some(tool) = take_option(&mut rest, "--enable")? {
        enable.push(tool);
    }
    while let Some(tool) = take_option(&mut rest, "--disable")? {
        disable.push(tool);
    }
    let [name] = rest.as_slice() else {
        return Err("configure takes one server NAME".into());
    };
    let mut file: ConfigFile = match context.file() {
        Ok(file) => file,
        Err(error) => return Ok(fail(error)),
    };
    let mut server = match file.server(name) {
        Ok(server) => server,
        Err(error) => return Ok(fail(error)),
    };
    let changing = all || only.is_some() || !enable.is_empty() || !disable.is_empty();
    let tools = match discovered(context, &server).await {
        Ok(tools) => tools,
        Err(error) => return Ok(fail(error)),
    };
    let mut chosen: BTreeSet<String> = tools
        .iter()
        .filter(|tool| server.offers(tool))
        .cloned()
        .collect();
    let unknown =
        |tool: &String| (!tools.contains(tool)).then(|| format!("'{name}' has no tool '{tool}'"));
    if let Some(error) = enable.iter().chain(&disable).find_map(unknown) {
        return Ok(fail(error));
    }
    let mut pinned_list = false;
    if all {
        chosen = tools.iter().cloned().collect();
    }
    if let Some(only) = only {
        let listed: Vec<String> = only
            .split(',')
            .map(|tool| tool.trim().to_string())
            .filter(|tool| !tool.is_empty())
            .collect();
        if let Some(error) = listed.iter().find_map(unknown) {
            return Ok(fail(error));
        }
        chosen = listed.into_iter().collect();
        pinned_list = true;
    }
    chosen.extend(enable);
    for tool in &disable {
        chosen.remove(tool);
    }
    if !changing {
        if json || !interactive() {
            let rows: Vec<_> = tools
                .iter()
                .map(|tool| json!({"tool": tool, "offered": chosen.contains(tool)}))
                .collect();
            if json {
                return Ok(print_json(&rows));
            }
            for tool in &tools {
                let mark = if chosen.contains(tool) { 'x' } else { ' ' };
                println!("[{mark}] {}", printable(tool));
            }
            return Ok(0);
        }
        if !pick(name, &tools, &mut chosen) {
            println!("Nothing was changed.");
            return Ok(0);
        }
    }
    // An `--only` list stays a list (tools the server adds later are not
    // offered); otherwise the hidden tools are recorded, so new ones are.
    if pinned_list {
        server.tools = chosen.iter().cloned().collect();
        server.exclude_tools.clear();
    } else {
        server.tools.clear();
        server.exclude_tools = tools
            .iter()
            .filter(|tool| !chosen.contains(*tool))
            .cloned()
            .collect();
    }
    if let Err(error) = file.upsert(&server).and_then(|_| file.save()) {
        return Ok(fail(error));
    }
    println!(
        "MCP server '{name}' offers {} of {} tools.",
        chosen.len(),
        tools.len()
    );
    Ok(0)
}

/// `scan [NAME] [--pin] [--fail-on SEVERITY]`.
pub(super) fn scan(context: &Context, rest: &[String], json: bool) -> Result<i32, String> {
    let mut rest = rest.to_vec();
    let pin = take_flag(&mut rest, "--pin");
    let fail_on = match take_option(&mut rest, "--fail-on")? {
        Some(name) => {
            Some(Severity::parse(&name).ok_or("--fail-on takes info, low, medium or high")?)
        }
        None => None,
    };
    let only = match rest.as_slice() {
        [] => None,
        [name] => Some(name.clone()),
        _ => return Err("scan takes at most one server NAME".into()),
    };
    let mut config = context.config.clone();
    if let Some(name) = &only {
        config.mcp.servers.retain(|server| server.name == *name);
        if config.mcp.servers.is_empty() {
            return Ok(fail(format!("MCP server '{name}' is not configured")));
        }
    }
    if pin {
        let manager = match context.manager(Vec::new()) {
            Ok(manager) => manager,
            Err(error) => return Ok(fail(error)),
        };
        for server in &config.mcp.servers {
            let Some(tools) = manager.cached_tools(server) else {
                eprintln!(
                    "starlings mcp: '{}' has no remembered tool list to pin; run `starlings mcp test {}` first",
                    server.name, server.name
                );
                continue;
            };
            let path = pin_path(&config.data_dir, &server.name);
            let written = path
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| {
                    std::fs::write(
                        &path,
                        serde_json::to_vec_pretty(&scan::pins(&tools)).unwrap_or_default(),
                    )
                });
            match written {
                Ok(()) => println!("Pinned {} tool(s) of '{}'.", tools.len(), server.name),
                Err(error) => return Ok(fail(format!("{}: {error}", path.display()))),
            }
        }
    }
    let findings = security_findings(&config);
    let worst = findings.iter().map(|finding| finding.severity).max();
    let code = i32::from(fail_on.is_some_and(|limit| worst.is_some_and(|worst| worst >= limit)));
    if json {
        print_json(&findings);
        return Ok(code);
    }
    if findings.is_empty() {
        println!("No MCP servers to scan.");
        return Ok(0);
    }
    for finding in &findings {
        println!(
            "{:<7} {:<20} {:<18} {}",
            finding.severity.name(),
            finding.server,
            finding.code,
            printable(&finding.message)
        );
    }
    let count = |severity| findings.iter().filter(|f| f.severity == severity).count();
    println!(
        "\n{} high, {} medium, {} low, {} info. Pin the tool lists you have reviewed with `starlings mcp scan --pin`.",
        count(Severity::High),
        count(Severity::Medium),
        count(Severity::Low),
        count(Severity::Info)
    );
    Ok(code)
}

/// `login NAME --device`: the device flow.
pub(super) async fn device_login(
    context: &Context,
    file: &mut ConfigFile,
    mut server: McpServerConfig,
    secret: Option<&str>,
) -> i32 {
    let name = server.name.clone();
    let settings = context.config.sandbox.resolved(&context.config.data_dir);
    let pending = loop {
        match start_device_login(&server, &settings, secret).await {
            Ok(pending) => break pending,
            Err(LoginError::HostNotAllowed(host))
                if interactive()
                    && confirm(
                        &format!(
                            "The sign-in of '{name}' uses {host}, which is not on its allowed_hosts. Allow {host} for this server?"
                        ),
                        false,
                    ) =>
            {
                server.allowed_hosts.push(host);
                if let Err(error) = file.upsert(&server).and_then(|_| file.save()) {
                    return fail(error);
                }
            }
            Err(LoginError::HostNotAllowed(host)) => {
                return fail(format!(
                    "the sign-in of '{name}' uses {host}, which is not on its allowed_hosts; add it and sign in again"
                ))
            }
            Err(error) => return fail(format!("sign-in to '{name}' could not start: {error}")),
        }
    };
    eprintln!(
        "Sign in to MCP server '{name}' on any device:\n\n  open  {}\n  enter {}\n",
        pending.verification_uri(),
        pending.user_code()
    );
    if let Some(complete) = pending.verification_uri_complete() {
        eprintln!("  (or open {complete})\n");
    }
    eprintln!("Waiting for the approval.");
    match pending.finish(LOGIN_TIMEOUT).await {
        Ok(tokens) => match tokens.save(context.store.as_ref(), &name) {
            Ok(()) => {
                println!("Signed in to '{name}'.");
                0
            }
            Err(error) => fail(format!("the sign-in could not be stored: {error}")),
        },
        Err(error) => fail(format!("sign-in to '{name}' failed: {error}")),
    }
}
