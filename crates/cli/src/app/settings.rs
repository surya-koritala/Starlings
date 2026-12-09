//! The configuration file as the settings pages of the desktop app and the
//! web dashboard see it: every key the configuration structs have, with its
//! default and the value in the file, and changes that are kept only when
//! the whole file still loads.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use kernel::config::Config;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use toml_edit::{DocumentMut, Item, Table};

/// `[dashboard]`: how the web dashboard is served and what its pages may
/// reach. Read by `starlings-server` and by the pages themselves.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DashboardSettings {
    /// Serve the dashboard without `STARLINGS_SERVER_WEB`.
    pub enabled: bool,
    /// Where it listens.
    pub address: String,
    /// The address people open when it is published behind a proxy or a
    /// tunnel (`https://agent.example.com`); its origin and host are accepted.
    pub public_url: Option<String>,
    /// Other origins whose pages may call the API (a desktop app using this
    /// server as its backend, for example).
    pub allowed_origins: Vec<String>,
    /// Ask for this user name and a password (HTTP basic) on every request.
    /// The password is the stored credential `dashboard.basic` or
    /// `STARLINGS_DASHBOARD_PASSWORD`.
    pub basic_auth_user: Option<String>,
    /// Addresses of reverse proxies that sign people in. A request counts
    /// as a proxy's only when it comes from one of these addresses and
    /// carries the proxy secret (the stored credential
    /// `dashboard.proxy_secret` or `STARLINGS_DASHBOARD_PROXY_SECRET`) in
    /// `X-Starlings-Proxy-Secret`.
    pub trusted_proxies: Vec<String>,
    /// A header a trusted proxy sets to the signed-in user
    /// (`X-Forwarded-User`); with the proxy secret and the `public_url`
    /// host, a request carrying it needs no token.
    pub trusted_proxy_user_header: Option<String>,
    /// Users that header may name; empty accepts any.
    pub trusted_proxy_users: Vec<String>,
    /// Directories the files page shows besides the working directory, the
    /// data directory and the configuration directory.
    pub file_roots: Vec<PathBuf>,
    /// Whether the files page may write, create and delete.
    pub files_writable: bool,
    /// OpenID Connect sign-in for remote access.
    pub oidc: OidcSettings,
    /// Accept a `Host` that is not loopback (`starlings dashboard`; put
    /// TLS in front).
    pub allow_remote: bool,
    /// Accept only sign-ins (an account at `/login`, a trusted proxy's
    /// user or OpenID Connect), never the dashboard's own token.
    pub require_login: bool,
    /// How long an account sign-in at `/login` lasts, in hours.
    pub session_hours: u64,
    /// Serve the UI from this directory instead of the built-in one.
    pub ui_dir: Option<PathBuf>,
}

/// `[dashboard.oidc]`: sign in at an OpenID Connect issuer. On when
/// `issuer` is set; needs `[dashboard] public_url`, whose
/// `/auth/callback` is the redirect address to register. The client secret
/// is the stored credential `dashboard.oidc_client_secret` or
/// `STARLINGS_DASHBOARD_OIDC_SECRET`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OidcSettings {
    /// The issuer (`https://accounts.google.com`).
    pub issuer: Option<String>,
    /// The client id the issuer gave this dashboard.
    pub client_id: Option<String>,
    /// Scopes asked for; `openid` is always added.
    pub scopes: Vec<String>,
    /// Verified email addresses that may sign in.
    pub allowed_emails: Vec<String>,
    /// Email domains whose verified addresses may sign in.
    pub allowed_domains: Vec<String>,
    /// `sub` claims that may sign in.
    pub allowed_subjects: Vec<String>,
    /// Also match `email` when the ID token does not say it is verified.
    /// Off: only `email_verified = true` counts; for an issuer that never
    /// sends the claim, use `allowed_subjects`.
    pub trust_unverified_email: bool,
    /// The ID token claim that lists the user's groups.
    pub groups_claim: String,
    /// When set, the user must also be in one of these groups.
    pub allowed_groups: Vec<String>,
    /// How long a sign-in lasts.
    pub session_hours: u64,
}

