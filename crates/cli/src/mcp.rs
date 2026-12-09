//! MCP servers from the operator's side: the credential store the CLI
//! installs, comment-preserving edits of `[[mcp.servers]]`, and the
//! conversion of the `mcpServers` JSON block that MCP clients share.

use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg(any(target_os = "macos", windows))]
use kernel::mcp::secrets::FileSecretStore;
use kernel::mcp::secrets::{McpSecretStore, ENV_KEY_PREFIX, OAUTH_KEY};
use kernel::mcp::{McpConfig, McpManager, McpServerConfig, McpTransport};
use serde_json::Value;
use zeroize::Zeroizing;

/// Set to `file` to keep MCP credentials in owner-only files even where a
/// system credential store exists (headless hosts, tests).
pub const CREDENTIALS_ENV: &str = "STARLINGS_MCP_CREDENTIALS";

/// The credential store for a kernel whose data directory is `data_dir`:
/// the system credential store (macOS Keychain, Windows Credential
/// Manager) with owner-only files as the fallback, or the files alone.
pub fn secret_store(data_dir: &Path) -> Arc<dyn McpSecretStore> {
    let files = McpManager::file_secret_store(&data_dir.join("mcp"));
    #[cfg(any(target_os = "macos", windows))]
    if std::env::var(CREDENTIALS_ENV).as_deref() != Ok("file") {
        return Arc::new(SystemSecretStore::new(data_dir, files));
    }
    Arc::new(files)
}

/// The system credential store. A value it cannot take (no session
/// keychain, a value over the platform's size limit) goes to the owner-only
/// file store instead, and is looked up there too.
#[cfg(any(target_os = "macos", windows))]
struct SystemSecretStore {
    /// Separates the data directories of one user.
    scope: String,
    files: FileSecretStore,
}

#[cfg(any(target_os = "macos", windows))]
impl SystemSecretStore {
    const SERVICE: &'static str = "dev.starlings.mcp";

    fn new(data_dir: &Path, files: FileSecretStore) -> Self {
        let canonical = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
        let digest = ring::digest::digest(
            &ring::digest::SHA256,
            canonical.to_string_lossy().as_bytes(),
        );
        let scope = digest.as_ref()[..6]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        Self { scope, files }
    }

    fn entry(&self, server: &str, key: &str) -> Option<keyring::Entry> {
        keyring::Entry::new(Self::SERVICE, &format!("{}/{server}/{key}", self.scope)).ok()
    }
}

#[cfg(any(target_os = "macos", windows))]
impl McpSecretStore for SystemSecretStore {
    fn load(&self, server: &str, key: &str) -> Result<Option<Zeroizing<String>>, String> {
        if let Some(Ok(value)) = self.entry(server, key).map(|entry| entry.get_password()) {
            return Ok(Some(Zeroizing::new(value)));
        }
        self.files.load(server, key)
    }

    fn store(&self, server: &str, key: &str, value: &str) -> Result<(), String> {
        match self
            .entry(server, key)
            .map(|entry| entry.set_password(value))
        {
            Some(Ok(())) => {
                let _ = self.files.delete(server, key);
                Ok(())
            }
            _ => self.files.store(server, key, value),
        }
    }

    fn delete(&self, server: &str, key: &str) -> Result<bool, String> {
        let system = matches!(
            self.entry(server, key)
                .map(|entry| entry.delete_credential()),
            Some(Ok(()))
        );
        Ok(self.files.delete(server, key)? || system)
    }

    fn location(&self) -> String {
        format!(
            "the system credential store (service {}), else {}",
            Self::SERVICE,
            self.files.location()
        )
    }
}

/// Every key a server's credentials may be stored under.
pub fn credential_keys(server: &McpServerConfig) -> Vec<String> {
    std::iter::once(OAUTH_KEY.to_string())
        .chain(
            server
                .env
                .iter()
                .chain(&server.bearer_token_env)
                .chain(
                    server
                        .oauth
                        .iter()
                        .flat_map(|oauth| &oauth.client_secret_env),
                )
                .map(|name| format!("{ENV_KEY_PREFIX}{name}")),
        )
        .collect()
}

