//! Presets: ready-made entries for well-known public MCP servers.
//!
//! A preset is only a starting point: it becomes an ordinary
//! `[[mcp.servers]]` entry that the operator can read and edit, runs in the
//! same sandbox, and reaches only the hosts the entry lists.

use super::{McpOAuthConfig, McpServerConfig, McpTransport};

/// One well-known server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preset {
    pub name: &'static str,
    pub description: &'static str,
    /// A URL (remote server) or the command line (local server).
    target: Target,
    /// Variables the server reads (a token, an API key).
    pub env: &'static [&'static str],
    /// What the operator adds after `--` (a directory, a repository).
    pub arguments: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    /// Signs in with OAuth.
    OAuth(&'static str),
    /// Sends a bearer token from the first `env` variable, if there is one.
    Http(&'static str),
    /// A package run by `npx`.
    Npx(&'static str),
    /// A package run by `uvx`.
    Uvx(&'static str),
}

const NPM_HOSTS: &[&str] = &["registry.npmjs.org"];
const PYPI_HOSTS: &[&str] = &["pypi.org", "files.pythonhosted.org"];

/// The presets, by name.
pub const PRESETS: &[Preset] = &[
    Preset {
        name: "context7",
        description: "Current documentation of libraries and frameworks",
        target: Target::Http("https://mcp.context7.com/mcp"),
        env: &[],
        arguments: "",
    },
    Preset {
        name: "fetch",
        description: "Fetch a web page as text",
        target: Target::Uvx("mcp-server-fetch"),
        env: &[],
        arguments: "",
    },
    Preset {
        name: "filesystem",
        description: "Read and write files under the directories you name",
        target: Target::Npx("@modelcontextprotocol/server-filesystem"),
        env: &[],
        arguments: "DIRECTORY...",
    },
    Preset {
        name: "git",
        description: "Read, search and change a Git repository",
        target: Target::Uvx("mcp-server-git"),
        env: &[],
        arguments: "[--repository PATH]",
    },
    Preset {
        name: "github",
        description: "GitHub repositories, issues and pull requests",
        target: Target::Http("https://api.githubcopilot.com/mcp/"),
        env: &["GITHUB_PERSONAL_ACCESS_TOKEN"],
        arguments: "",
    },
    Preset {
        name: "linear",
        description: "Linear issues and projects",
        target: Target::OAuth("https://mcp.linear.app/mcp"),
        env: &[],
        arguments: "",
    },
    Preset {
        name: "memory",
        description: "A knowledge graph kept between sessions",
        target: Target::Npx("@modelcontextprotocol/server-memory"),
        env: &[],
        arguments: "",
    },
    Preset {
        name: "notion",
        description: "Notion pages and databases",
        target: Target::OAuth("https://mcp.notion.com/mcp"),
        env: &[],
        arguments: "",
    },
    Preset {
        name: "playwright",
        description: "Drive a browser",
        target: Target::Npx("@playwright/mcp"),
        env: &[],
        arguments: "",
    },
    Preset {
        name: "sentry",
        description: "Sentry issues and events",
        target: Target::OAuth("https://mcp.sentry.dev/mcp"),
        env: &[],
        arguments: "",
    },
    Preset {
        name: "sequential-thinking",
        description: "Step-by-step reasoning scratchpad",
        target: Target::Npx("@modelcontextprotocol/server-sequential-thinking"),
        env: &[],
        arguments: "",
    },
    Preset {
        name: "time",
        description: "The current time and time zone conversion",
        target: Target::Uvx("mcp-server-time"),
        env: &[],
        arguments: "",
    },
];

/// The preset called `name`.
pub fn find(name: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|preset| preset.name == name)
}

impl Preset {
    /// What the preset runs or reaches, for a listing.
    pub fn target(&self) -> String {
        match self.target {
            Target::OAuth(url) | Target::Http(url) => url.to_string(),
            Target::Npx(package) => format!("npx -y {package}"),
            Target::Uvx(package) => format!("uvx {package}"),
        }
    }

    /// The entry this preset makes, called `name`, with `extra` arguments
    /// after a local server's command.
    pub fn server(&self, name: &str, extra: &[String]) -> Result<McpServerConfig, String> {
        let mut server = McpServerConfig {
            name: name.to_string(),
            ..Default::default()
        };
        let hosts = |hosts: &[&str]| hosts.iter().map(|host| host.to_string()).collect();
        match self.target {
            Target::OAuth(url) | Target::Http(url) => {
                if !extra.is_empty() {
                    return Err(format!("preset '{}' takes no arguments", self.name));
                }
                let parsed = reqwest::Url::parse(url).map_err(|error| error.to_string())?;
                server.transport = McpTransport::Http;
                server.url = Some(url.to_string());
                server.allowed_hosts = vec![parsed.host_str().unwrap_or_default().to_string()];
                if matches!(self.target, Target::OAuth(_)) {
                    server.oauth = Some(McpOAuthConfig::default());
                } else {
                    server.bearer_token_env = self.env.first().map(|name| name.to_string());
                }
            }
            Target::Npx(package) => {
                server.command = Some("npx".into());
                server.args = vec!["-y".into(), package.into()];
                server.args.extend(extra.iter().cloned());
                server.allowed_hosts = hosts(NPM_HOSTS);
                server.env = self.env.iter().map(|name| name.to_string()).collect();
            }
            Target::Uvx(package) => {
                server.command = Some("uvx".into());
                server.args = vec![package.into()];
                server.args.extend(extra.iter().cloned());
                server.allowed_hosts = hosts(PYPI_HOSTS);
                server.env = self.env.iter().map(|name| name.to_string()).collect();
            }
        }
        server.validate()?;
        Ok(server)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_preset_makes_a_valid_entry() {
        let mut names = std::collections::HashSet::new();
        for preset in PRESETS {
            assert!(names.insert(preset.name), "{} twice", preset.name);
            let server = preset.server(preset.name, &[]).unwrap();
            assert!(!server.allowed_hosts.is_empty(), "{}", preset.name);
            assert_eq!(find(preset.name), Some(preset));
        }
        let files = find("filesystem")
            .unwrap()
            .server("files", &["/srv/data".into()])
            .unwrap();
        assert_eq!(files.args.last().map(String::as_str), Some("/srv/data"));
        assert!(find("linear")
            .unwrap()
            .server("linear", &[])
            .unwrap()
            .oauth
            .is_some());
        assert_eq!(
            find("github")
                .unwrap()
                .server("gh", &[])
                .unwrap()
                .bearer_token_env
                .as_deref(),
            Some("GITHUB_PERSONAL_ACCESS_TOKEN")
        );
        assert!(find("linear").unwrap().server("l", &["x".into()]).is_err());
        assert!(find("nope").is_none());
    }
}
