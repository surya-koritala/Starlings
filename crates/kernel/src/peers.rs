//! Peer gateways: other Starlings gateways (or any A2A agent) this user can
//! send messages to. Linux analogue: `/etc/hosts`, names for neighbours on
//! the network. The registry is `peers.toml` beside the configuration file
//! (owner-only); `starlings peer add|list|remove|send` manages it and an
//! agent tool may send through [`send`].
//!
//! A message is an A2A `message/send` JSON-RPC call to the peer's endpoint
//! (`<url>/platforms/a2a/` for a Starlings gateway) with the peer's bearer
//! token. See `docs/PEERS.md`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// One peer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Peer {
    /// Name used on the command line and by tools.
    pub name: String,
    /// The peer gateway's address, or its A2A endpoint.
    pub url: String,
    /// Environment variable holding the bearer token.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_env: Option<String>,
    /// The bearer token itself (the file is owner-only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    /// What the peer is for, one line.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
}

impl Peer {
    /// The A2A JSON-RPC endpoint: `url` when it names one, else
    /// `<url>/platforms/a2a/`.
    pub fn endpoint(&self) -> String {
        let url = self.url.trim_end_matches('/');
        if url.contains("/platforms/a2a") || url.ends_with("/a2a") {
            format!("{url}/")
        } else {
            format!("{url}/platforms/a2a/")
        }
    }

    /// The agent card's address.
    pub fn card_url(&self) -> String {
        let url = self.url.trim_end_matches('/');
        let base = url.split("/platforms/a2a").next().unwrap_or(url);
        format!("{base}/.well-known/agent-card.json")
    }

    /// The bearer token: `token_env`, else `token`.
    pub fn bearer(&self) -> Option<String> {
        self.token_env
            .as_deref()
            .and_then(|name| std::env::var(name).ok())
            .or_else(|| self.token.clone())
            .map(|token| token.trim().to_string())
            .filter(|token| !token.is_empty())
    }

    fn validate(&self) -> Result<(), String> {
        let name_ok = !self.name.is_empty()
            && self.name.len() <= 64
            && self
                .name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if !name_ok {
            return Err(format!(
                "peer name '{}' must be 1-64 letters, digits, '-' or '_'",
                self.name
            ));
        }
        let url = reqwest::Url::parse(&self.url)
            .map_err(|error| format!("peer '{}' url: {error}", self.name))?;
        if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
            return Err(format!(
                "peer '{}' url must be http(s)://host...",
                self.name
            ));
        }
        Ok(())
    }
}

/// `peers.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PeerRegistry {
    #[serde(rename = "peer", skip_serializing_if = "Vec::is_empty")]
    pub peers: Vec<Peer>,
}

/// Where the registry lives: beside the configuration file.
pub fn registry_path() -> PathBuf {
    crate::config::config_file_path()
        .parent()
        .map_or_else(|| PathBuf::from("peers.toml"), |dir| dir.join("peers.toml"))
}

impl PeerRegistry {
    /// Read `path`; a missing file is an empty registry.
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default())
            }
            Err(error) => return Err(format!("{}: {error}", path.display())),
        };
        let registry: Self =
            toml::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
        for peer in &registry.peers {
            peer.validate()?;
        }
        Ok(registry)
    }

    /// Write `path`, owner-only.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = toml::to_string(self).map_err(|error| error.to_string())?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        crate::config::write_owner_only_atomic(path, text.as_bytes())
            .map_err(|error| format!("{}: {error}", path.display()))
    }

    /// The peer called `name`.
    pub fn get(&self, name: &str) -> Option<&Peer> {
        self.peers.iter().find(|peer| peer.name == name)
    }

    /// Add `peer`, replacing one of the same name. Returns whether it
    /// replaced one.
    pub fn add(&mut self, peer: Peer) -> Result<bool, String> {
        peer.validate()?;
        let replaced = self.remove(&peer.name);
        self.peers.push(peer);
        self.peers.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(replaced)
    }

    /// Remove the peer called `name`; whether there was one.
    pub fn remove(&mut self, name: &str) -> bool {
        let before = self.peers.len();
        self.peers.retain(|peer| peer.name != name);
        self.peers.len() != before
    }
}

/// What a peer answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerReply {
    /// The answer's text.
    pub text: String,
    /// The conversation to continue with a later message.
    pub context_id: Option<String>,
    /// The task's final state, when the peer reported one.
    pub state: Option<String>,
}

/// Send `text` to `peer` and wait for its answer, for at most `timeout`
/// (`None`: as long as it takes). `context_id` continues a conversation.
pub async fn send(
    peer: &Peer,
    text: &str,
    context_id: Option<&str>,
    timeout: Option<Duration>,
) -> Result<PeerReply, String> {
    let mut message = json!({
        "role": "user",
        "messageId": format!("msg-{}", uuid::Uuid::new_v4().simple()),
        "parts": [{"kind": "text", "text": text}],
    });
    if let Some(context) = context_id {
        message["contextId"] = context.into();
    }
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "message/send",
        "params": {"message": message},
    });
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .build()
        .map_err(|error| error.to_string())?;
    let mut request = client.post(peer.endpoint()).json(&body);
    if let Some(token) = peer.bearer() {
        request = request.bearer_auth(token);
    }
    if let Some(timeout) = timeout {
        request = request.timeout(timeout);
    }
    let response = request
        .send()
        .await
        .map_err(|error| format!("peer '{}' could not be reached: {error}", peer.name))?;
    let status = response.status();
    let reply: Value = response.json().await.map_err(|error| {
        format!(
            "peer '{}' answered {status} without JSON: {error}",
            peer.name
        )
    })?;
    if let Some(error) = reply.get("error") {
        return Err(format!(
            "peer '{}' refused the message: {}",
            peer.name,
            error["message"].as_str().unwrap_or("unknown error")
        ));
    }
    if !status.is_success() {
        return Err(format!("peer '{}' answered {status}", peer.name));
    }
    Ok(reply_from(&reply["result"]))
}

