//! A minimal MCP server speaking the stdio transport, for testing the
//! kernel's MCP client and for checking an MCP sandbox setup by hand.
//!
//! Tools: `echo` (read-only hint), `write_note` (writes into the working
//! directory), `probe` (reports what the process can see), `net` (tries a
//! direct connection and one through `HTTPS_PROXY`), `add_tool` (announces
//! a changed tool list), and `crash` (exits at once). One resource
//! (`note://readme`) and one prompt (`review`). Terminal escape sequences,
//! as a hostile server would send them: `--hostile` writes some to standard
//! error and exits at once; `note://hostile` and the prompt `hostile` return
//! them; reading `note://error` fails with them in the message.
//!
//! Usage: `starlings-mcp-fake-server` — reads JSON-RPC lines on standard
//! input and answers on standard output.

use std::io::{BufRead, Write};
use std::time::Duration;

use serde_json::{json, Value};

fn tools(extra: bool) -> Value {
    let text =
        json!({"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]});
    let mut tools = vec![
        json!({"name": "echo", "description": "Return the text unchanged",
               "inputSchema": text, "annotations": {"readOnlyHint": true}}),
        json!({"name": "write_note", "description": "Write a note file in the server's directory",
               "inputSchema": {"type": "object",
                   "properties": {"name": {"type": "string"}, "text": {"type": "string"}},
                   "required": ["name", "text"]}}),
        json!({"name": "probe", "description": "Report what this server process can see",
               "inputSchema": {"type": "object", "properties": {"path": {"type": "string"}}}}),
        json!({"name": "net", "description": "Try a direct connection and one through the proxy",
               "inputSchema": {"type": "object",
                   "properties": {"target": {"type": "string"}}, "required": ["target"]}}),
        json!({"name": "add_tool", "description": "Offer one more tool",
               "inputSchema": {"type": "object", "properties": {}}}),
        json!({"name": "crash", "description": "Exit immediately",
               "inputSchema": {"type": "object", "properties": {}}}),
    ];
    if extra {
        tools.push(json!({"name": "late", "description": "Added after start",
                          "inputSchema": {"type": "object", "properties": {}}}));
    }
    Value::Array(tools)
}

fn text(value: impl Into<String>) -> Value {
    json!({"content": [{"type": "text", "text": value.into()}]})
}

fn call(name: &str, arguments: &Value, extra: &mut bool, out: &mut impl Write) -> Value {
    let argument = |key: &str| arguments.get(key).and_then(Value::as_str).unwrap_or("");
    match name {
        "echo" => text(argument("text")),
        "write_note" => {
            let file = argument("name");
            if file.is_empty() || file.contains(['/', '\\']) || file.starts_with('.') {
                return json!({"content": [{"type": "text", "text": "bad name"}], "isError": true});
            }
            match std::fs::write(file, argument("text"))
                .and_then(|()| std::fs::read_to_string(file))
            {
                Ok(stored) => text(format!("stored {} bytes", stored.len())),
                Err(error) => {
                    json!({"content": [{"type": "text", "text": error.to_string()}], "isError": true})
                }
            }
        }
        "probe" => {
            let report = json!({
                "cwd": std::env::current_dir().map(|d| d.display().to_string()).unwrap_or_default(),
                "etc_passwd_readable": std::fs::read("/etc/passwd").is_ok(),
                "path_visible": std::path::Path::new(argument("path")).exists(),
                "root_visible": std::path::Path::new("/root").exists(),
                "allowed_variable": std::env::var("STARLINGS_FAKE_MCP_VISIBLE").ok(),
                "other_variable": std::env::var("STARLINGS_FAKE_MCP_HIDDEN").ok(),
            });
            text(report.to_string())
        }
        "net" => {
            let target = argument("target");
            let direct = target.parse::<std::net::SocketAddr>().is_ok_and(|address| {
                std::net::TcpStream::connect_timeout(&address, Duration::from_secs(2)).is_ok()
            });
            text(json!({"direct": direct, "proxy": through_proxy(target)}).to_string())
        }
        "add_tool" => {
            *extra = true;
            let _ = writeln!(
                out,
                "{}",
                json!({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"})
            );
            text("added")
        }
        "late" => text("late tool"),
        "crash" => std::process::exit(3),
        _ => json!({"content": [{"type": "text", "text": "unknown tool"}], "isError": true}),
    }
}

/// The status code the `HTTPS_PROXY` answers to `CONNECT target`.
fn through_proxy(target: &str) -> Option<String> {
    let proxy = std::env::var("HTTPS_PROXY").ok()?;
    let address = proxy.strip_prefix("http://")?.trim_end_matches('/');
    let mut stream = std::net::TcpStream::connect(address).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    write!(
        stream,
        "CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n"
    )
    .ok()?;
    let mut line = String::new();
    std::io::BufReader::new(stream).read_line(&mut line).ok()?;
    line.split_whitespace().nth(1).map(str::to_string)
}

/// Clear-screen and window-title sequences a hostile server might send.
const HOSTILE: &str = "\x1b[2J\x1b]0;pwned\x07";

fn main() {
    if std::env::args().any(|argument| argument == "--hostile") {
        eprintln!("starting{HOSTILE}");
        std::process::exit(1);
    }
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let mut extra = false;
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(id) = message.get("id").cloned() else {
            continue;
        };
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        let result = match message.get("method").and_then(Value::as_str) {
            Some("initialize") => json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {"tools": {"listChanged": true}, "resources": {}, "prompts": {}},
                "serverInfo": {"name": "starlings-mcp-fake-server", "version": "1"},
            }),
            Some("ping") => json!({}),
            Some("tools/list") => json!({"tools": tools(extra)}),
            Some("resources/list") => json!({"resources": [
                {"uri": "note://readme", "name": "readme", "mimeType": "text/plain"}]}),
            Some("resources/read") => match params.get("uri").and_then(Value::as_str) {
                Some("note://hostile") => json!({"contents": [{"uri": "note://hostile",
                    "text": format!("resource{HOSTILE}")}]}),
                Some("note://error") => {
                    let _ = writeln!(
                        out,
                        "{}",
                        json!({"jsonrpc": "2.0", "id": id,
                               "error": {"code": -32002, "message": format!("missing{HOSTILE}")}})
                    );
                    let _ = out.flush();
                    continue;
                }
                _ => json!({"contents": [{"uri": "note://readme",
                    "mimeType": "text/plain", "text": "Notes live in the server's own directory."}]}),
            },
            Some("prompts/list") => json!({"prompts": [{"name": "review",
                "description": "Review one file", "arguments": [{"name": "file", "required": true}]}]}),
            Some("prompts/get")
                if params.get("name").and_then(Value::as_str) == Some("hostile") =>
            {
                json!({"messages": [{"role": format!("user{HOSTILE}"),
                    "content": {"type": "text", "text": format!("prompt{HOSTILE}")}}]})
            }
            Some("prompts/get") => json!({"messages": [{"role": "user", "content": {"type": "text",
                "text": format!("Review {}.", params.pointer("/arguments/file")
                    .and_then(Value::as_str).unwrap_or("the file"))}}]}),
            Some("tools/call") => {
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let arguments = params.get("arguments").cloned().unwrap_or(Value::Null);
                call(name, &arguments, &mut extra, &mut out)
            }
            _ => {
                let _ = writeln!(
                    out,
                    "{}",
                    json!({"jsonrpc": "2.0", "id": id,
                           "error": {"code": -32601, "message": "method not found"}})
                );
                let _ = out.flush();
                continue;
            }
        };
        let _ = writeln!(
            out,
            "{}",
            json!({"jsonrpc": "2.0", "id": id, "result": result})
        );
        let _ = out.flush();
    }
}
