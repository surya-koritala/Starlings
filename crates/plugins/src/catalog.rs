//! Catalog sources: public listings read as indexes, so `plugin search`,
//! `plugin browse` and `skill search` reach thousands of real entries.
//!
//! - `mcp-registry[:URL]`: the official MCP server registry. Every server
//!   with a streamable HTTP endpoint or an npm or PyPI package becomes a
//!   tools plugin whose manifest is written at install (an MCP server is a
//!   tools plugin as it is); it then goes through the same scan and grant as
//!   any plugin.
//! - `github-topic:TOPIC`: public repositories with a GitHub topic (at most
//!   1,000, the search API's limit); one installs when it carries a
//!   `plugin.toml`.
//! - `clawhub[:URL]` and `skills.sh[:URL]`: public skill registries, for
//!   the skills hub; both are searched live (each lists tens of thousands).
//!
//! A listing is fetched once and cached for `[plugins] catalog_cache_hours`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::index::{Index, PluginEntry, SkillEntry};
use crate::manifest::{PluginKind, RunSpec};

/// The official MCP registry.
pub const MCP_REGISTRY: &str = "https://registry.modelcontextprotocol.io";
/// ClawHub's API.
pub const CLAWHUB: &str = "https://clawhub.ai";
/// skills.sh's API.
pub const SKILLS_SH: &str = "https://skills.sh";
/// Prefix of the catalog source of a generated entry.
pub const MCP_SOURCE_PREFIX: &str = "mcp-registry:";
const MAX_PAGES: usize = 1000;

/// A catalog location: its kind and base URL or topic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Catalog {
    McpRegistry(String),
    GithubTopic(String),
    ClawHub(String),
    SkillsSh(String),
}

impl Catalog {
    /// The catalog `location` names, if it names one.
    pub fn parse(location: &str) -> Option<Self> {
        let (kind, rest) = location.split_once(':').unwrap_or((location, ""));
        let base = |default: &str| {
            if rest.starts_with("http") {
                rest.trim_end_matches('/').to_string()
            } else {
                default.to_string()
            }
        };
        match kind {
            "mcp-registry" => Some(Self::McpRegistry(base(MCP_REGISTRY))),
            "github-topic" if !rest.is_empty() => Some(Self::GithubTopic(rest.to_string())),
            "clawhub" => Some(Self::ClawHub(base(CLAWHUB))),
            "skills.sh" => Some(Self::SkillsSh(base(SKILLS_SH))),
            _ => None,
        }
    }

    /// Whether the catalog is searched live rather than listed in full.
    pub fn search_only(&self) -> bool {
        matches!(self, Self::SkillsSh(_) | Self::ClawHub(_))
    }