impl Default for OidcSettings {
    fn default() -> Self {
        Self {
            issuer: None,
            client_id: None,
            scopes: vec!["openid".into(), "email".into(), "profile".into()],
            allowed_emails: Vec::new(),
            allowed_domains: Vec::new(),
            allowed_subjects: Vec::new(),
            trust_unverified_email: false,
            groups_claim: "groups".into(),
            allowed_groups: Vec::new(),
            session_hours: 12,
        }
    }
}

impl Default for DashboardSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            address: "127.0.0.1:7780".into(),
            public_url: None,
            allowed_origins: Vec::new(),
            basic_auth_user: None,
            trusted_proxies: Vec::new(),
            trusted_proxy_user_header: None,
            trusted_proxy_users: Vec::new(),
            file_roots: Vec::new(),
            files_writable: true,
            oidc: OidcSettings::default(),
            allow_remote: false,
            require_login: false,
            session_hours: 720,
            ui_dir: None,
        }
    }
}

#[derive(Default, Deserialize)]
struct Extras {
    #[serde(default)]
    dashboard: DashboardSettings,
    #[serde(default)]
    language: Option<String>,
}

/// `[dashboard]` of the file at `path`; the defaults when the file or the
/// table is missing or does not parse.
pub fn dashboard(path: &Path) -> DashboardSettings {
    extras(path).dashboard
}

/// `[dashboard]` of the file at `path`, or why it does not parse; the
/// defaults when the file or the table is missing.
pub fn try_dashboard(path: &Path) -> Result<DashboardSettings, String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Ok(DashboardSettings::default());
    };
    let table: toml::Table =
        toml::from_str(&text).map_err(|error| format!("the configuration file: {error}"))?;
    match table.get("dashboard") {
        Some(value) => value
            .clone()
            .try_into()
            .map_err(|error| format!("[dashboard]: {error}")),
        None => Ok(DashboardSettings::default()),
    }
}

/// The top-level `language` key of the file at `path`.
pub fn language(path: &Path) -> Option<String> {
    extras(path).language.filter(|code| !code.trim().is_empty())
}

fn extras(path: &Path) -> Extras {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| toml::from_str(&text).ok())
        .unwrap_or_default()
}

/// The text of the file, or of the smallest file that loads when there is
/// none yet.
pub fn raw(path: &Path) -> Result<String, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let defaults = Config::default();
            let mut document = DocumentMut::new();
            document["llm_provider"] = toml_edit::value(defaults.llm_provider);
            document["default_model"] = toml_edit::value(defaults.default_model);
            document["data_dir"] =
                toml_edit::value(defaults.data_dir.to_string_lossy().into_owned());
            document["api_keys"] = toml_edit::table();
            Ok(document.to_string())
        }
        Err(error) => Err(format!("{} could not be read: {error}", path.display())),
    }
}

fn document(path: &Path) -> Result<DocumentMut, String> {
    raw(path)?
        .parse()
        .map_err(|error| format!("{} is not valid TOML: {error}", path.display()))
}

/// Whether `text` loads as a configuration.
pub fn validate(text: &str) -> Result<(), String> {
    Config::from_toml(text).map_err(|error| error.to_string())?;
    toml::from_str::<Extras>(text)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// Replace the file with `text` when it loads.
pub fn save_raw(path: &Path, text: &str) -> Result<(), String> {
    validate(text).map_err(|error| format!("not saved: {error}"))?;
    if let Some(parent) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    kernel::config::write_owner_only_atomic(path, text.as_bytes())
        .map_err(|error| format!("{} could not be written: {error}", path.display()))
}

/// `a.b."c.d"` as its parts.
pub fn split_key(key: &str) -> Result<Vec<String>, String> {
    let mut parts = Vec::new();
    let mut part = String::new();
    let mut quoted = false;
    for character in key.chars() {
        match character {
            '"' => quoted = !quoted,
            '.' if !quoted => parts.push(std::mem::take(&mut part)),
            other => part.push(other),
        }
    }
    parts.push(part);
    if quoted || parts.iter().any(|part| part.trim().is_empty()) {
        return Err(format!("'{key}' is not a key"));
    }
    Ok(parts)
}

fn join(prefix: &str, name: &str) -> String {
    let plain = !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'));
    let name = if plain {
        name.to_string()
    } else {
        format!("\"{name}\"")
    };
    if prefix.is_empty() {
        name
    } else {
        format!("{prefix}.{name}")
    }
}

fn flatten(prefix: &str, value: &Value, out: &mut BTreeMap<String, Value>) {
    match value {
        Value::Object(map) if !map.is_empty() => {
            for (name, child) in map {
                flatten(&join(prefix, name), child, out);
            }
        }
        other if !prefix.is_empty() => {
            out.insert(prefix.to_string(), other.clone());
        }
        _ => {}
    }
}

/// Whether the value of `key` is a secret, shown only as set or not.
pub fn is_secret(key: &str) -> bool {
    let last = key.rsplit('.').next().unwrap_or(key).to_ascii_lowercase();
    key.starts_with("api_keys.")
        || (!last.ends_with("_env")
            && (last.ends_with("api_key")
                || last.ends_with("token")
                || last.ends_with("password")
                || last.ends_with("secret")))
}

fn kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "unset",
        Value::Bool(_) => "boolean",
        Value::Number(number) if number.is_f64() => "number",
        Value::Number(_) => "integer",
        Value::String(_) => "string",
        Value::Array(_) => "list",
        Value::Object(_) => "table",
    }
}

