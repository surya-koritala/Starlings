//! The pages beside the chat: settings, provider keys, conversations,
//! scheduled jobs, logs, channels, extensions, profiles, files, models and
//! the system report. Each command is the operation the matching terminal
//! command performs, on the same files and the same kernel.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gateway::config::GatewayConfig;
use gateway::jobs::JobCommand;
use kernel::config::Config;
use kernel::AgentId;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{arg, settings, text, thread_arg, App};
use crate::commands::new_conversation;

/// What a person set on a conversation: a title of their own, a pin, the
/// archive.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub archived: bool,
}

const MAX_FILE_READ: u64 = 2 * 1024 * 1024;
const MAX_LOG_TAIL: u64 = 512 * 1024;

fn opt(args: &Value, name: &str) -> Result<Option<String>, String> {
    Ok(arg::<Option<String>>(args, name)?.filter(|value| !value.trim().is_empty()))
}

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = u32::from(chunk[0]) << 16
            | u32::from(*chunk.get(1).unwrap_or(&0)) << 8
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for (index, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            if index <= chunk.len() {
                out.push(TABLE[(n >> shift) as usize & 63] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

pub(super) fn unbase64(text: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut buffer, mut bits) = (0u32, 0u8);
    for byte in text.bytes().filter(|byte| !byte.is_ascii_whitespace()) {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            _ => return Err("the content is not base64".into()),
        };
        buffer = buffer << 6 | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    Ok(out)
}

fn modified(metadata: &std::fs::Metadata) -> Option<String> {
    metadata
        .modified()
        .ok()
        .map(|time| chrono::DateTime::<chrono::Utc>::from(time).to_rfc3339())
}

impl App {
    /// The commands of the pages; `None` when `command` is not one.
    pub(super) async fn page(&self, command: &str, args: &Value) -> Option<Result<Value, String>> {
        Some(match command {
            "config_schema" => self.config_schema(),
            "config_set" => self.config_set(args).await,
            "config_unset" => self.config_unset(args).await,
            "config_raw" => settings::raw(&self.config_path).map(
                |text| json!({ "path": self.config_path.display().to_string(), "text": text }),
            ),
            "config_save_raw" => self.config_save_raw(args).await,
            "keys" => Ok(self.keys()),
            "key_set" => self.key_set(args).await,
            "key_remove" => self.key_remove(args).await,
            "session_search" => self.session_search(args).await,
            "session_rename" | "session_pin" | "session_archive" => {
                self.session_mark(command, args)
            }
            "session_delete" => self.session_delete(args).await,
            "session_export" => self.session_export(args).await,
            "session_import" => self.session_import(args).await,
            "job_add" => self.job_add(args).await,
            "job_edit" => self.job_edit(args),
            "job_run" => self.job_run(args).await,
            "job_show" => self.job_show(args),
            "logs" => self.logs(args),
            "channels" => self.channels().await,
            "channel_save" => self.channel_save(args),
            "channel_pair" => self.channel_pair(args),
            "channel_unpair" => self.channel_unpair(args),
            "extensions" => self.extensions().await,
            "package_install" | "package_remove" | "package_rollback" => {
                self.package(command, args).await
            }
            "mcp_remove" => self.mcp_remove(args).await,
            "mcp_reconnect" => Ok(json!(self.kernel.connect_mcp_servers().await)),
            "plugins" => match arg::<Vec<String>>(args, "args") {
                Ok(arguments) => crate::plugin_cmd::call(&arguments).await,
                Err(error) => Err(error),
            },
            "skill_hub" => self.skill_hub(args).await,
            "mcp_presets" => Ok(json!(kernel::mcp::presets::PRESETS
                .iter()
                .map(|preset| json!({
                    "name": preset.name,
                    "description": preset.description,
                    "target": preset.target(),
                    "env": preset.env,
                    "arguments": preset.arguments,
                }))
                .collect::<Vec<_>>())),
            "api_server" => self.api_server(),
            "backups" => self.backups(),
            "backup_now" => self.backup_now(),
            "pets" => Ok(json!({
                "pets": crate::slash::PETS
                    .iter()
                    .map(|(name, resting, working)| json!({"name": name, "resting": resting, "working": working}))
                    .collect::<Vec<_>>(),
                "current": crate::slash::settings::ChatSettings::from_config(&self.config()).0.pet,
            })),
            "hooks" => {
                let config = self.config();
                Ok(json!({
                    "hooks": config.hooks,
                    "lines": crate::hooks_cmd::list_lines(&config),
                    "problems": crate::hooks_cmd::problems(&config),
                }))
            }
            "profiles" => Ok(profiles()),
            "profile_create" => profile_create(args),
            "profile_use" => profile_use(args),
            "profile_delete" => profile_delete(args),
            "file_roots" => Ok(json!(self
                .file_roots()
                .iter()
                .map(|(name, path)| json!({"name": name, "path": path.display().to_string()}))
                .collect::<Vec<_>>())),
            "files" => self.files(args),
            "file_read" => self.file_read(args),
            "file_write" => self.file_write(args),
            "file_mkdir" => self.file_mkdir(args),
            "file_delete" => self.file_delete(args),
            "models" => self.models().await,
            "model_set" => self.model_set(args).await,
            "insights" => self.insights(args),
            "system" => Ok(self.system()),
            "doctor" => {
                let call = arg::<Option<bool>>(args, "call")
                    .ok()
                    .flatten()
                    .unwrap_or(false);
                Ok(json!(crate::doctor::run(&self.config_path, call).await))
            }
            "default_thread" => self
                .default_thread(args)
                .await
                .map(|thread| json!(thread.to_string())),
            _ => return None,
        })
    }

    // ----- configuration -------------------------------------------------

    fn config_schema(&self) -> Result<Value, String> {
        let mut schema = settings::schema(&self.config_path)?;
        schema["note"] = json!("Model, provider, key and MCP changes apply at once. Other settings are read when Starlings starts.");
        Ok(schema)
    }

    /// Read the file again and apply what can change while running: the
    /// provider, its key and models, and the MCP servers.
    pub(super) async fn reload_config(&self) -> Result<(), String> {
        let mut config = Config::try_load_from(&self.config_path).map_err(text)?;
        crate::credentials::hydrate(&mut config);
        crate::providers::register_providers(&self.kernel, &config);
        crate::providers::register_auxiliary_model(&self.kernel, &config);
        if config.mcp != self.config().mcp && self.kernel.configure_mcp(config.mcp.clone()).is_ok()
        {
            self.kernel.connect_mcp_servers().await;
        }
        *self.config.lock().expect("config lock") = config;
        Ok(())
    }

    async fn config_set(&self, args: &Value) -> Result<Value, String> {
        let key: String = arg(args, "key")?;
        let literal = opt(args, "toml")?;
        let value = args.get("value").cloned().unwrap_or(Value::Null);
        settings::set(&self.config_path, &key, &value, literal.as_deref())?;
        self.reload_config().await?;
        Ok(json!({ "key": key, "saved": true }))
    }

    async fn config_unset(&self, args: &Value) -> Result<Value, String> {
        let key: String = arg(args, "key")?;
        let removed = settings::unset(&self.config_path, &key)?;
        self.reload_config().await?;
        Ok(json!({ "key": key, "removed": removed }))
    }

    async fn config_save_raw(&self, args: &Value) -> Result<Value, String> {
        settings::save_raw(&self.config_path, &arg::<String>(args, "text")?)?;
        self.reload_config().await?;
        Ok(json!({ "saved": true }))
    }

    // ----- provider keys -------------------------------------------------

    fn keys(&self) -> Value {
        let config = self.config();
        let providers: Vec<Value> = crate::providers::KNOWN_PROVIDERS
            .iter()
            .filter(|known| !known.key_env.is_empty())
            .map(|known| {
                let variable = crate::providers::key_variable(known);
                let stored = crate::credentials::load(known.id).map(|(_, location)| location);
                let in_file = std::fs::read_to_string(&self.config_path)
                    .ok()
                    .and_then(|text| text.parse::<toml::Table>().ok())
                    .and_then(|table| table.get("api_keys")?.get(known.id).cloned())
                    .is_some();
                let source = match (&stored, variable, in_file) {
                    (Some(location), _, _) => Some(location.to_string()),
                    (None, Some(variable), _) => Some(format!("environment variable {variable}")),
                    (None, None, true) => Some("the configuration file".to_string()),
                    (None, None, false) => None,
                };
                json!({
                    "id": known.id,
                    "name": known.name,
                    "listed": known.listed,
                    "variables": known.key_env,
                    "optional": known.key_optional,
                    "has_key": source.is_some(),
                    "source": source,
                    "stored": stored.is_some(),
                    "current": known.id == config.llm_provider,
                })
            })
            .collect();
        json!({ "store": crate::credentials::store_name(), "providers": providers })
    }

    async fn key_set(&self, args: &Value) -> Result<Value, String> {
        let provider: String = arg(args, "provider")?;
        let key = zeroize::Zeroizing::new(arg::<String>(args, "key")?);
        if crate::providers::known_provider(&provider).is_none() {
            return Err(format!("'{provider}' is not a provider"));
        }
        if key.contains(['\n', '\r']) {
            return Err("the key is one line".into());
        }
        let location = crate::credentials::store(&provider, &key)?;
        self.reload_config().await?;
        Ok(json!({ "provider": provider, "stored": location.to_string() }))
    }

    async fn key_remove(&self, args: &Value) -> Result<Value, String> {
        let provider: String = arg(args, "provider")?;
        let removed = crate::credentials::remove(&provider)?;
        self.reload_config().await?;
        Ok(json!({ "provider": provider, "removed": removed }))
    }

    // ----- conversations -------------------------------------------------

    fn meta_path(&self) -> PathBuf {
        self.config().data_dir.join("sessions_meta.json")
    }

    /// What people set on conversations, by conversation id.
    pub(super) fn session_meta(&self) -> BTreeMap<String, SessionMeta> {
        std::fs::read_to_string(self.meta_path())
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn update_meta(
        &self,
        thread: AgentId,
        change: impl FnOnce(&mut SessionMeta),
    ) -> Result<(), String> {
        let mut all = self.session_meta();
        let entry = all.entry(thread.to_string()).or_default();
        change(entry);
        if *entry == SessionMeta::default() {
            all.remove(&thread.to_string());
        }
        let path = self.meta_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(text)?;
        }
        let text = serde_json::to_string_pretty(&all).map_err(text)?;
        kernel::config::write_owner_only_atomic(&path, text.as_bytes())
            .map_err(|error| format!("{}: {error}", path.display()))
    }

    fn session_mark(&self, command: &str, args: &Value) -> Result<Value, String> {
        let thread = thread_arg(args)?;
        match command {
            "session_rename" => {
                let title = opt(args, "title")?.map(|title| {
                    title
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                        .chars()
                        .take(200)
                        .collect()
                });
                self.update_meta(thread, |meta| meta.title = title)?;
            }
            "session_pin" => {
                let pinned: bool = arg(args, "pinned")?;
                self.update_meta(thread, |meta| meta.pinned = pinned)?;
            }
            _ => {
                let archived: bool = arg(args, "archived")?;
                self.update_meta(thread, |meta| meta.archived = archived)?;
            }
        }
        Ok(json!({ "thread": thread.to_string() }))
    }

    /// The conversation ids stored for `thread`, newest first.
    fn conversations_of(&self, thread: AgentId) -> Vec<String> {
        let agent = thread.to_string();
        self.kernel
            .context_manager
            .list_conversations()
            .into_iter()
            .filter(|(_, owner, _)| *owner == agent)
            .map(|(conversation, _, _)| conversation)
            .collect()
    }

    async fn session_delete(&self, args: &Value) -> Result<Value, String> {
        let thread = thread_arg(args)?;
        let conversations = self.conversations_of(thread);
        for conversation in &conversations {
            self.kernel
                .context_manager
                .delete_conversation(conversation)
                .map_err(text)?;
        }
        self.chats.lock().await.remove(&thread);
        self.update_meta(thread, |meta| *meta = SessionMeta::default())?;
        Ok(json!({ "thread": thread.to_string(), "deleted": conversations.len() }))
    }

    async fn session_title(&self, thread: AgentId) -> String {
        if let Some(title) = self
            .session_meta()
            .get(&thread.to_string())
            .and_then(|meta| meta.title.clone())
        {
            return title;
        }
        let threads = self.hub.threads().await.unwrap_or_default();
        crate::commands::sessions(&self.kernel, &threads, thread)
            .into_iter()
            .find(|session| session.thread == thread)
            .map(|session| session.title)
            .unwrap_or_else(|| "conversation".into())
    }

    async fn session_export(&self, args: &Value) -> Result<Value, String> {
        let thread = thread_arg(args)?;
        let format = opt(args, "format")?.unwrap_or_else(|| "markdown".into());
        let conversation = self
            .conversations_of(thread)
            .into_iter()
            .next()
            .ok_or("that conversation has no messages yet")?;
        let title = self.session_title(thread).await;
        let stem: String = title
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect::<String>()
            .split('-')
            .filter(|part| !part.is_empty())
            .take(8)
            .collect::<Vec<_>>()
            .join("-");
        let stem = if stem.is_empty() {
            thread.to_string()
        } else {
            stem
        };
        let store = &self.kernel.context_manager;
        match format.as_str() {
            "json" => {
                let mut export: Value =
                    serde_json::from_str(&store.export_conversation(&conversation).map_err(text)?)
                        .map_err(text)?;
                export["title"] = json!(title);
                Ok(json!({
                    "filename": format!("{stem}.json"),
                    "mime": "application/json",
                    "content": serde_json::to_string_pretty(&export).map_err(text)?,
                }))
            }
            "markdown" | "md" => {
                let mut out = format!("# {title}\n");
                for message in store.load_conversation(&conversation).map_err(text)? {
                    if message.content.trim().is_empty()
                        || !matches!(message.role.as_str(), "user" | "assistant")
                    {
                        continue;
                    }
                    let who = if message.role == "user" {
                        "You"
                    } else {
                        "Starlings"
                    };
                    out.push_str(&format!("\n## {who}\n\n{}\n", message.content.trim()));
                }
                Ok(
                    json!({ "filename": format!("{stem}.md"), "mime": "text/markdown", "content": out }),
                )
            }
            other => Err(format!("unknown format '{other}': markdown or json")),
        }
    }

    /// A conversation exported as JSON becomes a new conversation that
    /// continues from its messages.
    async fn session_import(&self, args: &Value) -> Result<Value, String> {
        let document: Value = serde_json::from_str(&arg::<String>(args, "json")?)
            .map_err(|error| format!("that is not an exported conversation: {error}"))?;
        let messages: Vec<kernel::connector::StandardMessage> =
            serde_json::from_value(document.get("messages").cloned().unwrap_or(Value::Null))
                .map_err(|error| format!("that is not an exported conversation: {error}"))?;
        if messages.is_empty() {
            return Err("the export has no messages".into());
        }
        let config = self.config();
        let thread = new_conversation(
            &self.kernel,
            &self.hub,
            &config,
            &config.llm_provider,
            self.workspace(),
        )
        .await?;
        // The conversation record the new agent's first turn loads.
        let conversation = uuid::Uuid::new_v4().to_string();
        self.kernel
            .context_manager
            .save_conversation(&conversation, thread, &messages)
            .map_err(text)?;
        if let Some(title) = document.get("title").and_then(Value::as_str) {
            let title = format!("{title} (imported)");
            self.update_meta(thread, |meta| meta.title = Some(title))?;
        }
        Ok(json!({ "thread": thread.to_string(), "messages": messages.len() }))
    }

    async fn session_search(&self, args: &Value) -> Result<Value, String> {
        let query: String = arg(args, "query")?;
        let fts: String = query
            .split_whitespace()
            .map(|word| format!("\"{}\"", word.replace('"', "")))
            .collect::<Vec<_>>()
            .join(" ");
        if fts.is_empty() {
            return Ok(json!([]));
        }
        let owners: HashMap<String, (String, String)> = self
            .kernel
            .context_manager
            .list_conversations()
            .into_iter()
            .map(|(conversation, agent, updated)| (conversation, (agent, updated)))
            .collect();
        let threads = self.hub.threads().await.unwrap_or_default();
        let titles: HashMap<String, String> =
            crate::commands::sessions(&self.kernel, &threads, AgentId::nil())
                .into_iter()
                .map(|session| (session.thread.to_string(), session.title))
                .collect();
        let meta = self.session_meta();
        let mut seen = std::collections::HashSet::new();
        let hits: Vec<Value> = self
            .kernel
            .context_manager
            .search_conversations(&fts)
            .into_iter()
            .filter_map(|(conversation, excerpt)| {
                let (agent, updated) = owners.get(&conversation)?.clone();
                if agent.parse::<AgentId>().ok()?.is_nil() || !seen.insert(agent.clone()) {
                    return None;
                }
                let title = meta
                    .get(&agent)
                    .and_then(|meta| meta.title.clone())
                    .or_else(|| titles.get(&agent).cloned())
                    .unwrap_or_else(|| excerpt.replace("**", ""));
                Some(json!({
                    "thread": agent,
                    "title": title,
                    "excerpt": excerpt,
                    "when": crate::commands::when(&updated),
                }))
            })
            .collect();
        Ok(json!(hits))
    }

    /// The conversation a page works on: the one named, else the most
    /// recent, else a new one.
    async fn default_thread(&self, args: &Value) -> Result<AgentId, String> {
        if let Some(thread) = opt(args, "thread")? {
            return thread
                .parse()
                .map_err(|_| "argument `thread` is not a conversation id".to_string());
        }
        let threads = self.hub.threads().await.unwrap_or_default();
        if let Some(session) =
            crate::commands::sessions(&self.kernel, &threads, AgentId::nil()).first()
        {
            return Ok(session.thread);
        }
        let config = self.config();
        new_conversation(
            &self.kernel,
            &self.hub,
            &config,
            &config.llm_provider,
            self.workspace(),
        )
        .await
    }

    // ----- scheduled jobs ------------------------------------------------

    async fn job_add(&self, args: &Value) -> Result<Value, String> {
        let command = JobCommand::Add {
            schedule: arg(args, "schedule")?,
            prompt: arg(args, "prompt")?,
            deliver: opt(args, "deliver")?,
        };
        Ok(json!(
            gateway::jobs::apply(&self.kernel, command, None).await?
        ))
    }

    fn job(&self, id: &str) -> Result<kernel::context::ScheduledJob, String> {
        self.kernel
            .context_manager
            .scheduled_job(id)
            .map_err(text)?
            .ok_or_else(|| format!("no job '{id}'"))
    }

    fn job_show(&self, args: &Value) -> Result<Value, String> {
        Ok(json!(self.job(&arg::<String>(args, "id")?)?))
    }

    /// Change a job's schedule, prompt or delivery, keeping its id and
    /// history.
    fn job_edit(&self, args: &Value) -> Result<Value, String> {
        let old = self.job(&arg::<String>(args, "id")?)?;
        let schedule = opt(args, "schedule")?.unwrap_or_else(|| old.schedule.clone());
        let prompt = opt(args, "prompt")?.unwrap_or_else(|| old.prompt.clone());
        let deliver = match args.get("deliver") {
            None => old.deliver.clone(),
            Some(_) => opt(args, "deliver")?,
        };
        let mut new = kernel::timers::new_job(
            &old.tenant_id,
            &schedule,
            &prompt,
            deliver,
            &old.created_by,
            chrono::Utc::now(),
        )?;
        new.id = old.id.clone();
        new.paused = old.paused;
        new.created_at = old.created_at.clone();
        new.last_run_at = old.last_run_at.clone();
        new.last_status = old.last_status.clone();
        new.last_output = old.last_output.clone();
        new.run_count = old.run_count;
        new.agent_id = old.agent_id.clone();
        if schedule == old.schedule {
            new.spec = old.spec.clone();
            new.next_run_at = old.next_run_at.clone();
        }
        let store = &self.kernel.context_manager;
        store.delete_scheduled_job(&old.id).map_err(text)?;
        if let Err(error) = store.insert_scheduled_job(&new) {
            let _ = store.insert_scheduled_job(&old);
            return Err(error.to_string());
        }
        Ok(json!(new))
    }

    /// Run a job now. A running gateway runs it and delivers the result;
    /// otherwise it runs here and the result stays in the job's record.
    async fn job_run(&self, args: &Value) -> Result<Value, String> {
        let id: String = arg(args, "id")?;
        let job = self.job(&id)?;
        let spool = self.config().data_dir.join("gateway").join("spool");
        if let Some(result) = gateway::jobs::through_spool(
            &spool,
            &JobCommand::RunNow { id: id.clone() },
            Duration::from_millis(1500),
        )
        .await
        {
            return result.map(|text| json!({ "started": true, "by": "gateway", "text": text }));
        }
        let now = chrono::Utc::now();
        let store = &self.kernel.context_manager;
        let claimed = store
            .claim_scheduled_run_now(
                &id,
                &now.to_rfc3339(),
                &(now - chrono::Duration::hours(6)).to_rfc3339(),
            )
            .map_err(text)?;
        if !claimed {
            return Err(format!("job '{id}' is already running"));
        }
        let thread = match job
            .agent_id
            .as_deref()
            .and_then(|agent| agent.parse::<AgentId>().ok())
        {
            Some(agent) if self.kernel.get_agent_status(agent).is_ok() => agent,
            _ => {
                let config = self.config();
                let agent =
                    new_conversation(&self.kernel, &self.hub, &config, &config.llm_provider, None)
                        .await?;
                store.set_scheduled_job_agent(&id, agent).map_err(text)?;
                agent
            }
        };
        let (kernel, hub) = (Arc::clone(&self.kernel), self.hub.clone());
        let run_id = id.clone();
        tokio::spawn(async move {
            let (status, output) =
                match gateway::jobs::run_headless(&hub, thread, &job.prompt).await {
                    Ok((true, text)) => ("ok", text),
                    Ok((false, text)) => ("failed", text),
                    Err(error) => ("failed", error),
                };
            let _ = kernel
                .context_manager
                .finish_scheduled_run(&run_id, status, &output);
        });
        Ok(
            json!({ "started": true, "by": "this process", "thread": thread.to_string(),
            "text": format!("Job {id} started. Its result is kept in the job's record.") }),
        )
    }

    // ----- logs ----------------------------------------------------------

    fn log_files(&self) -> Vec<PathBuf> {
        let data = self.config().data_dir;
        let mut files = Vec::new();
        for dir in [data.clone(), data.join("logs"), data.join("gateway")] {
            for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_file() && path.extension().is_some_and(|extension| extension == "log") {
                    files.push(path);
                }
            }
        }
        files.sort();
        files
    }

    fn logs(&self, args: &Value) -> Result<Value, String> {
        let files = self.log_files();
        let names: Vec<Value> = files
            .iter()
            .map(|path| {
                let metadata = std::fs::metadata(path).ok();
                json!({
                    "name": path.file_name().map(|name| name.to_string_lossy().into_owned()),
                    "path": path.display().to_string(),
                    "size": metadata.as_ref().map(std::fs::Metadata::len),
                    "modified": metadata.as_ref().and_then(modified),
                })
            })
            .collect();
        let wanted = opt(args, "file")?;
        let chosen = match &wanted {
            Some(name) => files.iter().find(|path| {
                path.file_name()
                    .is_some_and(|file| file.to_string_lossy() == *name)
            }),
            // The rotating `[logging] file` first.
            None => files
                .iter()
                .find(|path| **path == crate::report_cmd::log_file(&self.config().data_dir))
                .or(files.first()),
        };
        let Some(path) = chosen else {
            return match wanted {
                Some(name) => Err(format!("there is no log file '{name}'")),
                None => Ok(json!({ "files": names, "file": null, "lines": [],
                    "note": "No log files yet. With [logging] file = true (the default) the server and the terminal clients write logs/starlings.log." })),
            };
        };
        let limit = arg::<Option<usize>>(args, "lines")?
            .unwrap_or(300)
            .clamp(1, 5000);
        let filter = opt(args, "filter")?.map(|filter| filter.to_lowercase());
        let level = opt(args, "level")?.map(|level| level.to_uppercase());
        let text = tail(path, MAX_LOG_TAIL)?;
        let levels: &[&str] = match level.as_deref() {
            Some("ERROR") => &["ERROR"],
            Some("WARN") => &["ERROR", "WARN"],
            Some("INFO") => &["ERROR", "WARN", "INFO"],
            _ => &[],
        };
        let mut lines: Vec<&str> = text
            .lines()
            .filter(|line| {
                filter
                    .as_ref()
                    .is_none_or(|filter| line.to_lowercase().contains(filter))
            })
            .filter(|line| levels.is_empty() || levels.iter().any(|level| line.contains(level)))
            .collect();
        let skip = lines.len().saturating_sub(limit);
        lines.drain(..skip);
        Ok(json!({
            "files": names,
            "file": path.file_name().map(|name| name.to_string_lossy().into_owned()),
            "lines": lines,
        }))
    }

    // ----- channels ------------------------------------------------------

    fn gateway_file(&self) -> PathBuf {
        self.config_path.with_file_name("gateway.toml")
    }

    fn gateway_state(&self) -> PathBuf {
        gateway::state::path(&self.config().data_dir)
    }

    async fn channels(&self) -> Result<Value, String> {
        let path = self.gateway_file();
        let settings = GatewayConfig::load(&path)?;
        let state = gateway::state::State::load(&self.gateway_state()).unwrap_or_default();
        let enabled = settings.enabled();
        let all = serde_json::to_value(&settings).map_err(text)?;
        let platforms: Vec<Value> = gateway::config::PLATFORMS
            .iter()
            .map(|platform| {
                let secrets: Vec<Value> = gateway::config::secret_names(platform)
                    .iter()
                    .map(|name| json!({ "name": name, "stored": crate::credentials::load(name).is_some() }))
                    .collect();
                json!({
                    "name": platform,
                    "configured": all.get(*platform).is_some_and(|value| !value.is_null()),
                    "enabled": enabled.contains(platform),
                    "settings": all.get(*platform).cloned().unwrap_or(Value::Null),
                    "secrets": secrets,
                    "owner": state.owners.get(*platform),
                    "pairing": state.code_pending(platform, chrono::Utc::now()),
                    "chats": state.threads.keys().filter(|key| key.starts_with(&format!("{platform}:"))).count(),
                })
            })
            .collect();
        let spool = self.config().data_dir.join("gateway").join("spool");
        let running =
            gateway::jobs::through_spool(&spool, &JobCommand::List, Duration::from_millis(1200))
                .await
                .is_some();
        Ok(json!({
            "path": path.display().to_string(),
            "running": running,
            "edit_interval_ms": settings.edit_interval_ms,
            "permission_profile": settings.permission_profile,
            "platforms": platforms,
            "note": "Platforms connect while `starlings gateway` runs; restart it after a change.",
        }))
    }

    /// Write one platform's table of `gateway.toml` (or a top-level
    /// setting), and store the secrets given. The file is kept only when it
    /// still loads.
    fn channel_save(&self, args: &Value) -> Result<Value, String> {
        let path = self.gateway_file();
        let mut all = serde_json::to_value(GatewayConfig::load(&path)?).map_err(text)?;
        let root = all
            .as_object_mut()
            .ok_or("gateway settings are not a table")?;
        if let Some(platform) = opt(args, "platform")? {
            if !gateway::config::PLATFORMS.contains(&platform.as_str()) {
                return Err(format!(
                    "unknown platform '{platform}': {}",
                    gateway::config::PLATFORMS.join(", ")
                ));
            }
            match args.get("settings") {
                Some(Value::Null) => {
                    root.remove(&platform);
                }
                Some(settings) => {
                    let mut settings = settings.clone();
                    strip_nulls(&mut settings);
                    root.insert(platform.clone(), settings);
                }
                None => {}
            }
            if let Some(secrets) = args.get("secrets").and_then(Value::as_object) {
                let names = gateway::config::secret_names(&platform);
                for (name, value) in secrets {
                    let value = value.as_str().unwrap_or_default().trim();
                    if !names.contains(&name.as_str()) {
                        return Err(format!("'{name}' is not a secret of {platform}"));
                    }
                    if !value.is_empty() {
                        crate::credentials::store(name, value)?;
                    }
                }
            }
        }
        for key in ["edit_interval_ms", "permission_profile"] {
            match args.get(key) {
                Some(Value::Null) => {
                    root.remove(key);
                }
                Some(value) => {
                    root.insert(key.into(), value.clone());
                }
                None => {}
            }
        }
        strip_nulls(&mut all);
        let settings: GatewayConfig =
            serde_json::from_value(all).map_err(|error| format!("not saved: {error}"))?;
        settings.save(&path)?;
        Ok(json!({ "saved": true, "path": path.display().to_string() }))
    }

    fn platform(args: &Value) -> Result<String, String> {
        let platform: String = arg(args, "platform")?;
        if gateway::config::PLATFORMS.contains(&platform.as_str()) {
            Ok(platform)
        } else {
            Err(format!("unknown platform '{platform}'"))
        }
    }

    fn channel_pair(&self, args: &Value) -> Result<Value, String> {
        let platform = Self::platform(args)?;
        let code = gateway::state::State::update(&self.gateway_state(), |state| {
            state.issue_code(&platform, chrono::Utc::now())
        })?;
        Ok(json!({
            "platform": platform,
            "code": code,
            "text": format!("Send this to the bot on {platform} within an hour, from the account that will own it: /pair {code}"),
        }))
    }

    fn channel_unpair(&self, args: &Value) -> Result<Value, String> {
        let platform = Self::platform(args)?;
        let removed = gateway::state::State::update(&self.gateway_state(), |state| {
            state.owners.remove(&platform).is_some()
        })?;
        Ok(json!({ "platform": platform, "removed": removed }))
    }

    // ----- extensions ----------------------------------------------------

    /// What extends this installation: signed packages, command tools from
    /// `tools.toml`, operator hooks and MCP servers.
    async fn extensions(&self) -> Result<Value, String> {
        let config = self.config();
        let (packages, packages_error) =
            match self.control.lock().await.list_installed_packages().await {
                Ok(packages) => (json!(packages), None),
                Err(error) => (json!([]), Some(error.to_string())),
            };
        let tools_file = self.config_path.with_file_name("tools.toml");
        let custom_tools: Vec<Value> = std::fs::read_to_string(&tools_file)
            .ok()
            .and_then(|text| text.parse::<toml::Table>().ok())
            .and_then(|table| {
                table
                    .get("tools")
                    .and_then(|tools| tools.as_array().cloned())
            })
            .unwrap_or_default()
            .into_iter()
            .map(|tool| {
                json!({
                    "name": tool.get("name").and_then(|name| name.as_str()),
                    "description": tool.get("description").and_then(|text| text.as_str()),
                    "command": tool.get("command").and_then(|text| text.as_str()),
                })
            })
            .collect();
        Ok(json!({
            "packages": packages,
            "packages_error": packages_error,
            "custom_tools": custom_tools,
            "custom_tools_path": tools_file.display().to_string(),
            "hooks": config.hooks,
            "allow_workspace_hooks": config.allow_workspace_hooks,
            "mcp": self.kernel.mcp().status().await,
        }))
    }

    async fn package(&self, command: &str, args: &Value) -> Result<Value, String> {
        let name: String = arg(args, "name")?;
        let mut control = self.control.lock().await;
        match command {
            "package_install" => control
                .install_package(
                    name,
                    opt(args, "requirement")?.unwrap_or_else(|| "*".into()),
                )
                .await
                .map(|package| json!(package)),
            "package_rollback" => control
                .rollback_package(name)
                .await
                .map(|package| json!(package)),
            _ => control
                .remove_package(name)
                .await
                .map(|()| json!({ "removed": true })),
        }
        .map_err(text)
    }

    async fn mcp_remove(&self, args: &Value) -> Result<Value, String> {
        let name: String = arg(args, "name")?;
        let mut file = crate::mcp::ConfigFile::open(&self.config_path)?;
        if !file.remove(&name)? {
            return Err(format!("no MCP server is called '{name}'"));
        }
        file.save()?;
        self.reload_config().await?;
        Ok(json!({ "removed": name }))
    }

    // ----- files ---------------------------------------------------------

    fn file_roots(&self) -> Vec<(String, PathBuf)> {
        let config = self.config();
        let mut roots = vec![
            (
                "workspace".to_string(),
                self.workspace()
                    .or_else(|| std::env::current_dir().ok())
                    .unwrap_or_else(|| PathBuf::from(".")),
            ),
            ("data".to_string(), config.data_dir.clone()),
        ];
        if let Some(parent) = self.config_path.parent() {
            roots.push(("configuration".to_string(), parent.to_path_buf()));
        }
        for extra in settings::dashboard(&self.config_path).file_roots {
            roots.push((extra.display().to_string(), extra));
        }
        roots
    }

    /// `path` under the root named `root`, refusing anything that leaves it
    /// (also through a link).
    fn resolve(&self, args: &Value, must_exist: bool) -> Result<(PathBuf, PathBuf), String> {
        let name = opt(args, "root")?.unwrap_or_else(|| "workspace".into());
        let root = self
            .file_roots()
            .into_iter()
            .find(|(root, _)| *root == name)
            .map(|(_, path)| path)
            .ok_or_else(|| format!("there is no file root '{name}'"))?;
        let root = root
            .canonicalize()
            .map_err(|error| format!("{}: {error}", root.display()))?;
        let relative = opt(args, "path")?.unwrap_or_default();
        let relative = Path::new(relative.trim_start_matches(['/', '\\']));
        if relative
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
        {
            return Err("the path leaves its root".into());
        }
        let joined = root.join(relative);
        // A write (`must_exist` false: upload, create, edit, new folder)
        // never goes through a link as the last part: a dangling one would
        // be followed out of the root.
        if !must_exist
            && std::fs::symlink_metadata(&joined).is_ok_and(|meta| meta.file_type().is_symlink())
        {
            return Err("the path is a link; open its target instead".into());
        }
        let checked = if joined.exists() {
            joined.canonicalize().map_err(text)?
        } else if must_exist {
            return Err(format!("{} does not exist", relative.display()));
        } else {
            let parent = joined.parent().ok_or("the path has no parent")?;
            let parent = parent
                .canonicalize()
                .map_err(|_| format!("{} does not exist", parent.display()))?;
            parent.join(joined.file_name().ok_or("the path has no name")?)
        };
        if !checked.starts_with(&root) {
            return Err("the path leaves its root".into());
        }
        Ok((root, checked))
    }

    fn writable(&self) -> Result<(), String> {
        if settings::dashboard(&self.config_path).files_writable {
            Ok(())
        } else {
            Err("the files page is read-only ([dashboard] files_writable = false)".into())
        }
    }

    fn files(&self, args: &Value) -> Result<Value, String> {
        let (root, dir) = self.resolve(args, true)?;
        let mut entries: Vec<(bool, String, Value)> = std::fs::read_dir(&dir)
            .map_err(|error| format!("{}: {error}", dir.display()))?
            .flatten()
            .filter_map(|entry| {
                let metadata = entry.metadata().ok()?;
                let name = entry.file_name().to_string_lossy().into_owned();
                Some((
                    !metadata.is_dir(),
                    name.clone(),
                    json!({
                        "name": name,
                        "dir": metadata.is_dir(),
                        "size": metadata.len(),
                        "modified": modified(&metadata),
                    }),
                ))
            })
            .collect();
        entries.sort_by(|left, right| {
            (left.0, left.1.to_lowercase()).cmp(&(right.0, right.1.to_lowercase()))
        });
        Ok(json!({
            "root": root.display().to_string(),
            "path": dir.strip_prefix(&root).map(|path| path.to_string_lossy().replace('\\', "/")).unwrap_or_default(),
            "writable": settings::dashboard(&self.config_path).files_writable,
            "entries": entries.into_iter().map(|entry| entry.2).collect::<Vec<_>>(),
        }))
    }

    fn file_read(&self, args: &Value) -> Result<Value, String> {
        let (_, path) = self.resolve(args, true)?;
        let metadata = std::fs::metadata(&path).map_err(text)?;
        if metadata.is_dir() {
            return Err("that is a directory".into());
        }
        if metadata.len() > MAX_FILE_READ {
            return Err(format!(
                "the file is {} bytes; the page opens files up to {MAX_FILE_READ}",
                metadata.len()
            ));
        }
        let bytes = std::fs::read(&path).map_err(text)?;
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned());
        Ok(match String::from_utf8(bytes) {
            Ok(text) => {
                json!({ "name": name, "size": metadata.len(), "text": text, "modified": modified(&metadata) })
            }
            Err(error) => {
                json!({ "name": name, "size": metadata.len(), "base64": base64(error.as_bytes()), "modified": modified(&metadata) })
            }
        })
    }

    fn file_write(&self, args: &Value) -> Result<Value, String> {
        self.writable()?;
        let (_, path) = self.resolve(args, false)?;
        if path.is_dir() {
            return Err("that is a directory".into());
        }
        let bytes = match opt(args, "base64")? {
            Some(encoded) => unbase64(&encoded)?,
            None => arg::<String>(args, "text")?.into_bytes(),
        };
        write_no_follow(&path, &bytes).map_err(|error| format!("{}: {error}", path.display()))?;
        Ok(json!({ "written": bytes.len() }))
    }

    fn file_mkdir(&self, args: &Value) -> Result<Value, String> {
        self.writable()?;
        let (_, path) = self.resolve(args, false)?;
        std::fs::create_dir(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        Ok(json!({ "created": true }))
    }

    fn file_delete(&self, args: &Value) -> Result<Value, String> {
        self.writable()?;
        let (root, path) = self.resolve(args, true)?;
        if path == root {
            return Err("a root cannot be deleted".into());
        }
        if path.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        }
        .map_err(|error| format!("{}: {error}", path.display()))?;
        Ok(json!({ "deleted": true }))
    }

    // ----- models, usage, system ------------------------------------------

    async fn models(&self) -> Result<Value, String> {
        let config = self.config();
        let listing = crate::models::list_models(&config).await;
        Ok(json!({
            "provider": config.llm_provider,
            "model": crate::commands::configured_model(&config),
            "listing": listing.as_ref().ok(),
            "error": listing.as_ref().err(),
            "fallback": config.fallback,
            "task_models": config.models,
        }))
    }

    /// Make `model` (and `provider`, when given) the default for new
    /// conversations, as `/model … --save` does.
    async fn model_set(&self, args: &Value) -> Result<Value, String> {
        let model: String = arg(args, "model")?;
        if model.trim().is_empty() {
            return Err("no model given".into());
        }
        if let Some(provider) = opt(args, "provider")? {
            if crate::providers::known_provider(&provider).is_none() {
                return Err(format!("'{provider}' is not a provider"));
            }
            settings::set(&self.config_path, "llm_provider", &json!(provider), None)?;
        }
        settings::set(
            &self.config_path,
            "default_model",
            &json!(model.trim()),
            None,
        )?;
        self.reload_config().await?;
        self.chats.lock().await.clear();
        let config = self.config();
        Ok(
            json!({ "provider": config.llm_provider, "model": crate::commands::configured_model(&config) }),
        )
    }

    /// Usage per day and model over the last `days` (30 by default), with
    /// list-price estimates where no price is configured.
    fn insights(&self, args: &Value) -> Result<Value, String> {
        let days = arg::<Option<i64>>(args, "days")?
            .unwrap_or(30)
            .clamp(1, 3650);
        let since = (chrono::Utc::now() - chrono::Duration::days(days - 1))
            .format("%Y-%m-%d")
            .to_string();
        let rows = self.kernel.context_manager.daily_usage(&since);
        let mut by_day: BTreeMap<String, (u64, u64, u64, f64, bool)> = BTreeMap::new();
        let mut models: BTreeMap<(String, String), (u64, u64, f64)> = BTreeMap::new();
        for row in &rows {
            let total = kernel::context::ModelUsageTotal {
                provider: row.provider.clone(),
                model: row.model.clone(),
                turns: row.turns,
                tokens: row.tokens,
                input_tokens: row.input_tokens,
                output_tokens: row.output_tokens,
                cached_tokens: row.cached_tokens,
                cost_usd: row.cost_usd,
            };
            let (cost, estimated) =
                crate::pricing::cost(std::slice::from_ref(&total)).unwrap_or((0.0, false));
            let day = by_day.entry(row.day.clone()).or_default();
            day.0 += row.tokens;
            day.1 += row.turns;
            day.2 += row.tool_calls;
            day.3 += cost;
            day.4 |= estimated;
            let model = models
                .entry((row.provider.clone(), row.model.clone()))
                .or_default();
            model.0 += row.tokens;
            model.1 += row.turns;
            model.2 += cost;
        }
        Ok(json!({
            "days": days,
            "since": since,
            "by_day": by_day.iter().map(|(day, (tokens, turns, tools, cost, estimated))| json!({
                "day": day, "tokens": tokens, "turns": turns, "tool_calls": tools,
                "cost_usd": cost, "cost_estimated": estimated,
            })).collect::<Vec<_>>(),
            "by_model": models.iter().map(|((provider, model), (tokens, turns, cost))| json!({
                "provider": provider, "model": model, "tokens": tokens, "turns": turns, "cost_usd": cost,
            })).collect::<Vec<_>>(),
            "tokens": rows.iter().map(|row| row.tokens).sum::<u64>(),
            "turns": rows.iter().map(|row| row.turns).sum::<u64>(),
            "tool_calls": rows.iter().map(|row| row.tool_calls).sum::<u64>(),
            "active_days": by_day.len(),
        }))
    }

    /// `[api_server]`: the HTTP API's settings, without its key.
    fn api_server(&self) -> Result<Value, String> {
        let api = crate::api_server::ApiSettings::load(&self.config_path)?;
        Ok(json!({
            "enabled": api.enabled,
            "bind": api.bind,
            "key_env": api.key_env,
            "key_set": api.key.is_some() || std::env::var_os(&api.key_env).is_some(),
            "allow_remote": api.allow_remote,
            "cors_origins": api.cors_origins,
            "model_name": api.model_name,
            "honor_model": api.honor_model,
            "session_reuse": api.session_reuse,
            "permission_profile": api.permission_profile,
            "command": "starlings serve",
        }))
    }

    fn backup_root(&self) -> PathBuf {
        let config = self.config();
        config
            .backup
            .root
            .clone()
            .unwrap_or_else(|| config.data_dir.join("backups"))
    }

    /// The backups in the backup directory, newest first.
    fn backups(&self) -> Result<Value, String> {
        let root = self.backup_root();
        let mut backups: Vec<(String, Value)> = std::fs::read_dir(&root)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let metadata = entry.metadata().ok()?;
                let size = if metadata.is_dir() {
                    std::fs::read_dir(entry.path())
                        .into_iter()
                        .flatten()
                        .flatten()
                        .filter_map(|file| file.metadata().ok())
                        .map(|file| file.len())
                        .sum()
                } else {
                    metadata.len()
                };
                let when = modified(&metadata).unwrap_or_default();
                Some((
                    when.clone(),
                    json!({
                        "name": entry.file_name().to_string_lossy(),
                        "size": size,
                        "modified": when,
                    }),
                ))
            })
            .collect();
        backups.sort_by(|left, right| right.0.cmp(&left.0));
        Ok(json!({
            "root": root.display().to_string(),
            "schedule": self.config().backup.enabled,
            "backups": backups.into_iter().map(|(_, backup)| backup).collect::<Vec<_>>(),
        }))
    }

    /// A consistent copy of the database, now.
    fn backup_now(&self) -> Result<Value, String> {
        let root = self.backup_root();
        std::fs::create_dir_all(&root).map_err(|error| format!("{}: {error}", root.display()))?;
        let name = format!("manual-{}", chrono::Utc::now().format("%Y%m%d-%H%M%S"));
        self.kernel
            .context_manager
            .create_backup(&root, &name)
            .map_err(|error| format!("the database was not backed up: {error}"))?;
        Ok(json!({ "name": name, "path": root.join(&name).display().to_string() }))
    }

    /// A skills-hub command (`search`, `browse`, `install`, …) as `/skills` runs it.
    async fn skill_hub(&self, args: &Value) -> Result<Value, String> {
        let line: String = arg(args, "line")?;
        let words: Vec<&str> = line.split_whitespace().collect();
        let data_dir = self.config().data_dir.clone();
        crate::skill_hub::chat_command(&self.kernel, &data_dir, &words)
            .await
            .map(Value::String)
            .ok_or_else(|| crate::skill_hub::HUB_USAGE.to_string())
    }

    fn system(&self) -> Value {
        let config = self.config();
        json!({
        "version": env!("CARGO_PKG_VERSION"),
        "surface": self.surface.name(),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "profile": kernel::config::active_profile(),
        "config_path": self.config_path.display().to_string(),
        "data_dir": config.data_dir.display().to_string(),
        "provider": config.llm_provider,
        "model": crate::commands::configured_model(&config),
        "permission_profile": config.permission_profile,
        "ui_embedded": super::web::ui_embedded(),
        "executable": std::env::current_exe().ok().map(|path| path.display().to_string()),
        "update_command": "starlings update",
        "security_mode": config.security_mode_with_source().0.as_str(),
        "security_mode_source": config.security_mode_with_source().1.label(),
        "approvals_mode": config.approvals.mode().to_string(),
                })
    }
}