    /// Search a search-only catalog for `query`.
    pub async fn search(&self, query: &str) -> Result<Index, String> {
        match self {
            Self::SkillsSh(base) => skills_sh_search(base, query).await,
            Self::ClawHub(base) => clawhub_search(base, query).await,
            _ => Ok(Index::default()),
        }
    }
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .user_agent(concat!("starlings/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|error| error.to_string())
}

async fn get_json(client: &reqwest::Client, url: &str) -> Result<Value, String> {
    let mut request = client.get(url).header("Accept", "application/json");
    if url.starts_with("https://api.github.com/") {
        if let Ok(token) = std::env::var("GITHUB_TOKEN") {
            request = request.bearer_auth(token);
        }
    }
    let response = request
        .send()
        .await
        .map_err(|error| format!("{url}: {error}"))?;
    if !response.status().is_success() {
        return Err(format!("{url}: HTTP {}", response.status().as_u16()));
    }
    response
        .json()
        .await
        .map_err(|error| format!("{url}: {error}"))
}

/// The plugin name for registry server `name` (`io.github.owner/repo`):
/// its last segment, lower-cased, other characters as `-`, at most 32
/// bytes. `None` when nothing usable is left.
pub fn plugin_name(name: &str) -> Option<String> {
    let last = name.rsplit('/').next().unwrap_or(name);
    let mut out = String::new();
    for c in last.chars().flat_map(char::to_lowercase) {
        let c = if c.is_ascii_lowercase() || c.is_ascii_digit() {
            c
        } else {
            '-'
        };
        if !(c == '-' && (out.is_empty() || out.ends_with('-'))) {
            out.push(c);
        }
    }
    let mut out: String = out.chars().take(32).collect();
    while out.ends_with('-') {
        out.pop();
    }
    crate::manifest::valid_name(&out).then_some(out)
}

fn text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The `[run]` of a registry server: its streamable HTTP endpoint, else an
/// npm package through `npx`, else a PyPI package through `uvx`. `None`
/// for servers that need something else (containers, bundles, headers).
pub fn registry_run(server: &Value) -> Option<RunSpec> {
    let names = |list: Option<&Value>| -> Vec<String> {
        list.and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|variable| variable.get("name").and_then(Value::as_str))
            .map(str::to_string)
            .collect()
    };
    for remote in server
        .get("remotes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let url = text(remote, "url");
        let headers = remote
            .get("headers")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if text(remote, "type") != "streamable-http" || !url.starts_with("https://") {
            continue;
        }
        let authorization = headers
            .iter()
            .any(|header| text(header, "name").eq_ignore_ascii_case("authorization"));
        if headers.len() > usize::from(authorization) {
            continue;
        }
        return Some(RunSpec {
            url: Some(url),
            bearer_token_env: authorization.then(|| "MCP_SERVER_TOKEN".to_string()),
            ..RunSpec::default()
        });
    }
    for package in server
        .get("packages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let identifier = text(package, "identifier");
        let version = text(package, "version");
        let transport = package
            .get("transport")
            .map(|transport| text(transport, "type"))
            .unwrap_or_else(|| "stdio".into());
        if identifier.is_empty() || transport != "stdio" {
            continue;
        }
        let env = names(package.get("environmentVariables"));
        let pinned = |separator: &str| {
            if version.is_empty() || version == "latest" {
                identifier.clone()
            } else {
                format!("{identifier}{separator}{version}")
            }
        };
        let (command, args, hosts) = match text(package, "registryType").as_str() {
            "npm" => (
                "npx",
                vec!["-y".to_string(), pinned("@")],
                vec!["registry.npmjs.org".to_string()],
            ),
            "pypi" => (
                "uvx",
                vec![pinned("==")],
                vec!["pypi.org".to_string(), "files.pythonhosted.org".to_string()],
            ),
            _ => continue,
        };
        return Some(RunSpec {
            command: command.into(),
            args,
            env,
            allowed_hosts: hosts,
            ..RunSpec::default()
        });
    }
    None
}

/// The plugin entry of one registry server, when it can be run.
pub fn registry_entry(server: &Value) -> Option<PluginEntry> {
    let full = text(server, "name");
    let run = registry_run(server)?;
    let mut tags = vec!["mcp".to_string()];
    tags.push(if run.url.is_some() { "remote" } else { "local" }.into());
    Some(PluginEntry {
        name: plugin_name(&full)?,
        version: text(server, "version"),
        description: text(server, "description").chars().take(300).collect(),
        kinds: vec![PluginKind::Tools],
        source: format!("{MCP_SOURCE_PREFIX}{full}"),
        license: None,
        homepage: Some(text(server, "websiteUrl"))
            .filter(|url| !url.is_empty())
            .or_else(|| {
                server
                    .get("repository")
                    .map(|repository| text(repository, "url"))
                    .filter(|url| !url.is_empty())
            }),
        tags,
        run: Some(run),
    })
}

async fn mcp_registry(
    base: &str,
    on_page: &mut (dyn FnMut(usize) + Send),
) -> Result<Index, String> {
    let client = client()?;
    let mut index = Index {
        schema: 1,
        name: "mcp-registry".into(),
        description: "The official MCP server registry".into(),
        ..Default::default()
    };
    let mut cursor: Option<String> = None;
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..MAX_PAGES {
        let mut url = format!("{base}/v0/servers?limit=100&version=latest");
        if let Some(cursor) = &cursor {
            url.push_str(&format!("&cursor={}", urlencode(cursor)));
        }
        let page = get_json(&client, &url).await?;
        for item in page
            .get("servers")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let latest = item
                .pointer("/_meta/io.modelcontextprotocol.registry~1official/isLatest")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let Some(server) = item.get("server").filter(|_| latest) else {
                continue;
            };
            if let Some(entry) = registry_entry(server) {
                if seen.insert(entry.source.clone()) {
                    index.plugins.push(entry);
                }
            }
        }
        on_page(index.plugins.len());
        cursor = page
            .pointer("/metadata/nextCursor")
            .and_then(Value::as_str)
            .map(str::to_string);
        if cursor.is_none() {
            break;
        }
    }
    Ok(index)
}