fn defaults() -> Value {
    let mut defaults = serde_json::to_value(Config::default()).unwrap_or_else(|_| json!({}));
    if let Value::Object(map) = &mut defaults {
        map.insert(
            "dashboard".into(),
            serde_json::to_value(DashboardSettings::default()).unwrap_or_default(),
        );
        map.insert("language".into(), Value::Null);
    }
    defaults
}

/// Every key: its section, kind, default and the value the file gives it.
pub fn schema(path: &Path) -> Result<Value, String> {
    let text = raw(path)?;
    let file: Value = toml::from_str::<toml::Value>(&text)
        .map_err(|error| format!("{} is not valid TOML: {error}", path.display()))
        .and_then(|value| serde_json::to_value(value).map_err(|error| error.to_string()))?;
    let (mut default_keys, mut file_keys) = (BTreeMap::new(), BTreeMap::new());
    flatten("", &defaults(), &mut default_keys);
    flatten("", &file, &mut file_keys);
    let names: std::collections::BTreeSet<&String> =
        default_keys.keys().chain(file_keys.keys()).collect();
    let keys: Vec<Value> = names
        .into_iter()
        // A key under a table that is itself listed as empty or unset.
        .filter(|name| {
            file_keys.contains_key(*name)
                || !file_keys
                    .keys()
                    .any(|set| set.starts_with(&format!("{name}.")))
        })
        .map(|name| {
            let default = default_keys.get(name).cloned().unwrap_or(Value::Null);
            let value = file_keys.get(name).cloned();
            let secret = is_secret(name);
            let shown = match (&value, secret) {
                (Some(_), true) => Value::String(String::new()),
                (Some(value), false) => value.clone(),
                (None, _) => default.clone(),
            };
            let section = match name.split_once('.') {
                Some((section, _)) => section.trim_matches('"').to_string(),
                None => "general".to_string(),
            };
            json!({
                "key": name,
                "section": section,
                "kind": kind(value.as_ref().filter(|value| !value.is_null()).unwrap_or(&default)),
                "default": if secret { Value::Null } else { default },
                "value": shown,
                "set": value.is_some(),
                "secret": secret,
            })
        })
        .collect();
    Ok(json!({ "path": path.display().to_string(), "keys": keys }))
}

fn item(value: &Value) -> Result<Item, String> {
    if value.is_null() {
        return Err("a key has no empty value; remove it instead".into());
    }
    let wrapped: toml::Value = serde_json::from_value(json!({ "v": value }))
        .map_err(|error| format!("that value cannot be written as TOML: {error}"))?;
    let text = toml::to_string(&wrapped).map_err(|error| error.to_string())?;
    let mut parsed: DocumentMut = text.parse().map_err(|error| format!("{error}"))?;
    parsed
        .remove("v")
        .ok_or_else(|| "that value cannot be written as TOML".to_string())
}