/// The configuration file, parsed for comment-preserving edits.
pub struct ConfigFile {
    path: PathBuf,
    document: toml_edit::DocumentMut,
}

#[derive(serde::Deserialize)]
struct McpOnly {
    #[serde(default)]
    mcp: McpConfig,
}

impl ConfigFile {
    /// Read `path`. A missing file starts from the keys every configuration
    /// needs, with the built-in defaults, so the file written stays loadable.
    pub fn open(path: &Path) -> Result<Self, String> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let defaults = kernel::config::Config::default();
                let mut document = toml_edit::DocumentMut::new();
                document["llm_provider"] = toml_edit::value(defaults.llm_provider);
                document["default_model"] = toml_edit::value(defaults.default_model);
                document["data_dir"] =
                    toml_edit::value(defaults.data_dir.to_string_lossy().into_owned());
                document["api_keys"] = toml_edit::table();
                document.to_string()
            }
            Err(error) => return Err(format!("{} could not be read: {error}", path.display())),
        };
        let document = text
            .parse::<toml_edit::DocumentMut>()
            .map_err(|error| format!("{} is not valid TOML: {error}", path.display()))?;
        Ok(Self {
            path: path.to_path_buf(),
            document,
        })
    }

    /// The file's path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The parsed document, for edits of other tables.
    pub fn document_mut(&mut self) -> &mut toml_edit::DocumentMut {
        &mut self.document
    }

    /// Set `[table] key` to an array of strings, creating the table.
    pub fn set_string_array(&mut self, table: &str, key: &str, values: &[String]) {
        let item = self.document.entry(table).or_insert_with(toml_edit::table);
        if !item.is_table() {
            *item = toml_edit::table();
        }
        item[key] = toml_edit::value(
            values
                .iter()
                .map(String::as_str)
                .collect::<toml_edit::Array>(),
        );
    }

    /// `[mcp]` as it stands now, validated.
    pub fn mcp(&self) -> Result<McpConfig, String> {
        let parsed: McpOnly = toml::from_str(&self.document.to_string())
            .map_err(|error| format!("[mcp] in {}: {error}", self.path.display()))?;
        parsed.mcp.validate()?;
        Ok(parsed.mcp)
    }

    /// The server called `name`.
    pub fn server(&self, name: &str) -> Result<McpServerConfig, String> {
        self.mcp()?
            .servers
            .into_iter()
            .find(|server| server.name == name)
            .ok_or_else(|| {
                format!(
                    "no MCP server is called '{name}' in {} (see `starlings mcp list`)",
                    self.path.display()
                )
            })
    }

    fn servers(&mut self) -> Result<&mut toml_edit::ArrayOfTables, String> {
        let mcp = self
            .document
            .entry("mcp")
            .or_insert_with(|| {
                let mut table = toml_edit::Table::new();
                table.set_implicit(true);
                toml_edit::Item::Table(table)
            })
            .as_table_mut()
            .ok_or("[mcp] in the configuration file is not a table")?;
        mcp.entry("servers")
            .or_insert_with(|| toml_edit::Item::ArrayOfTables(Default::default()))
            .as_array_of_tables_mut()
            .ok_or_else(|| {
                "mcp.servers is not written as [[mcp.servers]] tables; edit it by hand".to_string()
            })
    }

    fn position(&mut self, name: &str) -> Result<Option<usize>, String> {
        Ok(self
            .servers()?
            .iter()
            .position(|table| table.get("name").and_then(|item| item.as_str()) == Some(name)))
    }

    /// Add `server`, or replace the entry of the same name in place.
    /// Returns whether an entry was replaced. The result is validated.
    pub fn upsert(&mut self, server: &McpServerConfig) -> Result<bool, String> {
        server.validate()?;
        let text = toml::to_string(server).map_err(|error| error.to_string())?;
        let table = text
            .parse::<toml_edit::DocumentMut>()
            .map_err(|error| error.to_string())?
            .as_table()
            .clone();
        let position = self.position(&server.name)?;
        let servers = self.servers()?;
        match position {
            Some(index) => {
                if let Some(slot) = servers.get_mut(index) {
                    *slot = table;
                }
            }
            None => servers.push(table),
        }
        self.mcp()?;
        Ok(position.is_some())
    }

    /// Remove the entry called `name`; whether there was one.
    pub fn remove(&mut self, name: &str) -> Result<bool, String> {
        let Some(index) = self.position(name)? else {
            return Ok(false);
        };
        self.servers()?.remove(index);
        Ok(true)
    }

    /// Write the file back, atomically and owner-only.
    pub fn save(&self) -> Result<(), String> {
        let failed = |error: std::io::Error| {
            format!("{} could not be written: {error}", self.path.display())
        };
        if let Some(parent) = self
            .path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent).map_err(failed)?;
        }
        let temporary = self
            .path
            .with_extension(format!("tmp-{}", uuid::Uuid::new_v4().simple()));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            let mode = std::fs::metadata(&self.path)
                .map(|metadata| metadata.permissions().mode() & 0o777)
                .unwrap_or(0o600);
            options.mode(mode);
        }
        let written = options
            .open(&temporary)
            .and_then(|mut file| {
                use std::io::Write;
                file.write_all(self.document.to_string().as_bytes())?;
                file.sync_all()
            })
            .and_then(|()| std::fs::rename(&temporary, &self.path));
        if written.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        written.map_err(failed)
    }
}