fn urlencode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

async fn github_topic(
    topic: &str,
    on_page: &mut (dyn FnMut(usize) + Send),
) -> Result<Index, String> {
    let client = client()?;
    let mut index = Index {
        schema: 1,
        name: format!("github-topic:{topic}"),
        description: format!("Public GitHub repositories with the topic {topic}"),
        ..Default::default()
    };
    for page in 1..=10 {
        let url = format!(
            "https://api.github.com/search/repositories?q=topic:{}&sort=stars&per_page=100&page={page}",
            urlencode(topic)
        );
        let reply = get_json(&client, &url).await?;
        let items = reply
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for item in &items {
            let Some(name) = plugin_name(&text(item, "name")) else {
                continue;
            };
            index.plugins.push(PluginEntry {
                name,
                version: String::new(),
                description: text(item, "description").chars().take(300).collect(),
                kinds: Vec::new(),
                source: format!("{}.git", text(item, "html_url")),
                license: item
                    .pointer("/license/spdx_id")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                homepage: Some(text(item, "html_url")),
                tags: vec!["github".into(), topic.to_string()],
                run: None,
            });
        }
        on_page(index.plugins.len());
        if items.len() < 100 {
            break;
        }
    }
    Ok(index)
}

/// Search ClawHub for `query`: its results as skill entries
/// (`clawhub:SLUG`, fetched as SKILL.md text at install).
pub async fn clawhub_search(base: &str, query: &str) -> Result<Index, String> {
    let client = client()?;
    let reply = get_json(
        &client,
        &format!("{base}/api/v1/search?q={}&limit=50", urlencode(query)),
    )
    .await?;
    let mut index = Index {
        schema: 1,
        name: "clawhub".into(),
        ..Default::default()
    };
    for item in reply
        .get("results")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let reference = item
            .pointer("/install/reference")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let slug = reference.rsplit('/').next().unwrap_or_default().to_string();
        if slug.is_empty() {
            continue;
        }
        index.skills.push(SkillEntry {
            name: slug.clone(),
            version: String::new(),
            description: format!(
                "{} ({} downloads on ClawHub, by {})",
                text(item, "displayName"),
                item.get("downloads").and_then(Value::as_u64).unwrap_or(0),
                reference.split('/').next().unwrap_or_default()
            ),
            category: item
                .pointer("/categories/0")
                .and_then(Value::as_str)
                .unwrap_or("other")
                .to_string(),
            source: format!("clawhub:{slug}"),
            tags: vec!["clawhub".into()],
        });
    }
    Ok(index)
}

