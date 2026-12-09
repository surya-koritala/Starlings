//! The `execute_code` runner: starts the interpreter as a background
//! command of the agent, serves its tool calls and collects its output.
//!
//! Wire format on the command's standard output: `\x1e<nonce> CALL <json>\n`
//! asks for a tool call and `\x1e<nonce> DONE <json>\n` ends a cell; any
//! other text is the script's own output. Each reply is one JSON line on
//! standard input. Every command, read and write goes through
//! [`DriverContext::call_tool`], so the gate decides each one.

use super::{CodeSettings, EXECUTE_CODE_TOOL};
use crate::drivers::{optional_str, required_str, DriverContext};
use crate::AgentId;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Runs in the interpreter: reads cells, runs them, frames tool calls.
pub const BOOTSTRAP: &str = r#"import sys, json, traceback, types
N = sys.argv[1]
OUT = sys.stdout
PIPE = len(sys.argv) < 3
class ToolError(Exception):
    pass
def frame(kind, body):
    OUT.write("\x1e" + N + " " + kind + " " + json.dumps(body) + "\n")
    OUT.flush()
def call(tool, arguments=None, **kwargs):
    if not PIPE:
        raise ToolError("tool calls need a sandbox with background commands and standard input")
    request = dict(arguments or {})
    request.update(kwargs)
    frame("CALL", {"tool": tool, "arguments": request})
    line = sys.stdin.readline()
    if not line:
        raise ToolError("the tool channel closed")
    reply = json.loads(line)
    if reply.get("error") is not None:
        raise ToolError(reply["error"])
    return reply.get("result")
scope = {"__name__": "__main__"}
def run(cell):
    if "module" in cell:
        module = types.ModuleType("starlings_tools")
        module.call = call
        module.ToolError = ToolError
        exec(cell["module"], module.__dict__)
        sys.modules["starlings_tools"] = module
        scope["tools"] = module
    error = None
    try:
        exec(compile(cell["code"], "<execute_code>", "exec"), scope)
    except SystemExit as stop:
        if stop.code not in (None, 0):
            error = "SystemExit: " + str(stop.code)
    except BaseException:
        error = traceback.format_exc()
    sys.stderr.flush()
    frame("DONE", {"error": error})
if PIPE:
    while True:
        line = sys.stdin.readline()
        if not line:
            break
        run(json.loads(line))
else:
    run(json.loads(sys.argv[2]))
"#;

/// The `starlings_tools` module a script imports, for `tools`.
pub fn tools_module(tools: &[String]) -> String {
    format!(
        r#""""Your Starlings tools: tools.<name>(**arguments) or tools.call(name, arguments)."""
TOOLS = {}
def _bind(name):
    def tool(arguments=None, **kwargs):
        return call(name, arguments, **kwargs)
    tool.__name__ = name
    return tool
for _name in TOOLS:
    if _name.isidentifier():
        globals()[_name] = _bind(_name)
def __getattr__(name):
    if name.startswith("_"):
        raise AttributeError(name)
    return _bind(name)
"#,
        serde_json::to_string(tools).unwrap_or_else(|_| "[]".into())
    )
}

/// One frame the script printed.
#[derive(Debug, Clone, PartialEq)]
pub enum Frame {
    /// A tool call.
    Call {
        /// Tool name.
        tool: String,
        /// Its arguments.
        arguments: Value,
    },
    /// The cell ended; `error` is its traceback.
    Done {
        /// Traceback or exit reason.
        error: Option<String>,
    },
}

/// Splits the command's standard output into the script's text and frames.
#[derive(Debug, Default)]
pub struct FrameReader {
    marker: String,
    pending: String,
}

impl FrameReader {
    /// A reader for frames tagged with `nonce`.
    pub fn new(nonce: &str) -> Self {
        Self {
            marker: format!("\u{1e}{nonce} "),
            pending: String::new(),
        }
    }