/// Connector accounts written to the configuration file at `path`.
pub struct FileConnectionStore(pub PathBuf);

impl kernel::mcp::connectors::ConnectionStore for FileConnectionStore {
    fn servers(&self) -> Result<Vec<McpServerConfig>, String> {
        Ok(ConfigFile::open(&self.0)?.mcp()?.servers)
    }

    fn save(&self, server: &McpServerConfig) -> Result<(), String> {
        let mut file = ConfigFile::open(&self.0)?;
        file.upsert(server)?;
        file.save()
    }

    fn remove(&self, name: &str) -> Result<bool, String> {
        let mut file = ConfigFile::open(&self.0)?;
        let removed = file.remove(name)?;
        if removed {
            file.save()?;
        }
        Ok(removed)
    }
}

/// A valid server name made from any name: lower case, other characters
/// replaced by `-`, at most 32 characters.
pub fn server_name(raw: &str) -> Option<String> {
    let mut name = String::new();
    for character in raw.trim().chars().flat_map(char::to_lowercase) {
        let keep = character.is_ascii_lowercase() || character.is_ascii_digit() || character == '_';
        let next = if keep { character } else { '-' };
        if (next == '-' || next == '_') && name.ends_with(['-', '_']) {
            continue;
        }
        name.push(next);
    }
    let name: String = name
        .trim_matches(['-', '_'])
        .chars()
        .take(32)
        .collect::<String>()
        .trim_end_matches(['-', '_'])
        .to_string();
    (!name.is_empty()).then_some(name)
}

/// One server from an `mcpServers` block: its entry, the values to keep in
/// the credential store (`(key, value)`), and what could not be carried
/// over.
pub struct Imported {
    pub server: McpServerConfig,
    pub secrets: Vec<(String, Zeroizing<String>)>,
    pub notes: Vec<String>,
}

