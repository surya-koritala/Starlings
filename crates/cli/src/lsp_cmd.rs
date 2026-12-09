//! `starlings lsp`: diagnostics for a file from an installed language
//! server, over the Language Server Protocol on the server's standard
//! input and output. Servers are the built-in table plus `[lsp.servers]`.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use kernel::config::client::{LspServerSettings, LspSettings};
use kernel::config::Config;
use serde_json::{json, Value};

const USAGE: &str = "\
Usage:
  starlings lsp [list]             The language servers and whether each is installed
  starlings lsp check <FILE>... [--json]
                                   Diagnostics for files from the server of their type

Servers come from a built-in table (rust-analyzer, pyright, typescript-language-server,
gopls, clangd) and from [lsp.servers.<name>] (command, args, extensions).";

/// The servers known without configuration.
fn builtin() -> Vec<(String, LspServerSettings)> {
    let server = |name: &str, command: &str, args: &[&str], extensions: &[&str], language: &str| {
        (
            name.to_string(),
            LspServerSettings {
                command: command.into(),
                args: args.iter().map(|arg| arg.to_string()).collect(),
                extensions: extensions
                    .iter()
                    .map(|extension| extension.to_string())
                    .collect(),
                language_id: Some(language.into()),
            },
        )
    };
    vec![
        server("rust", "rust-analyzer", &[], &["rs"], "rust"),
        server(
            "python",
            "pyright-langserver",
            &["--stdio"],
            &["py", "pyi"],
            "python",
        ),
        server(
            "typescript",
            "typescript-language-server",
            &["--stdio"],
            &["ts", "tsx", "js", "jsx", "mjs", "cjs"],
            "typescript",
        ),
        server("go", "gopls", &[], &["go"], "go"),
        server(
            "c",
            "clangd",
            &[],
            &["c", "h", "cc", "cpp", "cxx", "hpp"],
            "cpp",
        ),
    ]
}

/// The built-in servers with `[lsp.servers]` added or replacing by name.
pub fn servers(settings: &LspSettings) -> Vec<(String, LspServerSettings)> {
    let mut servers = builtin();
    for (name, server) in &settings.servers {
        match servers.iter_mut().find(|(known, _)| known == name) {
            Some(found) => found.1 = server.clone(),
            None => servers.push((name.clone(), server.clone())),
        }
    }
    servers
}

/// The server for `file`, by its extension.
pub fn server_for<'a>(
    servers: &'a [(String, LspServerSettings)],
    file: &Path,
) -> Option<&'a (String, LspServerSettings)> {
    let extension = file.extension()?.to_str()?;
    servers
        .iter()
        .find(|(_, server)| server.extensions.iter().any(|known| known == extension))
}

fn installed(command: &str) -> bool {
    let path = Path::new(command);
    if path.components().count() > 1 {
        return path.is_file();
    }
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|directory| {
            directory.join(command).is_file()
                || (cfg!(windows) && directory.join(format!("{command}.exe")).is_file())
                || (cfg!(windows) && directory.join(format!("{command}.cmd")).is_file())
        })
    })
}

/// One diagnostic of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// 1-based.
    pub line: u64,
    /// 1-based.
    pub column: u64,
    pub severity: &'static str,
    pub message: String,
    pub source: String,
}

fn diagnostics_of(params: &Value) -> Vec<Diagnostic> {
    params["diagnostics"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|diagnostic| Diagnostic {
            line: diagnostic["range"]["start"]["line"].as_u64().unwrap_or(0) + 1,
            column: diagnostic["range"]["start"]["character"]
                .as_u64()
                .unwrap_or(0)
                + 1,
            severity: match diagnostic["severity"].as_u64() {
                Some(1) | None => "error",
                Some(2) => "warning",
                Some(3) => "info",
                _ => "hint",
            },
            message: diagnostic["message"].as_str().unwrap_or("").to_string(),
            source: diagnostic["source"].as_str().unwrap_or("").to_string(),
        })
        .collect()
}