    /// Feed new output; returns the plain text and the complete frames.
    pub fn feed(&mut self, chunk: &str) -> (String, Vec<Frame>) {
        self.pending.push_str(chunk);
        let mut text = String::new();
        let mut frames = Vec::new();
        loop {
            if let Some(start) = self.pending.find(&self.marker) {
                let Some(end) = self.pending[start..].find('\n').map(|at| start + at) else {
                    text.push_str(&self.pending[..start]);
                    self.pending.drain(..start);
                    break;
                };
                text.push_str(&self.pending[..start]);
                let line = self.pending[start + self.marker.len()..end].to_string();
                self.pending.drain(..=end);
                if let Some(frame) = parse_frame(&line) {
                    frames.push(frame);
                }
                continue;
            }
            // Keep a tail that may be the start of a marker.
            let keep = (1..self.marker.len().min(self.pending.len() + 1))
                .rev()
                .find(|length| {
                    self.pending.is_char_boundary(self.pending.len() - length)
                        && self
                            .marker
                            .starts_with(&self.pending[self.pending.len() - length..])
                })
                .unwrap_or(0);
            let cut = self.pending.len() - keep;
            text.push_str(&self.pending[..cut]);
            self.pending.drain(..cut);
            break;
        }
        (text, frames)
    }

    /// Whatever text is left when the command ended.
    pub fn finish(&mut self) -> String {
        std::mem::take(&mut self.pending)
    }
}

fn parse_frame(line: &str) -> Option<Frame> {
    let (kind, body) = line.split_once(' ')?;
    let body: Value = serde_json::from_str(body).ok()?;
    match kind {
        "CALL" => Some(Frame::Call {
            tool: body.get("tool")?.as_str()?.to_string(),
            arguments: body.get("arguments").cloned().unwrap_or_else(|| json!({})),
        }),
        "DONE" => Some(Frame::Done {
            error: body
                .get("error")
                .and_then(Value::as_str)
                .map(str::to_string),
        }),
        _ => None,
    }
}

/// A persistent interpreter of one agent.
struct Session {
    process_id: String,
    nonce: String,
}

type SessionSlot = Arc<tokio::sync::Mutex<Option<Session>>>;
type SessionTable = Mutex<HashMap<(AgentId, String), SessionSlot>>;

fn sessions() -> &'static SessionTable {
    static SESSIONS: OnceLock<SessionTable> = OnceLock::new();
    SESSIONS.get_or_init(Default::default)
}

/// What one cell produced.
struct CellOutcome {
    output: String,
    stderr: String,
    error: Option<String>,
    tool_calls: u32,
    /// The interpreter is still running.
    alive: bool,
}

/// Bound `text` to `max` bytes (0: no bound), keeping its start and end.
fn bounded(text: String, max: usize) -> (String, bool) {
    if max == 0 || text.len() <= max {
        return (text, false);
    }
    let mut head = max / 2;
    while !text.is_char_boundary(head) {
        head -= 1;
    }
    let mut tail = text.len() - max / 2;
    while !text.is_char_boundary(tail) {
        tail += 1;
    }
    let omitted = tail - head;
    (
        format!(
            "{}\n[... {omitted} bytes omitted ...]\n{}",
            &text[..head],
            &text[tail..]
        ),
        true,
    )
}

/// Run one `execute_code` call.
pub async fn execute(arguments: &Value, context: &DriverContext) -> Result<Value, String> {
    let code = required_str(arguments, "code")?.to_string();
    let settings = context.settings.code.clone();
    let timeout = arguments
        .get("timeout_secs")
        .and_then(Value::as_u64)
        .unwrap_or(settings.timeout_secs);
    let deadline = (timeout > 0).then(|| Instant::now() + Duration::from_secs(timeout));
    let started = Instant::now();
    let session_name = optional_str(arguments, "session").map(str::to_string);
    let reset = arguments
        .get("reset")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let module = tools_module(&callable_tools(context, &settings));

    let Some(name) = session_name else {
        let (process_id, nonce) = match start(context, &settings).await? {
            Some(started) => started,
            None => return one_shot(context, &settings, &code, started).await,
        };
        let cell = json!({"module": module, "code": code});
        let outcome = run_cell(context, &settings, &process_id, &nonce, &cell, deadline).await;
        let _ = context
            .call_tool("process_kill", json!({"process_id": process_id}))
            .await;
        return report(outcome?, &settings, started, None, false);
    };

    let agent = context.agent()?;
    let slot = sessions()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .entry((agent, name.clone()))
        .or_default()
        .clone();
    let mut session = slot.lock().await;
    if reset {
        if let Some(old) = session.take() {
            let _ = context
                .call_tool("process_kill", json!({"process_id": old.process_id}))
                .await;
        }
    }
    let mut restarted = false;
    let fresh = match session.as_ref() {
        Some(existing) => !running(context, &existing.process_id).await,
        None => true,
    };
    if fresh {
        restarted = session.is_some() && !reset;
        let (process_id, nonce) = start(context, &settings).await?.ok_or_else(|| {
            "sessions need a sandbox with background commands and standard input (the Linux process sandbox)".to_string()
        })?;
        *session = Some(Session { process_id, nonce });
    }
    let current = session.as_ref().expect("session was just set");
    let mut cell = json!({"code": code});
    if fresh {
        cell["module"] = module.into();
    }
    let outcome = run_cell(
        context,
        &settings,
        &current.process_id,
        &current.nonce,
        &cell,
        deadline,
    )
    .await;
    match &outcome {
        Ok(outcome) if outcome.alive => {}
        _ => {
            if let Some(old) = session.take() {
                let _ = context
                    .call_tool("process_kill", json!({"process_id": old.process_id}))
                    .await;
            }
        }
    }
    report(outcome?, &settings, started, Some(&name), restarted)
}