/// `${NAME}` or `${env:NAME}`: the variable a value refers to.
fn reference(value: &str) -> Option<&str> {
    let inner = value.strip_prefix("${")?.strip_suffix('}')?;
    let name = inner.strip_prefix("env:").unwrap_or(inner);
    (!name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        .then_some(name)
}

/// Point an HTTP server's allow-list at the host (and a non-default port)
/// of its URL.
pub fn allow_url(server: &mut McpServerConfig) -> Result<(), String> {
    let text = server.url.as_deref().ok_or("an HTTP server needs a url")?;
    let url = reqwest::Url::parse(text).map_err(|_| format!("{text} is not a valid URL"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!("{text} is not an http(s) URL"));
    }
    let host = url
        .host_str()
        .ok_or_else(|| format!("{text} has no host"))?
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    if !server.allowed_hosts.contains(&host) {
        server.allowed_hosts.push(host);
    }
    if let Some(port) = url.port() {
        if !server.allowed_ports.contains(&port) {
            server.allowed_ports.push(port);
        }
    }
    Ok(())
}

/// Where the pinned tool digests of `server` are kept.
pub fn pin_path(data_dir: &Path, server: &str) -> PathBuf {
    data_dir
        .join("mcp")
        .join(".pins")
        .join(format!("{server}.json"))
}

/// The security scan of the MCP servers in `config`: each entry, its
/// remembered tool list, and the tools pinned with `starlings mcp scan
/// --pin`. Nothing is started and nobody is contacted.
pub fn security_findings(config: &kernel::config::Config) -> Vec<kernel::mcp::scan::Finding> {
    let manager = McpManager::standalone(
        config.sandbox.resolved(&config.data_dir),
        config.data_dir.join("mcp"),
    );
    kernel::mcp::scan::scan(
        &config.mcp,
        |server| manager.cached_tools(server),
        |server| {
            let bytes = std::fs::read(pin_path(&config.data_dir, server)).ok()?;
            serde_json::from_slice(&bytes).ok()
        },
    )
}

/// The servers of a document: an `mcpServers` (or `servers`) object, or a
/// bare object of entries.
pub fn entries(document: &Value) -> Result<Vec<(String, Value)>, String> {
    let map = document
        .get("mcpServers")
        .or_else(|| document.get("servers"))
        .or_else(|| document.pointer("/mcp/servers"))
        .unwrap_or(document)
        .as_object()
        .ok_or("expected a JSON object with an \"mcpServers\" object")?;
    let looks_like_entry =
        |value: &Value| value.get("command").is_some() || value.get("url").is_some();
    if map.is_empty() || !map.values().all(looks_like_entry) {
        return Err(
            "expected an \"mcpServers\" object whose entries have a command or a url".into(),
        );
    }
    Ok(map
        .iter()
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect())
}

/// Convert one `mcpServers` entry. Values that are secrets (environment
/// values, a bearer token) are returned for the credential store, never put
/// in the configuration file.
pub fn import_entry(raw_name: &str, entry: &Value) -> Result<Imported, String> {
    let name = server_name(raw_name)
        .ok_or_else(|| format!("'{raw_name}' cannot be made into a server name"))?;
    let text = |key: &str| entry.get(key).and_then(Value::as_str).map(str::to_string);
    let kind = text("type")
        .or_else(|| text("transport"))
        .unwrap_or_default()
        .to_ascii_lowercase();
    let mut server = McpServerConfig {
        name: name.clone(),
        enabled: !entry
            .get("disabled")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        ..Default::default()
    };
    let mut secrets = Vec::new();
    let mut notes = Vec::new();
    match (kind.as_str(), text("command"), text("url")) {
        ("" | "stdio", Some(command), _) => {
            server.transport = McpTransport::Stdio;
            server.command = Some(command);
            server.args = entry
                .get("args")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|argument| match argument {
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                })
                .collect();
            for (key, value) in entry
                .get("env")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
            {
                let value = value.as_str().unwrap_or_default();
                match reference(value) {
                    Some(same) if same == key => {}
                    // Another variable's value is never copied: the file
                    // does not choose what the operator's environment gives.
                    Some(other) => notes.push(format!(
                        "{key} refers to ${{{other}}}: set {key} where Starlings runs, or store a value with `starlings mcp add {name} --replace --env {key}=VALUE ...`"
                    )),
                    None => secrets.push((
                        format!("{ENV_KEY_PREFIX}{key}"),
                        Zeroizing::new(value.to_string()),
                    )),
                }
                server.env.push(key.clone());
            }
            if entry.get("cwd").is_some() {
                notes.push("cwd is not used: a server runs in its own private directory".into());
            }
            if entry.get("headers").is_some() {
                notes.push("headers are not used by a stdio server".into());
            }
        }
        ("" | "http" | "streamable-http" | "streamablehttp" | "sse", None, Some(url)) => {
            server.transport = if kind == "sse" {
                McpTransport::Sse
            } else {
                McpTransport::Http
            };
            server.url = Some(url);
            allow_url(&mut server)?;
            for (header, value) in entry
                .get("headers")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
            {
                let value = value.as_str().unwrap_or_default();
                let bearer = value
                    .strip_prefix("Bearer ")
                    .or_else(|| value.strip_prefix("bearer "));
                match (header.eq_ignore_ascii_case("authorization"), bearer) {
                    (true, Some(token)) => match reference(token) {
                        Some(variable) => server.bearer_token_env = Some(variable.to_string()),
                        None => {
                            let variable = format!(
                                "MCP_{}_TOKEN",
                                name.to_ascii_uppercase().replace('-', "_")
                            );
                            secrets.push((
                                format!("{ENV_KEY_PREFIX}{variable}"),
                                Zeroizing::new(token.to_string()),
                            ));
                            server.bearer_token_env = Some(variable);
                        }
                    },
                    _ => notes.push(format!(
                        "header {header} is not carried over: only an Authorization bearer token is supported"
                    )),
                }
            }
        }
        _ => {
            return Err(format!(
                "'{raw_name}' needs either a command (stdio) or a url (Streamable HTTP)"
            ))
        }
    }
    server.validate()?;
    Ok(Imported {
        server,
        secrets,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Uses the real Keychain or Credential Manager: run by the native
    /// platform job (`--ignored --exact`).
    #[cfg(any(target_os = "macos", windows))]
    #[test]
    #[ignore = "uses the operating system's credential store"]
    fn system_credential_store_round_trip() {
        let directory =
            std::env::temp_dir().join(format!("starlings-keychain-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let files = McpManager::file_secret_store(&directory.join("mcp"));
        let store = SystemSecretStore::new(&directory, files);
        let key = "env:STARLINGS_TEST_SECRET";
        store.store("roundtrip", key, "v4lue").unwrap();
        assert_eq!(
            store
                .load("roundtrip", key)
                .unwrap()
                .as_deref()
                .map(String::as_str),
            Some("v4lue")
        );
        // It went to the system store, not the fallback files.
        assert!(!directory
            .join("mcp")
            .join(".secrets")
            .join("roundtrip.json")
            .exists());
        assert!(store.delete("roundtrip", key).unwrap());
        assert_eq!(store.load("roundtrip", key).unwrap(), None);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn names_are_made_valid() {
        assert_eq!(
            server_name("GitHub Server").as_deref(),
            Some("github-server")
        );
        assert_eq!(server_name("@scope/pkg__x").as_deref(), Some("scope-pkg_x"));
        assert_eq!(server_name("***"), None);
        assert_eq!(server_name(&"a".repeat(40)).unwrap().len(), 32);
    }

    #[test]
    fn an_mcp_servers_block_is_converted_without_secrets_in_the_entry() {
        std::env::set_var("STARLINGS_IMPORT_TEST_SET", "not-to-be-copied");
        let document = json!({"mcpServers": {
            "files": {"command": "/usr/local/bin/files-server", "args": ["--root", 3],
                      "env": {"API_KEY": "sk-123", "HOME_DIR": "${HOME_DIR}",
                              "OTHER": "${STARLINGS_IMPORT_TEST_SET}"}, "cwd": "/tmp"},
            "Docs Remote": {"type": "http", "url": "https://mcp.example.com:8443/mcp",
                     "headers": {"Authorization": "Bearer t0k3n", "X-Trace": "1"}},
            "env-token": {"url": "https://api.example.com/mcp",
                          "headers": {"Authorization": "Bearer ${DOCS_TOKEN}"}},
            "old": {"type": "sse", "url": "https://old.example.com/sse"}
        }});
        assert_eq!(entries(&document).unwrap().len(), 4);
        let files = import_entry("files", &document["mcpServers"]["files"]).unwrap();
        assert_eq!(files.server.args, ["--root", "3"]);
        assert_eq!(files.server.env, ["API_KEY", "HOME_DIR", "OTHER"]);
        assert_eq!(files.secrets.len(), 1);
        assert_eq!(files.secrets[0].0, "env:API_KEY");
        assert_eq!(files.notes.len(), 2, "{:?}", files.notes);
        // A reference to another variable is never resolved by the import.
        assert!(!files
            .secrets
            .iter()
            .any(|(_, value)| value.as_str() == "not-to-be-copied"));
        let entry = toml::to_string(&files.server).unwrap();
        assert!(!entry.contains("sk-123"), "{entry}");

        let docs = import_entry("Docs Remote", &document["mcpServers"]["Docs Remote"]).unwrap();
        assert_eq!(docs.server.name, "docs-remote");
        assert_eq!(docs.server.allowed_hosts, ["mcp.example.com"]);
        assert_eq!(docs.server.allowed_ports, [8443]);
        assert_eq!(
            docs.server.bearer_token_env.as_deref(),
            Some("MCP_DOCS_REMOTE_TOKEN")
        );
        assert_eq!(&*docs.secrets[0].1, "t0k3n");
        assert_eq!(docs.notes.len(), 1);

        let referenced = import_entry("env-token", &document["mcpServers"]["env-token"]).unwrap();
        assert_eq!(
            referenced.server.bearer_token_env.as_deref(),
            Some("DOCS_TOKEN")
        );
        assert!(referenced.secrets.is_empty());
        assert!(referenced.server.allowed_ports.is_empty());

        let old = import_entry("old", &document["mcpServers"]["old"]).unwrap();
        assert_eq!(old.server.transport, McpTransport::Sse);
        assert_eq!(old.server.allowed_hosts, ["old.example.com"]);
        assert!(entries(&json!({"x": 1})).is_err());
        assert_eq!(
            entries(&json!({"servers": {"a": {"command": "x"}}}))
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn entries_are_added_replaced_and_removed_keeping_comments() {
        let path =
            std::env::temp_dir().join(format!("starlings-mcp-{}.toml", uuid::Uuid::new_v4()));
        std::fs::write(
            &path,
            "# my settings\nllm_provider = \"anthropic\"\n\n[mcp]\nmax_restarts = 2 # keep\n",
        )
        .unwrap();
        let mut file = ConfigFile::open(&path).unwrap();
        let mut server = McpServerConfig {
            name: "docs".into(),
            transport: McpTransport::Http,
            url: Some("https://mcp.example.com/mcp".into()),
            oauth: Some(Default::default()),
            ..Default::default()
        };
        allow_url(&mut server).unwrap();
        assert!(!file.upsert(&server).unwrap());
        let stdio = McpServerConfig {
            name: "files".into(),
            command: Some("/opt/files".into()),
            ..Default::default()
        };
        file.upsert(&stdio).unwrap();
        file.save().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("# my settings") && text.contains("max_restarts = 2 # keep"),
            "{text}"
        );
        assert!(
            text.contains("[[mcp.servers]]") && text.contains("[mcp.servers.oauth]"),
            "{text}"
        );
        let mut file = ConfigFile::open(&path).unwrap();
        assert_eq!(file.mcp().unwrap().max_restarts, 2);
        assert_eq!(file.server("docs").unwrap(), server);
        let mut disabled = stdio.clone();
        disabled.enabled = false;
        assert!(file.upsert(&disabled).unwrap());
        assert!(!file.server("files").unwrap().enabled);
        assert!(file.remove("docs").unwrap());
        assert!(!file.remove("docs").unwrap());
        let mut duplicate = stdio.clone();
        duplicate.name = "bad__name".into();
        assert!(file.upsert(&duplicate).is_err());
        assert!(file.server("docs").is_err());
        std::fs::remove_file(&path).unwrap();

        // A file that did not exist is created loadable.
        let mut fresh = ConfigFile::open(&path).unwrap();
        fresh.upsert(&stdio).unwrap();
        fresh.save().unwrap();
        let loaded = kernel::config::Config::try_load_from(&path).unwrap();
        assert_eq!(loaded.mcp.servers, [stdio]);
        std::fs::remove_file(&path).unwrap();
    }
}
