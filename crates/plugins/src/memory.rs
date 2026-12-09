//! External memory providers behind the kernel's [`ExternalMemory`] trait:
//! hosted services (Mem0, Honcho, Zep), a generic HTTP contract, a local
//! file and a plugin's program. `[external_memory]` in the configuration
//! file selects one; the built-in memory keeps working beside it.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use kernel::context::ExternalMemory;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::host::PluginChannel;

/// The provider names `[external_memory] provider` accepts, besides
/// `plugin:<name>`.
pub const PROVIDERS: [&str; 5] = ["mem0", "honcho", "zep", "http", "file"];

/// `[external_memory]` in the configuration file.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MemorySettings {
    /// `mem0`, `honcho`, `zep`, `http`, `file`, `plugin:<name>`, or empty
    /// for none.
    pub provider: String,
    /// The service's address; each hosted provider has a default.
    pub base_url: Option<String>,
    /// Variable that holds the key; each hosted provider has a default.
    pub api_key_env: Option<String>,
    /// Whose memories these are, as the service names its users.
    pub user_id: String,
    /// Workspace or application name, where the service has one.
    pub workspace: String,
    /// Most memories recalled per turn.
    pub top_k: usize,
    /// Ask the provider before each turn.
    pub prefetch: bool,
    /// Tell the provider about each finished turn.
    pub sync: bool,
    /// `file`: where exchanges are kept (default: `external-memory.jsonl`
    /// in the data directory).
    pub path: Option<PathBuf>,
    /// Seconds one request may take.
    pub timeout_secs: u64,
}

impl Default for MemorySettings {
    fn default() -> Self {
        Self {
            provider: String::new(),
            base_url: None,
            api_key_env: None,
            user_id: "default".into(),
            workspace: "starlings".into(),
            top_k: 5,
            prefetch: true,
            sync: true,
            path: None,
            timeout_secs: 6,
        }
    }
}

impl MemorySettings {
    /// `[external_memory]` of the configuration file.
    pub fn load() -> Result<Self, String> {
        crate::config_section("external_memory")
    }

    /// The plugin named by `provider = "plugin:<name>"`.
    pub fn plugin(&self) -> Option<&str> {
        self.provider.strip_prefix(crate::PLUGIN_PREFIX)
    }

    /// The `file` provider's file (`path`, or `external-memory.jsonl` in
    /// `data_dir`).
    pub fn file_path(&self, data_dir: &std::path::Path) -> PathBuf {
        self.path
            .clone()
            .unwrap_or_else(|| data_dir.join("external-memory.jsonl"))
    }

    /// The variable that holds the provider's key, when it has one.
    pub fn key_variable(&self) -> Option<String> {
        self.api_key_env.clone().or_else(|| {
            match self.provider.as_str() {
                "mem0" => Some("MEM0_API_KEY"),
                "honcho" => Some("HONCHO_API_KEY"),
                "zep" => Some("ZEP_API_KEY"),
                _ => None,
            }
            .map(str::to_string)
        })
    }
}

/// Forget everything a plugin memory provider holds
/// (`starlings/memory/reset`).
pub async fn reset_plugin(channel: &dyn PluginChannel) -> Result<(), String> {
    channel
        .request(
            "starlings/memory/reset",
            json!({}),
            Some(Duration::from_secs(30)),
        )
        .await
        .map(|_| ())
}

/// The memories in a service's answer: a list at the top or under
/// `results`, `memories`, `edges`, `data` or `items`, whose entries are
/// strings or objects with `memory`, `text`, `content`, `fact` or
/// `summary`.
pub fn memory_texts(reply: &Value) -> Vec<String> {
    let list = match reply {
        Value::Array(items) => Some(items),
        Value::Object(map) => ["results", "memories", "edges", "data", "items"]
            .iter()
            .find_map(|key| map.get(*key).and_then(Value::as_array)),
        _ => None,
    };
    list.into_iter()
        .flatten()
        .filter_map(|item| match item {
            Value::String(text) => Some(text.clone()),
            Value::Object(map) => ["memory", "text", "content", "fact", "summary"]
                .iter()
                .find_map(|key| map.get(*key).and_then(Value::as_str))
                .map(str::to_string),
            _ => None,
        })
        .map(|text| text.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|text| !text.is_empty())
        .collect()
}