fn strip_nulls(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.retain(|_, child| !child.is_null());
            map.values_mut().for_each(strip_nulls);
        }
        Value::Array(items) => items.iter_mut().for_each(strip_nulls),
        _ => {}
    }
}

/// The last `limit` bytes of `path`, from a line start.
fn tail(path: &Path, limit: u64) -> Result<String, String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file =
        std::fs::File::open(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let size = file.metadata().map_err(text)?.len();
    let start = size.saturating_sub(limit);
    file.seek(SeekFrom::Start(start)).map_err(text)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(text)?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(match (start, text.find('\n')) {
        (0, _) | (_, None) => text.into_owned(),
        (_, Some(at)) => text[at + 1..].to_string(),
    })
}

// ----- profiles ----------------------------------------------------------

/// Write `bytes` to `path` (in a canonical directory) without following a
/// link at its name: a new file beside it, then renamed over it, so a link
/// put there after the check is replaced, never written through.
fn write_no_follow(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let parent = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    let name = path.file_name().ok_or(std::io::ErrorKind::InvalidInput)?;
    let temporary = parent.join(format!(
        ".{}.{}.tmp",
        name.to_string_lossy(),
        uuid::Uuid::new_v4().simple()
    ));
    let permissions = std::fs::symlink_metadata(path)
        .ok()
        .filter(|meta| meta.is_file())
        .map(|meta| meta.permissions());
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            if let Some(permissions) = permissions {
                file.set_permissions(permissions)?;
            }
            file.sync_all()
        })
        .and_then(|()| std::fs::rename(&temporary, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

fn profiles() -> Value {
    use kernel::config::{
        active_profile, profile_config_dir, profile_data_dir, profile_names, DEFAULT_PROFILE,
    };
    let active = active_profile();
    let list: Vec<Value> = std::iter::once(DEFAULT_PROFILE.to_string())
        .chain(profile_names())
        .map(|name| {
            let config = profile_config_dir(&name).join("config.toml");
            let (provider, model) = Config::try_load_from(&config)
                .ok()
                .filter(|_| config.is_file())
                .map(|config| {
                    (
                        Some(config.llm_provider.clone()),
                        Some(crate::commands::configured_model(&config)),
                    )
                })
                .unwrap_or((None, None));
            json!({
                "name": name,
                "active": name == active,
                "config_dir": profile_config_dir(&name).display().to_string(),
                "data_dir": profile_data_dir(&name).display().to_string(),
                "configured": config.is_file(),
                "provider": provider,
                "model": model,
            })
        })
        .collect();
    json!({
        "active": active,
        "profiles": list,
        "note": "This window keeps the profile it started with. A profile chosen here is used the next time Starlings starts; `starlings --profile NAME` uses one once.",
    })
}

fn profile_name(args: &Value) -> Result<String, String> {
    let name: String = arg(args, "name")?;
    kernel::config::validate_profile_name(&name)?;
    Ok(name)
}

fn profile_create(args: &Value) -> Result<Value, String> {
    use kernel::config::{profile_config_dir, profile_data_dir, DEFAULT_PROFILE};
    let name = profile_name(args)?;
    let directory = profile_config_dir(&name);
    if name == DEFAULT_PROFILE || directory.exists() {
        return Err(format!("a profile named '{name}' already exists"));
    }
    std::fs::create_dir_all(&directory)
        .and_then(|()| std::fs::create_dir_all(profile_data_dir(&name)))
        .map_err(|error| format!("cannot create {}: {error}", directory.display()))?;
    let mut document = toml_edit::DocumentMut::new();
    if arg::<Option<bool>>(args, "clone")?.unwrap_or(false) {
        if let Ok(text) = std::fs::read_to_string(kernel::config::config_file_path()) {
            document = text.parse().map_err(|error| format!("{error}"))?;
            document.remove("data_dir");
            document.remove("api_keys");
        }
    }
    // What the profile builder chose.
    for key in ["llm_provider", "default_model", "permission_profile"] {
        if let Some(value) = opt(args, key)? {
            document[key] = toml_edit::value(value);
        }
    }
    if let Some(prompt) = opt(args, "system_prompt")? {
        document["agent"]["system_prompt"] = toml_edit::value(prompt);
    }
    if !document.is_empty() {
        let target = directory.join("config.toml");
        let text = document.to_string();
        // A partial file is completed with the defaults every file needs.
        let text = if Config::from_toml(&text).is_ok() {
            text
        } else {
            let defaults = Config::default();
            let mut full: toml_edit::DocumentMut =
                text.parse().map_err(|error| format!("{error}"))?;
            if full.get("llm_provider").is_none() {
                full["llm_provider"] = toml_edit::value(defaults.llm_provider);
            }
            if full.get("default_model").is_none() {
                full["default_model"] = toml_edit::value(defaults.default_model);
            }
            full["data_dir"] =
                toml_edit::value(profile_data_dir(&name).to_string_lossy().into_owned());
            if full.get("api_keys").is_none() {
                full["api_keys"] = toml_edit::table();
            }
            full.to_string()
        };
        Config::from_toml(&text)
            .map_err(|error| format!("the profile's configuration does not load: {error}"))?;
        kernel::config::write_owner_only_atomic(&target, text.as_bytes())
            .map_err(|error| format!("cannot write {}: {error}", target.display()))?;
    }
    Ok(json!({ "created": name, "config_dir": directory.display().to_string() }))
}

fn profile_use(args: &Value) -> Result<Value, String> {
    use kernel::config::{active_profile_file, profile_config_dir, DEFAULT_PROFILE};
    let name = profile_name(args)?;
    let file = active_profile_file();
    if name == DEFAULT_PROFILE {
        match std::fs::remove_file(&file) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(error.to_string())
            }
            _ => {}
        }
    } else if !profile_config_dir(&name).is_dir() {
        return Err(format!("there is no profile '{name}'"));
    } else {
        file.parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&file, format!("{name}\n")))
            .map_err(text)?;
    }
    Ok(json!({ "active": name }))
}