/// Write one protocol message.
pub fn send(writer: &mut impl Write, message: &Value) -> std::io::Result<()> {
    let body = message.to_string();
    write!(writer, "Content-Length: {}\r\n\r\n{body}", body.len())?;
    writer.flush()
}

/// Read one protocol message; `None` at the end of the stream.
pub fn receive(reader: &mut impl BufRead) -> Option<Value> {
    let mut length = None;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).ok()? == 0 {
            return None;
        }
        let header = header.trim();
        if header.is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse::<usize>().ok();
            }
        }
    }
    // A server's message is bounded so a wrong header cannot exhaust memory.
    let length = length.filter(|length| *length <= 64 * 1024 * 1024)?;
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

fn uri(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let mut encoded = String::from(if text.starts_with('/') {
        "file://"
    } else {
        "file:///"
    });
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' | b':' => {
                encoded.push(byte as char)
            }
            other => encoded.push_str(&format!("%{other:02X}")),
        }
    }
    encoded
}

/// Open `file` on a server whose messages arrive on `incoming` and wait for
/// its diagnostics. A server that publishes none within `timeout` has
/// nothing to report unless it never answered `initialize`.
pub fn exchange(
    incoming: &Receiver<Value>,
    writer: &mut impl Write,
    root: &Path,
    file: &Path,
    text: &str,
    language: &str,
    timeout: Duration,
) -> Result<Vec<Diagnostic>, String> {
    let io = |error: std::io::Error| format!("the server closed its input: {error}");
    let deadline = Instant::now() + timeout;
    let file_uri = uri(file);
    send(
        writer,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "processId": std::process::id(),
            "rootUri": uri(root),
            "capabilities": {"textDocument": {"publishDiagnostics": {"relatedInformation": false}}},
            "workspaceFolders": [{"uri": uri(root), "name": "workspace"}],
        }}),
    )
    .map_err(io)?;
    let mut initialized = false;
    let mut found: Option<Vec<Diagnostic>> = None;
    // Servers publish an empty list first and the real one after analysis:
    // keep the newest until the server has been quiet for a moment.
    let mut quiet = Duration::from_secs(2);
    loop {
        let now = Instant::now();
        let wait = if found.is_some() {
            quiet.min(deadline.saturating_duration_since(now))
        } else {
            deadline.saturating_duration_since(now)
        };
        let message = match incoming.recv_timeout(wait) {
            Ok(message) => message,
            Err(RecvTimeoutError::Timeout) if initialized => break,
            Err(RecvTimeoutError::Timeout) => {
                return Err(format!(
                    "the server did not answer within {} s",
                    timeout.as_secs()
                ))
            }
            Err(RecvTimeoutError::Disconnected) if found.is_some() => break,
            Err(RecvTimeoutError::Disconnected) => return Err("the server exited".into()),
        };
        if message["id"] == 1 && message.get("method").is_none() {
            if let Some(error) = message.get("error") {
                return Err(format!("the server refused to start: {error}"));
            }
            initialized = true;
            send(
                writer,
                &json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}),
            )
            .map_err(io)?;
            send(
                writer,
                &json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {"textDocument": {
                    "uri": file_uri, "languageId": language, "version": 1, "text": text,
                }}}),
            )
            .map_err(io)?;
        } else if message["method"] == "textDocument/publishDiagnostics"
            && message["params"]["uri"] == file_uri.as_str()
        {
            let diagnostics = diagnostics_of(&message["params"]);
            if !diagnostics.is_empty() {
                quiet = Duration::from_millis(500);
            }
            found = Some(diagnostics);
        } else if message.get("id").is_some() && message.get("method").is_some() {
            // A request from the server (configuration, progress): answer
            // with nothing so it does not wait.
            send(
                writer,
                &json!({"jsonrpc": "2.0", "id": message["id"], "result": null}),
            )
            .map_err(io)?;
        }
    }
    let _ = send(
        writer,
        &json!({"jsonrpc": "2.0", "id": 2, "method": "shutdown"}),
    );
    let _ = send(writer, &json!({"jsonrpc": "2.0", "method": "exit"}));
    Ok(found.unwrap_or_default())
}

