//! Code execution: `execute_code` runs a Python script that calls tools.
//!
//! The script runs as a background command of the agent's sandbox, the
//! command the gate admitted with this tool's declaration (execute, with the
//! approval `run_command` needs, so it is never a way around that approval).
//! It reaches tools through the
//! `starlings_tools` module ([`exec`]), whose calls travel as frames on the
//! command's standard output; the driver runs each one with
//! [`DriverContext::call_tool`], so every nested call is authorized like a
//! call the model made itself, and writes the reply to the script's standard
//! input. A named `session` keeps the interpreter (and its variables) alive
//! between calls.

use super::{DriverClass, DriverContext, DriverSettings, DriverTool, Family};
use crate::tools::ApprovalPolicy;
use futures_core::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

pub mod exec;

/// Tool name.
pub const EXECUTE_CODE_TOOL: &str = "execute_code";

/// `[code_execution]` table of `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CodeSettings {
    /// Offer `execute_code`.
    pub enabled: bool,
    /// Python interpreter run in the sandbox.
    pub interpreter: String,
    /// Seconds one call may run when the call gives no `timeout_secs`
    /// (0: until the script ends).
    pub timeout_secs: u64,
    /// Tools a script may call. Empty: every tool the agent may call.
    pub allowed_tools: Vec<String>,
    /// Most tool calls one script makes (0: no limit).
    pub max_tool_calls: u32,
    /// Most bytes of output returned to the model (0: all of it).
    pub max_output_bytes: usize,
}

impl Default for CodeSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            interpreter: "python3".into(),
            timeout_secs: 900,
            allowed_tools: Vec::new(),
            max_tool_calls: 0,
            max_output_bytes: 0,
        }
    }
}

impl CodeSettings {
    /// Whether nothing is set (the table is then left out when saving).
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

/// The family's entry in [`super::FAMILIES`].
pub const FAMILY: Family = Family {
    name: "code",
    tools,
    available,
    call,
};

fn tools() -> Vec<DriverTool> {
    vec![DriverTool::new(
        EXECUTE_CODE_TOOL,
        DriverClass::Exec,
        "Run a Python script in the sandbox. It can call any of your tools: `tools.read_file(path=\"a.txt\")` or `tools.call(\"grep\", {\"pattern\": \"x\"})` return the tool's result (a failed call raises tools.ToolError). Use it to chain many tool calls, loop over results or compute without a model turn per step. Returns what the script printed and any traceback. With `session`, variables and imports persist across calls with the same name; `reset` starts that session fresh. Standard input is reserved for tool replies.",
        json!({
            "type": "object",
            "properties": {
                "code": {"type": "string", "description": "Python source"},
                "session": {"type": "string", "description": "Name of a persistent interpreter to run in"},
                "reset": {"type": "boolean", "description": "Restart the session first"},
                "timeout_secs": {"type": "integer", "minimum": 0, "description": "0: no limit"}
            },
            "required": ["code"],
            "additionalProperties": false
        }),
    )
    // It runs a program like `run_command` and needs the same approval.
    .with_approval(ApprovalPolicy::User)
    // The script's own `timeout_secs` bounds a call; this only stops a
    // driver that stopped answering.
    .with_timeout(Duration::from_secs(7 * 24 * 3600))]
}

fn available(tool: &str, settings: &DriverSettings) -> bool {
    tool != EXECUTE_CODE_TOOL || settings.code.enabled
}

fn call<'a>(
    tool: &'a str,
    arguments: Value,
    context: &'a DriverContext,
) -> BoxFuture<'a, Result<Value, String>> {
    Box::pin(async move {
        match tool {
            EXECUTE_CODE_TOOL => {
                if !context.settings.code.enabled {
                    return Err(
                        "execute_code is turned off (`[code_execution] enabled = false`)".into(),
                    );
                }
                exec::execute(&arguments, context).await
            }
            _ => Err(format!("no driver serves '{tool}'")),
        }
    })
}