fn bullets(texts: Vec<String>, limit: usize) -> Option<String> {
    let lines: Vec<String> = texts
        .into_iter()
        .take(limit.max(1))
        .map(|text| format!("- {text}"))
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Service {
    Mem0,
    Honcho,
    Zep,
    Http,
}

/// A memory service reached over HTTP.
pub struct HttpMemory {
    service: Service,
    name: &'static str,
    base: String,
    key: Option<String>,
    settings: MemorySettings,
    client: reqwest::Client,
}

/// Percent-encode one path segment.
fn segment(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

impl HttpMemory {
    fn new(
        service: Service,
        settings: &MemorySettings,
        key: Option<String>,
    ) -> Result<Self, String> {
        let (name, default_base, needs_key) = match service {
            Service::Mem0 => ("mem0", Some("https://api.mem0.ai"), true),
            Service::Honcho => ("honcho", Some("https://api.honcho.dev"), true),
            Service::Zep => ("zep", Some("https://api.getzep.com"), true),
            Service::Http => ("http", None, false),
        };
        let base = settings
            .base_url
            .clone()
            .or_else(|| default_base.map(str::to_string))
            .ok_or("[external_memory] provider = \"http\" needs base_url")?;
        if !(base.starts_with("https://") || base.starts_with("http://")) {
            return Err(format!(
                "[external_memory] base_url '{base}' must be an http(s) URL"
            ));
        }
        if needs_key && key.is_none() && settings.base_url.is_none() {
            return Err(format!(
                "external memory provider '{name}' needs its key in the variable named by [external_memory] api_key_env"
            ));
        }
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(settings.timeout_secs.max(1)))
            .user_agent(concat!("starlings/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|error| error.to_string())?;
        Ok(Self {
            service,
            name,
            base: base.trim_end_matches('/').to_string(),
            key,
            settings: settings.clone(),
            client,
        })
    }

    async fn post(&self, path: &str, body: Value) -> Result<Value, String> {
        let mut request = self.client.post(format!("{}{path}", self.base)).json(&body);
        if let Some(key) = &self.key {
            request = request.header(
                "Authorization",
                match self.service {
                    Service::Mem0 => format!("Token {key}"),
                    Service::Zep => format!("Api-Key {key}"),
                    Service::Honcho | Service::Http => format!("Bearer {key}"),
                },
            );
        }
        let response = request
            .send()
            .await
            .map_err(|error| format!("{}: {}", self.name, error.without_url()))?;
        let status = response.status();
        let text = response
            .text()
            .await
            .map_err(|error| format!("{}: {}", self.name, error.without_url()))?;
        if !status.is_success() {
            let detail: String = text.chars().take(200).collect();
            return Err(format!("{}: HTTP {} {detail}", self.name, status.as_u16()));
        }
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&text).map_err(|_| format!("{}: the answer is not JSON", self.name))
    }
}

#[async_trait::async_trait]
impl ExternalMemory for HttpMemory {
    fn name(&self) -> &str {
        self.name
    }

    async fn prefetch(&self, session: &str, query: &str) -> Result<Option<String>, String> {
        if !self.settings.prefetch {
            return Ok(None);
        }
        let (user, top_k) = (&self.settings.user_id, self.settings.top_k);
        match self.service {
            Service::Mem0 => {
                let reply = self
                    .post(
                        "/v1/memories/search/",
                        json!({"query": query, "user_id": user, "top_k": top_k}),
                    )
                    .await?;
                Ok(bullets(memory_texts(&reply), top_k))
            }
            Service::Honcho => {
                let reply = self
                    .post(
                        &format!(
                            "/v2/workspaces/{}/peers/{}/chat",
                            segment(&self.settings.workspace),
                            segment(user)
                        ),
                        json!({"query": query, "session_id": session}),
                    )
                    .await?;
                Ok(reply
                    .get("content")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .map(str::to_string))
            }
            Service::Zep => {
                let reply = self
                    .post(
                        "/api/v2/graph/search",
                        json!({"user_id": user, "query": query, "limit": top_k}),
                    )
                    .await?;
                Ok(bullets(memory_texts(&reply), top_k))
            }
            Service::Http => {
                let reply = self
                    .post(
                        "/search",
                        json!({"query": query, "session": session, "user_id": user, "top_k": top_k}),
                    )
                    .await?;
                Ok(bullets(memory_texts(&reply), top_k))
            }
        }
    }

    async fn sync_turn(&self, session: &str, user: &str, assistant: &str) -> Result<(), String> {
        if !self.settings.sync {
            return Ok(());
        }
        let owner = &self.settings.user_id;
        let (path, body) = match self.service {
            Service::Mem0 => (
                "/v1/memories/".to_string(),
                json!({
                    "messages": [{"role": "user", "content": user}, {"role": "assistant", "content": assistant}],
                    "user_id": owner,
                    "metadata": {"session": session},
                }),
            ),
            Service::Honcho => (
                format!(
                    "/v2/workspaces/{}/sessions/{}/messages",
                    segment(&self.settings.workspace),
                    segment(session)
                ),
                json!({"messages": [
                    {"peer_id": owner, "content": user},
                    {"peer_id": "assistant", "content": assistant},
                ]}),
            ),
            Service::Zep => (
                format!("/api/v2/threads/{}/messages", segment(session)),
                json!({"messages": [
                    {"role": "user", "name": owner, "content": user},
                    {"role": "assistant", "content": assistant},
                ]}),
            ),
            Service::Http => (
                "/add".to_string(),
                json!({"session": session, "user_id": owner, "user": user, "assistant": assistant}),
            ),
        };
        self.post(&path, body).await.map(|_| ())
    }
}

/// Exchanges kept in a local JSON-lines file and recalled by shared words.
pub struct FileMemory {
    path: PathBuf,
    settings: MemorySettings,
    write: tokio::sync::Mutex<()>,
}

/// Largest file [`FileMemory`] reads back.
const MAX_FILE_MEMORY_BYTES: u64 = 16 * 1024 * 1024;

fn words(text: &str) -> std::collections::BTreeSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| word.chars().count() >= 3)
        .map(str::to_lowercase)
        .collect()
}