/// Diagnostics of `file` from `server`, started for this one question.
pub fn check(
    server: &LspServerSettings,
    file: &Path,
    timeout: Duration,
) -> Result<Vec<Diagnostic>, String> {
    let file = file
        .canonicalize()
        .map_err(|error| format!("{}: {error}", file.display()))?;
    let text =
        std::fs::read_to_string(&file).map_err(|error| format!("{}: {error}", file.display()))?;
    let root = harness::instructions::workspace_root(file.parent().unwrap_or(Path::new("/")));
    let mut child = Command::new(&server.command)
        .args(&server.args)
        .current_dir(&root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("could not start {}: {error}", server.command))?;
    let mut stdin = child.stdin.take().ok_or("the server has no input")?;
    let stdout = child.stdout.take().ok_or("the server has no output")?;
    let (sender, incoming) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        while let Some(message) = receive(&mut reader) {
            if sender.send(message).is_err() {
                break;
            }
        }
    });
    let language = server
        .language_id
        .clone()
        .or_else(|| server.extensions.first().cloned())
        .unwrap_or_default();
    let result = exchange(
        &incoming, &mut stdin, &root, &file, &text, &language, timeout,
    );
    drop(stdin);
    // Give the server a moment to exit by itself, then end it.
    let waited = Instant::now();
    while waited.elapsed() < Duration::from_secs(2) {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return result;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    result
}