/// Set `key` to `value` (JSON), or to the TOML literal `literal` when given.
/// Nothing is written unless the result loads.
pub fn set(path: &Path, key: &str, value: &Value, literal: Option<&str>) -> Result<(), String> {
    let parts = split_key(key)?;
    let mut document = document(path)?;
    let new = match literal {
        Some(literal) => {
            let mut parsed: DocumentMut = format!("v = {literal}")
                .parse()
                .map_err(|error| format!("'{literal}' is not a TOML value: {error}"))?;
            parsed.remove("v").ok_or("no value given")?
        }
        None => item(value)?,
    };
    let (last, tables) = parts.split_last().ok_or("no key given")?;
    let mut table: &mut Table = document.as_table_mut();
    for part in tables {
        let entry = table
            .entry(part)
            .or_insert_with(|| Item::Table(Table::new()));
        table = entry
            .as_table_mut()
            .ok_or_else(|| format!("'{part}' in '{key}' is a value, not a table"))?;
    }
    table.insert(last, new);
    save_raw(path, &document.to_string()).map_err(|error| format!("'{key}': {error}"))
}

/// Remove `key` from the file; whether it was there.
pub fn unset(path: &Path, key: &str) -> Result<bool, String> {
    let parts = split_key(key)?;
    let mut document = document(path)?;
    let (last, tables) = parts.split_last().ok_or("no key given")?;
    let mut table: &mut Table = document.as_table_mut();
    for part in tables {
        match table.get_mut(part).and_then(Item::as_table_mut) {
            Some(next) => table = next,
            None => return Ok(false),
        }
    }
    if table.remove(last).is_none() {
        return Ok(false);
    }
    save_raw(path, &document.to_string()).map_err(|error| format!("'{key}': {error}"))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        (dir, path)
    }

    fn entry(schema: &Value, key: &str) -> Value {
        schema["keys"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["key"] == key)
            .unwrap_or_else(|| panic!("no key {key}"))
            .clone()
    }

    #[test]
    fn the_schema_lists_the_keys_of_the_configuration_structs_with_defaults() {
        let (_dir, path) = file();
        let schema = schema(&path).unwrap();
        let provider = entry(&schema, "llm_provider");
        assert_eq!(provider["kind"], "string");
        assert_eq!(provider["section"], "general");
        assert_eq!(entry(&schema, "browser.enabled")["kind"], "boolean");
        assert_eq!(
            entry(&schema, "dashboard.address")["default"],
            "127.0.0.1:7780"
        );
        assert_eq!(entry(&schema, "language")["kind"], "unset");
        assert!(schema["keys"].as_array().unwrap().len() > 100);
    }

    #[test]
    fn a_change_is_kept_only_when_the_file_still_loads() {
        let (_dir, path) = file();
        set(&path, "default_model", &json!("model-b"), None).unwrap();
        set(&path, "dashboard.files_writable", &json!(false), None).unwrap();
        set(&path, "max_browse_chars", &Value::Null, Some("9000")).unwrap();
        let schema_now = schema(&path).unwrap();
        assert_eq!(entry(&schema_now, "default_model")["value"], "model-b");
        assert_eq!(entry(&schema_now, "default_model")["set"], true);
        assert_eq!(entry(&schema_now, "max_browse_chars")["value"], 9000);
        assert!(!dashboard(&path).files_writable);
        let before = std::fs::read_to_string(&path).unwrap();
        let error = set(&path, "max_browse_chars", &json!("many"), None).unwrap_err();
        assert!(error.contains("max_browse_chars"), "{error}");
        assert!(set(&path, "dashboard.no_such_key", &json!(1), None).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        assert!(unset(&path, "max_browse_chars").unwrap());
        assert!(!unset(&path, "max_browse_chars").unwrap());
    }

    #[test]
    fn secrets_are_listed_as_set_without_their_value() {
        let (_dir, path) = file();
        set(&path, "api_keys.anthropic", &json!("sk-secret-value"), None).unwrap();
        let schema = schema(&path).unwrap();
        let key = entry(&schema, "api_keys.anthropic");
        assert_eq!(key["secret"], true);
        assert_eq!(key["set"], true);
        assert_eq!(key["value"], "");
        assert!(!schema.to_string().contains("sk-secret-value"));
        assert!(is_secret("web_search.api_key"));
        assert!(!is_secret("web_search.api_key_env"));
        assert!(!is_secret("budgets.max_tokens"));
    }

    #[test]
    fn quoted_key_parts_keep_their_dots() {
        assert_eq!(
            split_key("provider_routing.\"a.b\".order").unwrap(),
            ["provider_routing", "a.b", "order"]
        );
        assert!(split_key("a..b").is_err());
    }
}