fn clip(text: &str, limit: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut cut: String = flat.chars().take(limit).collect();
    if cut.len() < flat.len() {
        cut.push('…');
    }
    cut
}

#[async_trait::async_trait]
impl ExternalMemory for FileMemory {
    fn name(&self) -> &str {
        "file"
    }

    async fn prefetch(&self, session: &str, query: &str) -> Result<Option<String>, String> {
        if !self.settings.prefetch {
            return Ok(None);
        }
        let text = match tokio::fs::metadata(&self.path).await {
            Ok(metadata) if metadata.len() > MAX_FILE_MEMORY_BYTES => {
                return Err(format!("{} is larger than 16 MiB", self.path.display()))
            }
            Ok(_) => tokio::fs::read_to_string(&self.path)
                .await
                .map_err(|error| format!("{}: {error}", self.path.display()))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("{}: {error}", self.path.display())),
        };
        let wanted = words(query);
        let mut scored: Vec<(usize, usize, Value)> = text
            .lines()
            .enumerate()
            .filter_map(|(index, line)| Some((index, serde_json::from_str::<Value>(line).ok()?)))
            // The conversation asking already holds its own turns.
            .filter(|(_, entry)| entry["session"] != session)
            .map(|(index, entry)| {
                let have = words(&format!(
                    "{} {}",
                    entry["user"].as_str().unwrap_or_default(),
                    entry["assistant"].as_str().unwrap_or_default()
                ));
                (wanted.intersection(&have).count(), index, entry)
            })
            .filter(|(score, _, _)| *score > 0)
            .collect();
        // Best match first; of equal matches the newer.
        scored.sort_by(|left, right| right.0.cmp(&left.0).then(right.1.cmp(&left.1)));
        Ok(bullets(
            scored
                .into_iter()
                .map(|(_, _, entry)| {
                    format!(
                        "[{}] user: {} | assistant: {}",
                        entry["at"]
                            .as_str()
                            .unwrap_or_default()
                            .get(..10)
                            .unwrap_or_default(),
                        clip(entry["user"].as_str().unwrap_or_default(), 200),
                        clip(entry["assistant"].as_str().unwrap_or_default(), 300)
                    )
                })
                .collect(),
            self.settings.top_k,
        ))
    }

    async fn sync_turn(&self, session: &str, user: &str, assistant: &str) -> Result<(), String> {
        if !self.settings.sync {
            return Ok(());
        }
        use tokio::io::AsyncWriteExt;
        let line = json!({
            "at": chrono::Utc::now().to_rfc3339(),
            "session": session,
            "user": user,
            "assistant": assistant,
        });
        let _guard = self.write.lock().await;
        if let Some(parent) = self.path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|error| format!("{}: {error}", parent.display()))?;
        }
        let mut file = tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .await
            .map_err(|error| format!("{}: {error}", self.path.display()))?;
        file.write_all(format!("{line}\n").as_bytes())
            .await
            .map_err(|error| format!("{}: {error}", self.path.display()))
    }
}