/// Run `starlings lsp ...`.
pub async fn run(args: &[String]) -> i32 {
    let flag = |name: &str| args.iter().any(|argument| argument == name);
    let config = match Config::try_load() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("starlings: {error}");
            return 1;
        }
    };
    let servers = servers(&config.lsp);
    let words: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .filter(|argument| !argument.starts_with('-'))
        .collect();
    match words.as_slice() {
        [] | ["list"] if !flag("--help") => {
            if !config.lsp.enabled {
                println!("Language servers are switched off ([lsp] enabled = false).");
            }
            for (name, server) in &servers {
                println!(
                    "{} {name:<12} {:<28} .{}",
                    if installed(&server.command) {
                        "✓"
                    } else {
                        "✗"
                    },
                    server.command,
                    server.extensions.join(" .")
                );
            }
            println!("\n✓ installed   ✗ not found on PATH");
            0
        }
        ["check", files @ ..] if !files.is_empty() => {
            if !config.lsp.enabled {
                eprintln!("starlings: language servers are switched off ([lsp] enabled = false)");
                return 1;
            }
            let timeout = Duration::from_secs(config.lsp.timeout_secs.max(1));
            let (mut errors, mut report) = (0, Vec::new());
            for file in files {
                let path = PathBuf::from(file);
                let Some((name, server)) = server_for(&servers, &path) else {
                    eprintln!("{file}: no language server handles this file type");
                    errors += 1;
                    continue;
                };
                if !installed(&server.command) {
                    eprintln!("{file}: {} ({name}) is not installed", server.command);
                    errors += 1;
                    continue;
                }
                let server = server.clone();
                let checked = tokio::task::spawn_blocking(move || check(&server, &path, timeout))
                    .await
                    .unwrap_or_else(|error| Err(error.to_string()));
                match checked {
                    Ok(diagnostics) => {
                        errors += diagnostics
                            .iter()
                            .filter(|diagnostic| diagnostic.severity == "error")
                            .count();
                        if diagnostics.is_empty() && !flag("--json") {
                            println!("{file}: no diagnostics");
                        }
                        for diagnostic in diagnostics {
                            if flag("--json") {
                                report.push(json!({"file": file, "line": diagnostic.line, "column": diagnostic.column, "severity": diagnostic.severity, "message": diagnostic.message, "source": diagnostic.source}));
                            } else {
                                println!(
                                    "{file}:{}:{}: {}: {}",
                                    diagnostic.line,
                                    diagnostic.column,
                                    diagnostic.severity,
                                    starlings_tui::chat::sanitize_lines(&diagnostic.message)
                                );
                            }
                        }
                    }
                    Err(error) => {
                        eprintln!("{file}: {error}");
                        errors += 1;
                    }
                }
            }
            if flag("--json") {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).unwrap_or_default()
                );
            }
            i32::from(errors > 0)
        }
        _ => {
            println!("{USAGE}");
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_framed_with_their_length() {
        let mut wire = Vec::new();
        send(
            &mut wire,
            &json!({"jsonrpc": "2.0", "id": 1, "result": {"ok": true}}),
        )
        .unwrap();
        send(&mut wire, &json!({"method": "é"})).unwrap();
        let mut reader = BufReader::new(wire.as_slice());
        assert_eq!(receive(&mut reader).unwrap()["result"]["ok"], true);
        assert_eq!(receive(&mut reader).unwrap()["method"], "é");
        assert!(receive(&mut reader).is_none());
    }

    #[test]
    fn a_file_is_opened_after_initialize_and_its_diagnostics_returned() {
        let root = Path::new("/work/app");
        let file = root.join("src/main file.rs");
        let (sender, incoming) = std::sync::mpsc::channel();
        sender
            .send(json!({"jsonrpc": "2.0", "id": 1, "result": {"capabilities": {}}}))
            .unwrap();
        sender.send(json!({"jsonrpc": "2.0", "id": 7, "method": "workspace/configuration", "params": {}})).unwrap();
        sender.send(json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": "file:///work/app/src/other.rs", "diagnostics": [{"message": "elsewhere"}]}})).unwrap();
        sender.send(json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {
            "uri": "file:///work/app/src/main%20file.rs",
            "diagnostics": [{"range": {"start": {"line": 2, "character": 4}}, "severity": 2, "message": "unused variable", "source": "rustc"}],
        }})).unwrap();
        drop(sender);
        let mut written = Vec::new();
        let diagnostics = exchange(
            &incoming,
            &mut written,
            root,
            &file,
            "fn main() {}",
            "rust",
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(
            diagnostics,
            [Diagnostic {
                line: 3,
                column: 5,
                severity: "warning",
                message: "unused variable".into(),
                source: "rustc".into()
            }]
        );
        let mut reader = BufReader::new(written.as_slice());
        let methods: Vec<String> = std::iter::from_fn(|| receive(&mut reader))
            .map(|message| message["method"].as_str().unwrap_or("(answer)").to_string())
            .collect();
        assert_eq!(
            methods,
            [
                "initialize",
                "initialized",
                "textDocument/didOpen",
                "(answer)",
                "shutdown",
                "exit"
            ]
        );
    }

    #[test]
    fn a_silent_server_is_an_error_and_servers_are_chosen_by_extension() {
        let (_sender, incoming) = std::sync::mpsc::channel::<Value>();
        let error = exchange(
            &incoming,
            &mut Vec::new(),
            Path::new("/w"),
            Path::new("/w/a.rs"),
            "",
            "rust",
            Duration::from_millis(100),
        )
        .unwrap_err();
        assert!(error.contains("did not answer"), "{error}");

        let mut settings = LspSettings::default();
        settings.servers.insert(
            "rust".into(),
            LspServerSettings {
                command: "/opt/ra".into(),
                extensions: vec!["rs".into()],
                ..Default::default()
            },
        );
        settings.servers.insert(
            "zig".into(),
            LspServerSettings {
                command: "zls".into(),
                extensions: vec!["zig".into()],
                ..Default::default()
            },
        );
        let servers = servers(&settings);
        assert_eq!(
            server_for(&servers, Path::new("a.rs")).unwrap().1.command,
            "/opt/ra"
        );
        assert_eq!(server_for(&servers, Path::new("b.zig")).unwrap().0, "zig");
        assert_eq!(
            server_for(&servers, Path::new("c.tsx")).unwrap().0,
            "typescript"
        );
        assert!(server_for(&servers, Path::new("README")).is_none());
    }
}