/// Search skills.sh for `query`: its results as skill entries whose source
/// is the GitHub repository holding them (`URL#?NAME` asks the hub to find
/// the skill named NAME in it).
pub async fn skills_sh_search(base: &str, query: &str) -> Result<Index, String> {
    let client = client()?;
    let reply = get_json(
        &client,
        &format!("{base}/api/search?q={}", urlencode(query)),
    )
    .await?;
    let mut index = Index {
        schema: 1,
        name: "skills.sh".into(),
        ..Default::default()
    };
    for item in reply
        .get("skills")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let (repository, name) = (text(item, "source"), text(item, "skillId"));
        if repository.is_empty() || name.is_empty() {
            continue;
        }
        index.skills.push(SkillEntry {
            name: name.clone(),
            version: String::new(),
            description: format!(
                "{} installs (skills.sh), from github.com/{repository}",
                item.get("installs").and_then(Value::as_u64).unwrap_or(0)
            ),
            category: "skills.sh".into(),
            source: format!("https://github.com/{repository}.git#?{name}"),
            tags: vec!["skills.sh".into()],
        });
    }
    Ok(index)
}

/// The SKILL.md text of ClawHub skill `slug`.
pub async fn clawhub_skill(base: &str, slug: &str) -> Result<String, String> {
    let client = client()?;
    let reply = get_json(
        &client,
        &format!("{base}/api/v1/skills/{}", urlencode(slug)),
    )
    .await?;
    reply
        .pointer("/skill/description")
        .and_then(Value::as_str)
        .filter(|text| text.trim_start().starts_with("---"))
        .map(str::to_string)
        .ok_or_else(|| format!("ClawHub has no SKILL.md text for '{slug}'"))
}

/// How long a fetched listing is reused: `[plugins] catalog_cache_hours`
/// (default 24).
pub fn ttl() -> Duration {
    let hours = crate::PluginSettings::load()
        .map(|settings| settings.catalog_cache_hours)
        .unwrap_or(24);
    Duration::from_secs(hours.saturating_mul(3600))
}

/// Where cached listings are kept.
pub fn cache_dir() -> PathBuf {
    std::env::var_os("STARLINGS_CATALOG_CACHE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            dirs::cache_dir()
                .unwrap_or_else(std::env::temp_dir)
                .join("starlings")
                .join("catalog")
        })
}

fn cache_path(directory: &Path, location: &str) -> PathBuf {
    let digest = ring::digest::digest(&ring::digest::SHA256, location.as_bytes());
    let name: String = digest.as_ref()[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    directory.join(format!("{name}.json"))
}

/// How the CLI starts a refresh in the background: it runs `starlings
/// plugin catalog-refresh LOCATION` as a detached process. Without one (a
/// library, a test) a stale listing is fetched in place.
static BACKGROUND_REFRESH: std::sync::OnceLock<fn(&str)> = std::sync::OnceLock::new();

/// Fetch listings in the background with `spawn` from now on.
pub fn set_background_refresh(spawn: fn(&str)) {
    let _ = BACKGROUND_REFRESH.set(spawn);
}

/// Pages a full listing takes when none was fetched before.
fn expected_pages(catalog: &Catalog) -> usize {
    match catalog {
        Catalog::McpRegistry(_) => 900,
        _ => 10,
    }
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    path.with_extension(suffix)
}

fn read_cache(path: &Path) -> Option<Index> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Index>(&text).ok())
}

fn fresh(path: &Path, ttl: Duration) -> bool {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|age| age < ttl)
}

/// A refresh in progress: pages fetched and pages expected.
fn running(path: &Path) -> Option<(usize, usize)> {
    let progress: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(sibling(path, "progress.json")).ok()?)
            .ok()?;
    let updated = progress["updated"].as_u64()?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    (now.saturating_sub(updated) < 120).then(|| {
        (
            progress["pages"].as_u64().unwrap_or(0) as usize,
            progress["expected"].as_u64().unwrap_or(1).max(1) as usize,
        )
    })
}