/// Tools a script may call: the registry's, limited by `allowed_tools`.
fn callable_tools(context: &DriverContext, settings: &CodeSettings) -> Vec<String> {
    let mut tools: Vec<String> = match context.kernel() {
        Ok(kernel) => kernel.tool_registry.list_tools(),
        Err(_) => Vec::new(),
    };
    tools.retain(|tool| tool != EXECUTE_CODE_TOOL && allowed(settings, tool));
    tools.sort();
    tools
}

fn allowed(settings: &CodeSettings, tool: &str) -> bool {
    tool != EXECUTE_CODE_TOOL
        && (settings.allowed_tools.is_empty() || settings.allowed_tools.iter().any(|t| t == tool))
}

/// Start the interpreter as a background command with an open standard
/// input. `None` when this sandbox cannot keep one open.
async fn start(
    context: &DriverContext,
    settings: &CodeSettings,
) -> Result<Option<(String, String)>, String> {
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let started = context
        .launch(&json!({
            "command": settings.interpreter,
            "args": ["-u", "-c", BOOTSTRAP, nonce],
            "background": true,
            "stdin": true,
        }))
        .await;
    match started {
        Ok(reply) => {
            let process_id = reply
                .get("process_id")
                .and_then(Value::as_str)
                .ok_or("the interpreter did not start in the background")?;
            Ok(Some((process_id.to_string(), nonce)))
        }
        Err(error)
            if error.contains("Linux process sandbox") || error.contains("not supported") =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

async fn running(context: &DriverContext, process_id: &str) -> bool {
    context
        .call_tool("process_list", json!({"process_id": process_id}))
        .await
        .ok()
        .and_then(|reply| {
            reply["processes"]
                .get(0)
                .map(|job| job["status"] == "running")
        })
        .unwrap_or(false)
}

/// Send one cell and serve its tool calls until it is done.
async fn run_cell(
    context: &DriverContext,
    settings: &CodeSettings,
    process_id: &str,
    nonce: &str,
    cell: &Value,
    deadline: Option<Instant>,
) -> Result<CellOutcome, String> {
    let write = |data: String| {
        context.call_tool(
            "process_input",
            json!({"process_id": process_id, "input": data, "newline": false}),
        )
    };
    write(format!("{cell}\n")).await?;
    let mut reader = FrameReader::new(nonce);
    let mut outcome = CellOutcome {
        output: String::new(),
        stderr: String::new(),
        error: None,
        tool_calls: 0,
        alive: true,
    };
    loop {
        let wait_secs = match deadline {
            Some(deadline) => {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    outcome.error = Some(format!(
                        "the script timed out and was stopped (timeout_secs {})",
                        settings.timeout_secs.max(1)
                    ));
                    outcome.alive = false;
                    return Ok(outcome);
                }
                left.as_secs().clamp(1, 5)
            }
            None => 5,
        };
        let reply = context
            .call_tool(
                "process_wait",
                json!({"process_id": process_id, "timeout_secs": wait_secs, "until_output": true}),
            )
            .await?;
        outcome
            .stderr
            .push_str(reply["stderr"].as_str().unwrap_or_default());
        let (text, frames) = reader.feed(reply["stdout"].as_str().unwrap_or_default());
        outcome.output.push_str(&text);
        for frame in frames {
            match frame {
                Frame::Done { error } => {
                    outcome.error = error;
                    return Ok(outcome);
                }
                Frame::Call { tool, arguments } => {
                    outcome.tool_calls += 1;
                    let result = if !allowed(settings, &tool) {
                        Err(format!("{tool} is not callable from execute_code"))
                    } else if settings.max_tool_calls > 0
                        && outcome.tool_calls > settings.max_tool_calls
                    {
                        Err(format!(
                            "this script reached its limit of {} tool calls",
                            settings.max_tool_calls
                        ))
                    } else {
                        context.call_tool(&tool, arguments).await
                    };
                    let line = match result {
                        Ok(result) => json!({"result": result}),
                        Err(error) => json!({"error": error}),
                    };
                    write(format!("{line}\n")).await?;
                }
            }
        }
        if reply["status"] != "running" {
            outcome.output.push_str(&reader.finish());
            outcome.alive = false;
            outcome.error = Some(format!(
                "the interpreter ended ({}, exit code {})",
                reply["status"].as_str().unwrap_or("ended"),
                reply["exit_code"]
            ));
            return Ok(outcome);
        }
    }
}

/// A sandbox without background commands: run the script once in the
/// foreground; tool calls raise an error explaining why.
async fn one_shot(
    context: &DriverContext,
    settings: &CodeSettings,
    code: &str,
    started: Instant,
) -> Result<Value, String> {
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let cell = json!({"code": code}).to_string();
    let reply = context
        .launch(&json!({
            "command": settings.interpreter,
            "args": ["-u", "-c", BOOTSTRAP, nonce, cell],
        }))
        .await?;
    let mut reader = FrameReader::new(&nonce);
    let (mut output, frames) = reader.feed(reply["stdout"].as_str().unwrap_or_default());
    output.push_str(&reader.finish());
    let error = frames
        .into_iter()
        .find_map(|frame| match frame {
            Frame::Done { error } => Some(error),
            Frame::Call { .. } => None,
        })
        .unwrap_or_else(|| {
            Some(format!(
                "the interpreter ended (exit code {})",
                reply["exit_code"]
            ))
        });
    report(
        CellOutcome {
            output,
            stderr: reply["stderr"].as_str().unwrap_or_default().to_string(),
            error,
            tool_calls: 0,
            alive: false,
        },
        settings,
        started,
        None,
        false,
    )
}

fn report(
    outcome: CellOutcome,
    settings: &CodeSettings,
    started: Instant,
    session: Option<&str>,
    restarted: bool,
) -> Result<Value, String> {
    let (output, truncated) = bounded(outcome.output, settings.max_output_bytes);
    let (stderr, _) = bounded(outcome.stderr, settings.max_output_bytes);
    let mut result = json!({
        "status": if outcome.error.is_some() { "error" } else { "ok" },
        "output": output,
        "tool_calls": outcome.tool_calls,
        "duration_ms": u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    });
    if !stderr.is_empty() {
        result["stderr"] = stderr.into();
    }
    if let Some(error) = outcome.error {
        result["error"] = error.into();
    }
    if truncated {
        result["output_truncated"] = true.into();
    }
    if let Some(session) = session {
        result["session"] = session.into();
        if restarted {
            result["session_restarted"] = true.into();
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_split_from_text_across_chunks() {
        let mut reader = FrameReader::new("abc");
        let (text, frames) = reader.feed("hello\n\u{1e}ab");
        assert_eq!(text, "hello\n");
        assert!(frames.is_empty());
        let (text, frames) =
            reader.feed("c CALL {\"tool\":\"grep\",\"arguments\":{\"pattern\":\"x\"}}\nmore");
        assert_eq!(text, "more");
        assert_eq!(
            frames,
            vec![Frame::Call {
                tool: "grep".into(),
                arguments: json!({"pattern": "x"})
            }]
        );
        let (_, frames) = reader.feed("\u{1e}abc DONE {\"error\":null}\n");
        assert_eq!(frames, vec![Frame::Done { error: None }]);
        // Another nonce is plain text.
        let (text, frames) = reader.feed("\u{1e}zzz DONE {}\n");
        assert_eq!(text, "\u{1e}zzz DONE {}\n");
        assert!(frames.is_empty());
    }

    #[test]
    fn output_is_bounded_at_both_ends() {
        let (text, cut) = bounded("a".repeat(50) + &"b".repeat(50), 20);
        assert!(cut && text.starts_with("aaaaaaaaaa\n[...") && text.ends_with("bbbbbbbbbb"));
        assert_eq!(bounded("short".into(), 0), ("short".into(), false));
    }

    #[test]
    fn allowed_tools_limit_what_a_script_calls() {
        let mut settings = CodeSettings::default();
        assert!(allowed(&settings, "read_file") && !allowed(&settings, EXECUTE_CODE_TOOL));
        settings.allowed_tools = vec!["grep".into()];
        assert!(allowed(&settings, "grep") && !allowed(&settings, "read_file"));
    }

    fn python() -> Option<&'static str> {
        ["python3", "/usr/bin/python3"].into_iter().find(|program| {
            std::process::Command::new(program)
                .arg("-c")
                .arg("pass")
                .output()
                .is_ok_and(|output| output.status.success())
        })
    }

    /// Drive the bootstrap directly with a fake tool server: the frames,
    /// the generated module and persistent state across cells.
    #[test]
    fn the_bootstrap_calls_tools_and_keeps_state() {
        use std::io::{BufRead, BufReader, Write};
        let Some(python) = python() else {
            eprintln!("python3 not found; skipped");
            return;
        };
        let mut child = std::process::Command::new(python)
            .args(["-u", "-c", BOOTSTRAP, "n1"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let module = tools_module(&["read_file".into()]);
        let mut send = |value: Value| writeln!(stdin, "{value}").unwrap();
        send(
            json!({"module": module, "code": "x = tools.read_file(path='a')\nprint('got', x)\ntry:\n    tools.call('grep', {'p': 1})\nexcept tools.ToolError as e:\n    print('err', e)"}),
        );
        let mut reader = FrameReader::new("n1");
        let mut text = String::new();
        let mut calls = Vec::new();
        let mut line = String::new();
        loop {
            line.clear();
            stdout.read_line(&mut line).unwrap();
            let (plain, frames) = reader.feed(&line);
            text.push_str(&plain);
            let mut done = false;
            for frame in frames {
                match frame {
                    Frame::Call { tool, arguments } => {
                        calls.push((tool.clone(), arguments));
                        if tool == "read_file" {
                            send(json!({"result": "content"}));
                        } else {
                            send(json!({"error": "denied"}));
                        }
                    }
                    Frame::Done { error } => {
                        assert_eq!(error, None);
                        done = true;
                    }
                }
            }
            if done {
                break;
            }
        }
        assert_eq!(text, "got content\nerr denied\n");
        assert_eq!(calls[0], ("read_file".into(), json!({"path": "a"})));
        assert_eq!(calls[1], ("grep".into(), json!({"p": 1})));

        // State persists; an exception ends the cell with its traceback.
        send(json!({"code": "print(x)\n1/0"}));
        let mut error = None;
        while error.is_none() {
            line.clear();
            stdout.read_line(&mut line).unwrap();
            let (plain, frames) = reader.feed(&line);
            text.push_str(&plain);
            for frame in frames {
                if let Frame::Done { error: e } = frame {
                    error = Some(e);
                }
            }
        }
        assert!(text.ends_with("content\n"));
        assert!(error.unwrap().unwrap().contains("ZeroDivisionError"));
        drop(stdin);
        assert!(child.wait().unwrap().success());
    }

    #[test]
    fn the_one_shot_bootstrap_reports_that_tools_need_a_channel() {
        let Some(python) = python() else {
            return;
        };
        let cell = json!({"code": "print('hi')\ntools_ok = False\nimport sys"}).to_string();
        let output = std::process::Command::new(python)
            .args(["-u", "-c", BOOTSTRAP, "n2", &cell])
            .output()
            .unwrap();
        let mut reader = FrameReader::new("n2");
        let (text, frames) = reader.feed(&String::from_utf8_lossy(&output.stdout));
        assert_eq!(text, "hi\n");
        assert_eq!(frames, vec![Frame::Done { error: None }]);
    }
}