fn profile_delete(args: &Value) -> Result<Value, String> {
    use kernel::config::{active_profile, profile_config_dir, profile_data_dir, DEFAULT_PROFILE};
    let name = profile_name(args)?;
    if name == DEFAULT_PROFILE {
        return Err("the default profile cannot be deleted".into());
    }
    if active_profile() == name {
        return Err(format!(
            "'{name}' is in use; switch to another profile first"
        ));
    }
    if arg::<Option<String>>(args, "confirm")?.as_deref() != Some(name.as_str()) {
        return Err("type the profile's name to confirm".into());
    }
    let directory = profile_config_dir(&name);
    if !directory.is_dir() {
        return Err(format!("there is no profile '{name}'"));
    }
    for path in [directory, profile_data_dir(&name)] {
        match std::fs::remove_dir_all(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("cannot remove {}: {error}", path.display()))
            }
            _ => {}
        }
    }
    Ok(json!({ "deleted": name }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trips_every_length() {
        for length in 0..40usize {
            let bytes: Vec<u8> = (0..length as u8).map(|n| n.wrapping_mul(37)).collect();
            assert_eq!(unbase64(&base64(&bytes)).unwrap(), bytes);
        }
        assert_eq!(base64(b"hi"), "aGk=");
        assert!(unbase64("a*b").is_err());
    }

    #[test]
    fn a_tail_starts_at_a_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.log");
        std::fs::write(&path, "first line\nsecond line\nthird\n").unwrap();
        assert_eq!(tail(&path, 14).unwrap(), "third\n");
        assert_eq!(
            tail(&path, 1000).unwrap(),
            "first line\nsecond line\nthird\n"
        );
    }
}