/// Fetch `catalog`'s full listing into the cache, recording progress as it
/// goes (`starlings plugin catalog-refresh`).
pub async fn refresh(catalog: &Catalog, location: &str) -> Result<Index, String> {
    let directory = cache_dir();
    std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    let path = cache_path(&directory, location);
    let expected = std::fs::read_to_string(sibling(&path, "meta.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|meta| meta["pages"].as_u64())
        .map_or_else(|| expected_pages(catalog), |pages| pages as usize);
    let progress_path = sibling(&path, "progress.json");
    let write_progress = |pages: usize| {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        let _ = std::fs::write(
            &progress_path,
            serde_json::json!({"pages": pages, "expected": expected, "updated": now, "pid": std::process::id()}).to_string(),
        );
    };
    write_progress(0);
    let mut pages = 0usize;
    let mut on_page = |_entries: usize| {
        pages += 1;
        write_progress(pages);
    };
    let fetched = match catalog {
        Catalog::McpRegistry(base) => mcp_registry(base, &mut on_page).await,
        Catalog::GithubTopic(topic) => github_topic(topic, &mut on_page).await,
        Catalog::ClawHub(_) | Catalog::SkillsSh(_) => Ok(Index::default()),
    };
    let _ = std::fs::remove_file(&progress_path);
    let index = fetched?;
    let text = serde_json::to_string(&index).map_err(|error| error.to_string())?;
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&temporary, text).map_err(|error| error.to_string())?;
    std::fs::rename(&temporary, &path).map_err(|error| error.to_string())?;
    let _ = std::fs::write(
        sibling(&path, "meta.json"),
        serde_json::json!({"pages": pages.max(1)}).to_string(),
    );
    Ok(index)
}

/// Start background refreshes of the listing catalogs among `locations`
/// that are older than their cache period and not already being fetched.
/// Called when a session, the gateway or the dashboard starts and on their
/// timers.
pub fn warm(locations: &[String], ttl: Duration) {
    if let Some(spawn) = BACKGROUND_REFRESH.get() {
        warm_with(locations, ttl, *spawn);
    }
}

fn warm_with(locations: &[String], ttl: Duration, spawn: fn(&str)) {
    for location in locations {
        if Catalog::parse(location).is_none_or(|catalog| catalog.search_only()) {
            continue;
        }
        let path = cache_path(&cache_dir(), location);
        if !fresh(&path, ttl) && running(&path).is_none() {
            spawn(location);
            // Mark it started so a second caller in the next moments does
            // not start another.
            let _ = std::fs::create_dir_all(cache_dir());
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_secs());
            let _ = std::fs::write(
                sibling(&path, "progress.json"),
                serde_json::json!({"pages": 0, "expected": 1, "updated": now}).to_string(),
            );
        }
    }
}

/// The listing of `catalog`: the cache when it is younger than `ttl`.
/// Otherwise, with a background refresher set, the refresh is started (if
/// it is not running) and the older cache is returned at once; with no
/// cache yet the answer is an error saying how far the first fetch is
/// ("registry still loading (N%)"), so other indexes answer without
/// waiting. With no refresher the listing is fetched in place.
pub async fn load(catalog: &Catalog, location: &str, ttl: Duration) -> Result<Index, String> {
    load_with(catalog, location, ttl, BACKGROUND_REFRESH.get().copied()).await
}

