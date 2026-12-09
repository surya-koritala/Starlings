//! Integrations: connections, chat-platform tools, client UI tools.

use super::{DriverContext, DriverSettings, DriverTool, Family};
use futures_core::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// `[integrations]` table of `config.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct IntegrationSettings {}

impl IntegrationSettings {
    /// Whether nothing is set (the table is then left out when saving).
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

/// The family's entry in [`super::FAMILIES`].
pub const FAMILY: Family = Family {
    name: "misc",
    tools,
    available,
    call,
};

fn tools() -> Vec<DriverTool> {
    super::no_tools()
}

fn available(tool: &str, settings: &DriverSettings) -> bool {
    super::always(tool, settings)
}

fn call<'a>(
    tool: &'a str,
    _arguments: Value,
    _context: &'a DriverContext,
) -> BoxFuture<'a, Result<Value, String>> {
    Box::pin(async move { Err(format!("no driver serves '{tool}'")) })
}