/// A memory provider served by a plugin's program.
pub struct PluginMemory {
    name: String,
    settings: MemorySettings,
    channel: Arc<dyn PluginChannel>,
}

#[async_trait::async_trait]
impl ExternalMemory for PluginMemory {
    fn name(&self) -> &str {
        &self.name
    }

    async fn prefetch(&self, session: &str, query: &str) -> Result<Option<String>, String> {
        if !self.settings.prefetch {
            return Ok(None);
        }
        let reply = self
            .channel
            .request(
                "starlings/memory/prefetch",
                json!({"session": session, "query": query, "user_id": self.settings.user_id, "top_k": self.settings.top_k}),
                Some(Duration::from_secs(self.settings.timeout_secs.max(1))),
            )
            .await?;
        Ok(reply
            .get("text")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string))
    }

    async fn sync_turn(&self, session: &str, user: &str, assistant: &str) -> Result<(), String> {
        if !self.settings.sync {
            return Ok(());
        }
        self.channel
            .request(
                "starlings/memory/sync",
                json!({"session": session, "user": user, "assistant": assistant, "user_id": self.settings.user_id}),
                Some(Duration::from_secs(self.settings.timeout_secs.max(1))),
            )
            .await
            .map(|_| ())
    }
}

/// The provider `settings` selects, or `None` when none is configured.
/// `data_dir` holds the `file` provider's default file; `plugin` opens the
/// channel to a plugin's program.
pub fn build(
    settings: &MemorySettings,
    data_dir: &std::path::Path,
    plugin: impl FnOnce(&str) -> Result<Arc<dyn PluginChannel>, String>,
) -> Result<Option<Arc<dyn ExternalMemory>>, String> {
    let key = || {
        let default = match settings.provider.as_str() {
            "mem0" => "MEM0_API_KEY",
            "honcho" => "HONCHO_API_KEY",
            "zep" => "ZEP_API_KEY",
            _ => "",
        };
        let name = settings.api_key_env.as_deref().unwrap_or(default);
        std::env::var(name)
            .ok()
            .filter(|key| !key.trim().is_empty())
    };
    let http = |service| -> Result<Option<Arc<dyn ExternalMemory>>, String> {
        Ok(Some(Arc::new(HttpMemory::new(service, settings, key())?)))
    };
    match settings.provider.as_str() {
        "" | "none" | "off" => Ok(None),
        "mem0" => http(Service::Mem0),
        "honcho" => http(Service::Honcho),
        "zep" => http(Service::Zep),
        "http" => http(Service::Http),
        "file" => Ok(Some(Arc::new(FileMemory {
            path: settings
                .path
                .clone()
                .unwrap_or_else(|| data_dir.join("external-memory.jsonl")),
            settings: settings.clone(),
            write: tokio::sync::Mutex::new(()),
        }))),
        other => match other.strip_prefix(crate::PLUGIN_PREFIX) {
            Some(name) => Ok(Some(Arc::new(PluginMemory {
                name: name.to_string(),
                settings: settings.clone(),
                channel: plugin(name)?,
            }))),
            None => Err(format!(
                "unknown [external_memory] provider '{other}': use {}, or plugin:<name>",
                PROVIDERS.join(", ")
            )),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::example::LocalChannel;
    use wiremock::matchers::{body_partial_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn no_plugin(_: &str) -> Result<Arc<dyn PluginChannel>, String> {
        Err("no plugins here".into())
    }

    fn settings(provider: &str, base: &str, key_env: &str) -> MemorySettings {
        MemorySettings {
            provider: provider.into(),
            base_url: Some(base.into()),
            api_key_env: Some(key_env.into()),
            user_id: "ada".into(),
            workspace: "lab one".into(),
            top_k: 2,
            ..Default::default()
        }
    }

    fn provider(settings: &MemorySettings) -> Arc<dyn ExternalMemory> {
        build(settings, std::path::Path::new("."), no_plugin)
            .unwrap()
            .unwrap()
    }

    #[tokio::test]
    async fn mem0_searches_and_adds_with_its_token_header() {
        let server = MockServer::start().await;
        std::env::set_var("P5_TEST_MEM0_KEY", "m0-key");
        Mock::given(method("POST"))
            .and(path("/v1/memories/search/"))
            .and(header("Authorization", "Token m0-key"))
            .and(body_partial_json(
                json!({"query": "tea", "user_id": "ada", "top_k": 2}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                {"id": "1", "memory": "Prefers green tea"},
                {"id": "2", "memory": "Lives in\n Leeds"},
                {"id": "3", "memory": "Third is past top_k"},
            ])))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/memories/"))
            .and(body_partial_json(json!({
                "messages": [{"role": "user", "content": "I like tea"}, {"role": "assistant", "content": "Noted"}],
                "user_id": "ada",
                "metadata": {"session": "s1"},
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"results": []})))
            .expect(1)
            .mount(&server)
            .await;
        let memory = provider(&settings("mem0", &server.uri(), "P5_TEST_MEM0_KEY"));
        assert_eq!(memory.name(), "mem0");
        assert_eq!(
            memory.prefetch("s1", "tea").await.unwrap().as_deref(),
            Some("- Prefers green tea\n- Lives in Leeds")
        );
        memory.sync_turn("s1", "I like tea", "Noted").await.unwrap();
    }

    #[tokio::test]
    async fn honcho_asks_the_peer_and_writes_session_messages() {
        let server = MockServer::start().await;
        std::env::set_var("P5_TEST_HONCHO_KEY", "h-key");
        Mock::given(method("POST"))
            .and(path("/v2/workspaces/lab%20one/peers/ada/chat"))
            .and(header("Authorization", "Bearer h-key"))
            .and(body_partial_json(
                json!({"query": "what do I drink", "session_id": "s 2"}),
            ))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"content": " Ada drinks tea. "})),
            )
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v2/workspaces/lab%20one/sessions/s%202/messages"))
            .and(body_partial_json(json!({"messages": [
                {"peer_id": "ada", "content": "hello"},
                {"peer_id": "assistant", "content": "hi"},
            ]})))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!([])))
            .expect(1)
            .mount(&server)
            .await;
        let memory = provider(&settings("honcho", &server.uri(), "P5_TEST_HONCHO_KEY"));
        assert_eq!(
            memory
                .prefetch("s 2", "what do I drink")
                .await
                .unwrap()
                .as_deref(),
            Some("Ada drinks tea.")
        );
        memory.sync_turn("s 2", "hello", "hi").await.unwrap();
    }

    #[tokio::test]
    async fn zep_searches_the_graph_and_adds_thread_messages() {
        let server = MockServer::start().await;
        std::env::set_var("P5_TEST_ZEP_KEY", "z-key");
        Mock::given(method("POST"))
            .and(path("/api/v2/graph/search"))
            .and(header("Authorization", "Api-Key z-key"))
            .and(body_partial_json(
                json!({"user_id": "ada", "query": "tea", "limit": 2}),
            ))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"edges": [{"fact": "Ada likes tea"}]})),
            )
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/v2/threads/s3/messages"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
        let memory = provider(&settings("zep", &server.uri(), "P5_TEST_ZEP_KEY"));
        assert_eq!(
            memory.prefetch("s3", "tea").await.unwrap().as_deref(),
            Some("- Ada likes tea")
        );
        memory.sync_turn("s3", "u", "a").await.unwrap();
    }

    #[tokio::test]
    async fn the_generic_contract_works_without_a_key_and_reports_failures() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/search"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"results": ["one", {"text": "two"}, 3]})),
            )
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/add"))
            .respond_with(ResponseTemplate::new(500).set_body_string("boom"))
            .mount(&server)
            .await;
        let mut generic = settings("http", &server.uri(), "P5_TEST_UNSET_KEY");
        let memory = provider(&generic);
        assert_eq!(
            memory.prefetch("s", "q").await.unwrap().as_deref(),
            Some("- one\n- two")
        );
        let failure = memory.sync_turn("s", "u", "a").await.unwrap_err();
        assert!(failure.contains("HTTP 500 boom"), "{failure}");
        // Each direction has its switch.
        generic.prefetch = false;
        generic.sync = false;
        let quiet = provider(&generic);
        assert_eq!(quiet.prefetch("s", "q").await.unwrap(), None);
        quiet.sync_turn("s", "u", "a").await.unwrap();
    }

    #[tokio::test]
    async fn the_file_provider_recalls_other_sessions_by_shared_words() {
        let temp = tempfile::tempdir().unwrap();
        let settings = MemorySettings {
            provider: "file".into(),
            top_k: 1,
            ..Default::default()
        };
        let memory = build(&settings, temp.path(), no_plugin).unwrap().unwrap();
        assert_eq!(
            memory.prefetch("s2", "postgres backup").await.unwrap(),
            None
        );
        memory
            .sync_turn("s1", "How do I back up Postgres?", "Use pg_dump nightly.")
            .await
            .unwrap();
        memory
            .sync_turn("s1", "What about the weather?", "Sunny.")
            .await
            .unwrap();
        let recalled = memory
            .prefetch("s2", "postgres backup")
            .await
            .unwrap()
            .unwrap();
        assert!(
            recalled.contains("user: How do I back up Postgres? | assistant: Use pg_dump nightly.")
        );
        assert_eq!(recalled.lines().count(), 1, "top_k");
        // The asking conversation's own turns are not repeated to it.
        assert_eq!(
            memory.prefetch("s1", "postgres backup").await.unwrap(),
            None
        );
        assert!(temp.path().join("external-memory.jsonl").is_file());
    }

    #[tokio::test]
    async fn a_plugin_is_a_memory_provider_through_its_channel() {
        let settings = MemorySettings {
            provider: "plugin:example".into(),
            ..Default::default()
        };
        assert_eq!(settings.plugin(), Some("example"));
        let memory = build(&settings, std::path::Path::new("."), |name| {
            assert_eq!(name, "example");
            Ok(Arc::new(LocalChannel::default()) as Arc<dyn PluginChannel>)
        })
        .unwrap()
        .unwrap();
        assert_eq!(memory.name(), "example");
        assert_eq!(memory.prefetch("s", "deploy steps").await.unwrap(), None);
        memory
            .sync_turn("s", "the deploy steps are A then B", "ok")
            .await
            .unwrap();
        assert_eq!(
            memory
                .prefetch("s", "deploy steps")
                .await
                .unwrap()
                .as_deref(),
            Some("- asked: the deploy steps are A then B; answered: ok")
        );
    }

    #[test]
    fn settings_select_a_provider_or_say_what_is_wrong() {
        let none: MemorySettings = toml::from_str("").unwrap();
        assert!(build(&none, std::path::Path::new("."), no_plugin)
            .unwrap()
            .is_none());
        assert!(none.prefetch && none.sync && none.top_k == 5);
        for (text, expected) in [
            ("provider = \"letta\"", "unknown [external_memory] provider"),
            ("provider = \"http\"", "needs base_url"),
            (
                "provider = \"http\"\nbase_url = \"ftp://x\"",
                "must be an http(s) URL",
            ),
            (
                "provider = \"mem0\"\napi_key_env = \"P5_TEST_UNSET_KEY\"",
                "needs its key",
            ),
            ("provider = \"plugin:x\"", "no plugins here"),
        ] {
            let settings: MemorySettings = toml::from_str(text).unwrap();
            let error = build(&settings, std::path::Path::new("."), no_plugin)
                .err()
                .unwrap_or_default();
            assert!(error.contains(expected), "{text}: {error}");
        }
        assert!(toml::from_str::<MemorySettings>("surprise = 1").is_err());
        assert_eq!(
            memory_texts(&json!({"memories": [{"summary": " a  b "}]})),
            ["a b"]
        );
        assert_eq!(segment("a b/c"), "a%20b%2Fc");
    }
}