/// Read an A2A result (a task, wrapped or not, or a message).
pub fn reply_from(result: &Value) -> PeerReply {
    let task = result.get("task").unwrap_or(result);
    let texts = |parts: &Value| -> Vec<String> {
        parts
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|part| part["text"].as_str().map(str::to_string))
            .collect()
    };
    let mut text: Vec<String> = task["artifacts"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|artifact| texts(&artifact["parts"]))
        .collect();
    if text.is_empty() {
        text = texts(&task["status"]["message"]["parts"]);
    }
    if text.is_empty() {
        text = texts(&task["parts"]);
    }
    PeerReply {
        text: text.join("\n"),
        context_id: task["contextId"].as_str().map(str::to_string),
        state: task["status"]["state"].as_str().map(str::to_string),
    }
}

/// The peer's agent card, to check it answers (at most `timeout`).
pub async fn card(peer: &Peer, timeout: Duration) -> Result<Value, String> {
    reqwest::Client::new()
        .get(peer.card_url())
        .timeout(timeout)
        .send()
        .await
        .map_err(|error| error.to_string())?
        .error_for_status()
        .map_err(|error| error.to_string())?
        .json()
        .await
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer(url: &str) -> Peer {
        Peer {
            name: "lab".into(),
            url: url.into(),
            token: Some("t".into()),
            ..Default::default()
        }
    }

    #[test]
    fn the_registry_adds_replaces_removes_and_round_trips() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("peers.toml");
        let mut registry = PeerRegistry::load(&path).unwrap();
        assert!(!registry.add(peer("https://lab.example:7790")).unwrap());
        assert!(registry.add(peer("https://lab.example:7791")).unwrap());
        assert!(registry
            .add(Peer {
                name: "bad name".into(),
                ..peer("https://x")
            })
            .is_err());
        assert!(registry.add(peer("ftp://x")).is_err());
        registry.save(&path).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let loaded = PeerRegistry::load(&path).unwrap();
        assert_eq!(loaded, registry);
        assert_eq!(
            loaded.get("lab").unwrap().endpoint(),
            "https://lab.example:7791/platforms/a2a/"
        );
        let mut loaded = loaded;
        assert!(loaded.remove("lab"));
        assert!(!loaded.remove("lab"));
    }

    #[test]
    fn endpoints_and_cards_are_derived_from_the_url() {
        let direct = peer("http://h:1/platforms/a2a");
        assert_eq!(direct.endpoint(), "http://h:1/platforms/a2a/");
        assert_eq!(direct.card_url(), "http://h:1/.well-known/agent-card.json");
    }

    #[test]
    fn replies_are_read_from_tasks_and_messages() {
        let task = json!({"task": {"contextId": "c1", "status": {"state": "TASK_STATE_COMPLETED"},
            "artifacts": [{"parts": [{"kind": "text", "text": "done"}]}]}});
        let reply = reply_from(&task);
        assert_eq!(reply.text, "done");
        assert_eq!(reply.context_id.as_deref(), Some("c1"));
        assert_eq!(reply.state.as_deref(), Some("TASK_STATE_COMPLETED"));
        let message = json!({"kind": "message", "parts": [{"kind": "text", "text": "hi"}]});
        assert_eq!(reply_from(&message).text, "hi");
    }

    #[tokio::test]
    async fn a_message_is_sent_as_a2a_with_the_token() {
        use wiremock::matchers::{body_partial_json, header, method, path};
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(method("POST"))
            .and(path("/platforms/a2a/"))
            .and(header("authorization", "Bearer t"))
            .and(body_partial_json(json!({"method": "message/send",
                "params": {"message": {"contextId": "c1",
                    "parts": [{"kind": "text", "text": "ping"}]}}})))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(json!({
                "jsonrpc": "2.0", "id": 1,
                "result": {"task": {"contextId": "c1", "status": {"state": "TASK_STATE_COMPLETED"},
                    "artifacts": [{"parts": [{"kind": "text", "text": "pong"}]}]}}})))
            .mount(&server)
            .await;
        let reply = send(&peer(&server.uri()), "ping", Some("c1"), None)
            .await
            .unwrap();
        assert_eq!(reply.text, "pong");
        let error = send(
            &Peer {
                token: Some("wrong".into()),
                ..peer(&server.uri())
            },
            "ping",
            Some("c1"),
            Some(Duration::from_secs(5)),
        )
        .await
        .unwrap_err();
        assert!(error.contains("lab"), "{error}");
    }
}