async fn load_with(
    catalog: &Catalog,
    location: &str,
    ttl: Duration,
    background: Option<fn(&str)>,
) -> Result<Index, String> {
    let directory = cache_dir();
    let path = cache_path(&directory, location);
    if fresh(&path, ttl) {
        if let Some(index) = read_cache(&path) {
            return Ok(index);
        }
    }
    if let Some(spawn) = background {
        warm_with(&[location.to_string()], ttl, spawn);
        if let Some(index) = read_cache(&path) {
            return Ok(index);
        }
        let (pages, expected) = running(&path).unwrap_or((0, expected_pages(catalog)));
        let percent = (pages * 100 / expected.max(1)).min(99);
        return Err(format!(
            "registry still loading ({percent}%); its entries appear when the fetch in the background ends"
        ));
    }
    refresh(catalog, location).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// One cache directory for every test of this module (the variable is
    /// process-wide); each test uses its own locations in it.
    fn test_cache() -> &'static Path {
        static DIRECTORY: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
        let directory = DIRECTORY.get_or_init(|| tempfile::tempdir().unwrap());
        std::env::set_var("STARLINGS_CATALOG_CACHE", directory.path());
        directory.path()
    }

    #[test]
    fn locations_name_catalogs() {
        assert_eq!(
            Catalog::parse("mcp-registry"),
            Some(Catalog::McpRegistry(MCP_REGISTRY.into()))
        );
        assert_eq!(
            Catalog::parse("mcp-registry:http://127.0.0.1:9/"),
            Some(Catalog::McpRegistry("http://127.0.0.1:9".into()))
        );
        assert_eq!(
            Catalog::parse("github-topic:mcp-server"),
            Some(Catalog::GithubTopic("mcp-server".into()))
        );
        assert_eq!(Catalog::parse("github-topic:"), None);
        assert_eq!(
            Catalog::parse("clawhub"),
            Some(Catalog::ClawHub(CLAWHUB.into()))
        );
        assert!(Catalog::parse("skills.sh").unwrap().search_only());
        assert_eq!(Catalog::parse("https://example.com/index.json"), None);
    }

    #[test]
    fn registry_servers_become_runnable_tools_plugins_or_are_left_out() {
        assert_eq!(
            plugin_name("io.github.Some_Owner/My..Server!").as_deref(),
            Some("my-server")
        );
        assert_eq!(plugin_name("x/!!!"), None);
        let remote = registry_entry(&json!({
            "name": "ac.compare/air-conditioners", "version": "1.1.0",
            "description": "Prices", "websiteUrl": "https://compare.ac",
            "remotes": [{"type": "streamable-http", "url": "https://compare.ac/api/mcp"}]
        }))
        .unwrap();
        assert_eq!(remote.name, "air-conditioners");
        assert_eq!(remote.source, "mcp-registry:ac.compare/air-conditioners");
        assert_eq!(
            remote.run.as_ref().unwrap().url.as_deref(),
            Some("https://compare.ac/api/mcp")
        );
        let npm = registry_entry(&json!({
            "name": "io.github.o/files", "version": "2.0.0",
            "packages": [{"registryType": "npm", "identifier": "@o/files", "version": "2.0.0",
                "transport": {"type": "stdio"},
                "environmentVariables": [{"name": "FILES_TOKEN", "isSecret": true}]}]
        }))
        .unwrap();
        let run = npm.run.unwrap();
        assert_eq!(
            (run.command.as_str(), run.args.clone()),
            ("npx", vec!["-y".to_string(), "@o/files@2.0.0".to_string()])
        );
        assert_eq!(run.env, ["FILES_TOKEN"]);
        assert_eq!(run.allowed_hosts, ["registry.npmjs.org"]);
        let pypi = registry_entry(&json!({"name": "a/b", "packages": [{"registryType": "pypi", "identifier": "b-mcp", "version": "1.0"}]})).unwrap();
        assert_eq!(pypi.run.unwrap().args, ["b-mcp==1.0"]);
        for unrunnable in [
            json!({"name": "a/c", "packages": [{"registryType": "oci", "identifier": "img"}]}),
            json!({"name": "a/d", "remotes": [{"type": "sse", "url": "https://d/sse"}]}),
            json!({"name": "a/e", "remotes": [{"type": "streamable-http", "url": "https://e", "headers": [{"name": "X-Api-Key"}]}]}),
        ] {
            assert_eq!(registry_entry(&unrunnable), None, "{unrunnable}");
        }
    }

    #[tokio::test]
    async fn listings_are_paged_and_cached() {
        use wiremock::matchers::{method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        let entry = |name: &str| {
            json!({"server": {"name": name, "version": "1", "remotes": [{"type": "streamable-http", "url": format!("https://{name}.example/mcp")}]},
            "_meta": {"io.modelcontextprotocol.registry/official": {"isLatest": true}}})
        };
        Mock::given(method("GET"))
            .and(path("/v0/servers"))
            .and(query_param("cursor", "p2"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"servers": [entry("two")], "metadata": {}})),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v0/servers"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({"servers": [entry("one"), entry("one")], "metadata": {"nextCursor": "p2"}}),
            ))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v1/search"))
            .and(query_param("q", "tidy notes"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"results": [{"displayName": "Tidy", "downloads": 9, "categories": ["productivity"], "install": {"kind": "clawhub", "reference": "someone/tidy"}}]})))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({"skills": [{"source": "o/skills", "skillId": "pdf", "installs": 5}]}),
            ))
            .mount(&server)
            .await;
        test_cache();
        let location = format!("mcp-registry:{}", server.uri());
        let catalog = Catalog::parse(&location).unwrap();
        let index = load(&catalog, &location, Duration::from_secs(3600))
            .await
            .unwrap();
        let names: Vec<&str> = index
            .plugins
            .iter()
            .map(|plugin| plugin.name.as_str())
            .collect();
        assert_eq!(names, ["one", "two"]);
        // The second read comes from the cache (the first page expects one hit).
        assert_eq!(
            load(&catalog, &location, Duration::from_secs(3600))
                .await
                .unwrap(),
            index
        );
        let clawhub = Catalog::parse(&format!("clawhub:{}", server.uri())).unwrap();
        let skills = clawhub.search("tidy notes").await.unwrap();
        assert_eq!(skills.skills[0].source, "clawhub:tidy");
        assert_eq!(skills.skills[0].category, "productivity");
        let skills_sh = Catalog::parse(&format!("skills.sh:{}", server.uri())).unwrap();
        let found = skills_sh.search("pdf").await.unwrap();
        assert_eq!(
            found.skills[0].source,
            "https://github.com/o/skills.git#?pdf"
        );
    }

    #[tokio::test]
    async fn with_a_background_refresher_a_search_never_waits_for_the_listing() {
        static STARTED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        fn spawn(_: &str) {
            STARTED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        let cache = test_cache();
        let location = "mcp-registry:http://127.0.0.1:9";
        let catalog = Catalog::parse(location).unwrap();
        let ttl = Duration::from_secs(3600);
        // No cache: the refresh starts once and the answer says how far it is.
        let first = load_with(&catalog, location, ttl, Some(spawn))
            .await
            .unwrap_err();
        assert!(first.starts_with("registry still loading (0%)"), "{first}");
        let again = load_with(&catalog, location, ttl, Some(spawn))
            .await
            .unwrap_err();
        assert!(again.contains("still loading"));
        assert_eq!(
            STARTED.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "one refresh at a time"
        );
        // Progress is reported from the running fetch.
        let path = cache_path(cache, location);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        std::fs::write(
            sibling(&path, "progress.json"),
            json!({"pages": 450, "expected": 900, "updated": now}).to_string(),
        )
        .unwrap();
        let half = load_with(&catalog, location, ttl, Some(spawn))
            .await
            .unwrap_err();
        assert!(half.starts_with("registry still loading (50%)"), "{half}");
        // A stale cache answers at once while the refresh runs.
        let stale = Index {
            plugins: vec![PluginEntry {
                name: "old".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        std::fs::write(&path, serde_json::to_string(&stale).unwrap()).unwrap();
        let answered = load_with(&catalog, location, Duration::ZERO, Some(spawn))
            .await
            .unwrap();
        assert_eq!(answered.plugins[0].name, "old");
    }
}
