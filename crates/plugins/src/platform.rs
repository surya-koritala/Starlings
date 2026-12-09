//! A chat platform served by a plugin: the gateway's [`Platform`] over the
//! `starlings/platform/*` methods. The gateway keeps pairing, the
//! allow-list, sessions and approvals; the plugin only moves messages.

use std::sync::Arc;
use std::time::Duration;

use gateway::platform::{Attachment, Button, Inbound, Platform, Sent};
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::host::PluginChannel;
use crate::manifest::{PlatformSpec, PluginManifest};

/// How long one poll may wait for messages.
const POLL_WAIT: Duration = Duration::from_secs(25);

/// The gateway name of plugin `plugin`'s platform.
pub fn platform_name(plugin: &str) -> String {
    format!("{}{plugin}", crate::PLUGIN_PREFIX)
}

/// The platforms of `manifests` (those with a `[platform]` table), each
/// over the channel `channel` opens. One whose plugin is named like a
/// built-in platform, or whose name `taken` (the platforms already
/// registered) or an earlier plugin already uses, is refused and reported.
pub fn plugin_platforms<'a>(
    manifests: impl IntoIterator<Item = &'a PluginManifest>,
    taken: &[&str],
    channel: impl Fn(&str) -> Result<Arc<dyn PluginChannel>, String>,
) -> (Vec<PluginPlatform>, Vec<String>) {
    let mut names: Vec<String> = taken.iter().map(|name| name.to_string()).collect();
    let (mut platforms, mut problems) = (Vec::new(), Vec::new());
    for manifest in manifests
        .into_iter()
        .filter(|manifest| manifest.platform.is_some())
    {
        let name = platform_name(&manifest.name);
        if gateway::config::PLATFORMS.contains(&manifest.name.as_str()) || names.contains(&name) {
            problems.push(format!(
                "plugin '{}': its platform name collides with a built-in or registered platform; not started",
                manifest.name
            ));
            continue;
        }
        match channel(&manifest.name).and_then(|channel| PluginPlatform::new(manifest, channel)) {
            Ok(platform) => {
                names.push(name);
                platforms.push(platform);
            }
            Err(error) => problems.push(format!("plugin '{}': {error}", manifest.name)),
        }
    }
    (platforms, problems)
}

/// The platform of one plugin.
pub struct PluginPlatform {
    name: &'static str,
    spec: PlatformSpec,
    channel: Arc<dyn PluginChannel>,
    /// Pause between polls that returned nothing.
    idle: Duration,
}

impl PluginPlatform {
    /// The platform of `manifest` (which must have a `[platform]` table).
    /// Its name is `plugin:<plugin name>`: the gateway keys owners,
    /// allow-lists, pairing and user identities by platform name, so a
    /// plugin can never share them with a built-in platform.
    pub fn new(manifest: &PluginManifest, channel: Arc<dyn PluginChannel>) -> Result<Self, String> {
        let spec = manifest
            .platform
            .clone()
            .ok_or_else(|| format!("plugin '{}' is not a chat platform", manifest.name))?;
        Ok(Self {
            // A platform lives as long as the process; the gateway's trait
            // wants a static name.
            name: Box::leak(platform_name(&manifest.name).into_boxed_str()),
            spec,
            channel,
            idle: Duration::from_millis(500),
        })
    }

    /// Poll again this soon after an empty poll (tests shorten it).
    pub fn with_idle(mut self, idle: Duration) -> Self {
        self.idle = idle;
        self
    }
}

fn buttons_json(buttons: &[Button]) -> Value {
    buttons
        .iter()
        .map(|button| json!({"label": button.label, "data": button.data}))
        .collect()
}

fn inbound(event: &Value) -> Option<Inbound> {
    let field = |key: &str| event.get(key).and_then(Value::as_str).map(str::to_string);
    let (chat, user) = (field("chat")?, field("user")?);
    match event.get("type").and_then(Value::as_str) {
        Some("button") => Some(Inbound::Button {
            chat,
            user,
            data: field("data")?,
        }),
        Some("message") | None => Some(Inbound::Message {
            chat,
            user,
            text: field("text").unwrap_or_default(),
            attachments: Vec::<Attachment>::new(),
        }),
        Some(_) => None,
    }
}

#[async_trait::async_trait]
impl Platform for PluginPlatform {
    fn name(&self) -> &'static str {
        self.name
    }

    fn edits(&self) -> bool {
        self.spec.edits
    }

    fn buttons(&self) -> bool {
        self.spec.buttons
    }

    fn max_len(&self) -> usize {
        self.spec.max_len.max(1)
    }

    async fn receive(&self, sender: mpsc::Sender<Inbound>) -> Result<(), String> {
        loop {
            let reply = self
                .channel
                .request(
                    "starlings/platform/poll",
                    json!({"timeout_ms": POLL_WAIT.as_millis() as u64}),
                    Some(POLL_WAIT + Duration::from_secs(10)),
                )
                .await?;
            let events: Vec<Inbound> = reply
                .get("events")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(inbound)
                .collect();
            if events.is_empty() {
                tokio::time::sleep(self.idle).await;
            }
            for event in events {
                if sender.send(event).await.is_err() {
                    return Ok(());
                }
            }
        }
    }

    async fn send(&self, chat: &str, text: &str, buttons: &[Button]) -> Result<Sent, String> {
        let reply = self
            .channel
            .request(
                "starlings/platform/send",
                json!({"chat": chat, "text": text, "buttons": buttons_json(buttons)}),
                None,
            )
            .await?;
        Ok(Sent(
            reply
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        ))
    }

    async fn edit(
        &self,
        chat: &str,
        sent: &Sent,
        text: &str,
        buttons: &[Button],
    ) -> Result<(), String> {
        self.channel
            .request(
                "starlings/platform/edit",
                json!({"chat": chat, "id": sent.0, "text": text, "buttons": buttons_json(buttons)}),
                None,
            )
            .await
            .map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::example::LocalChannel;

    #[tokio::test]
    async fn a_plugin_platform_sends_edits_and_delivers_what_arrives() {
        let manifest = PluginManifest::parse(
            "name = \"example-chat\"\nversion = \"1.0.0\"\n[run]\ncommand = \"starlings-plugin-example\"\n[platform]\nedits = true\nmax_len = 200\n",
        )
        .unwrap();
        let channel = Arc::new(LocalChannel::default());
        let platform = Arc::new(
            PluginPlatform::new(&manifest, channel.clone())
                .unwrap()
                .with_idle(Duration::from_millis(5)),
        );
        assert_eq!(platform.name(), "plugin:example-chat");
        assert!(platform.edits() && !platform.buttons());
        assert_eq!(platform.max_len(), 200);

        let sent = platform.send("room", "ping", &[]).await.unwrap();
        assert_eq!(sent, Sent("m1".into()));
        platform
            .edit("room", &sent, "ping (edited)", &[])
            .await
            .unwrap();
        assert_eq!(
            channel.0.lock().unwrap().sent,
            [("room".to_string(), "ping (edited)".to_string())]
        );
        assert!(platform
            .edit("room", &Sent("m9".into()), "x", &[])
            .await
            .is_err());

        let (sender, mut receiver) = mpsc::channel(4);
        let receiving = tokio::spawn({
            let platform = platform.clone();
            async move { platform.receive(sender).await }
        });
        let arrived = tokio::time::timeout(Duration::from_secs(5), receiver.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            arrived,
            Inbound::Message {
                chat: "room".into(),
                user: "example-user".into(),
                text: "pong".into(),
                attachments: Vec::new(),
            }
        );
        // Dropping the receiver ends the loop at the next delivery.
        drop(receiver);
        platform.send("room", "ping", &[]).await.unwrap();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), receiving)
                .await
                .unwrap()
                .unwrap(),
            Ok(())
        );
        assert_eq!(
            inbound(&json!({"type": "button", "chat": "c", "user": "u", "data": "approve:1"})),
            Some(Inbound::Button {
                chat: "c".into(),
                user: "u".into(),
                data: "approve:1".into()
            })
        );
        assert_eq!(
            inbound(&json!({"type": "typing", "chat": "c", "user": "u"})),
            None
        );
    }

    #[test]
    fn plugin_platforms_are_namespaced_and_collisions_refused() {
        let chat = |name: &str| {
            PluginManifest::parse(&format!(
                "name = \"{name}\"\nversion = \"1.0.0\"\n[run]\ncommand = \"x\"\n[platform]\n"
            ))
            .unwrap()
        };
        let tools = PluginManifest::parse(
            "name = \"tools-only\"\nversion = \"1.0.0\"\n[run]\ncommand = \"x\"\n",
        )
        .unwrap();
        let manifests = [
            chat("telegram"),
            chat("loopback"),
            chat("registered"),
            chat("loopback"),
            tools,
        ];
        let (platforms, problems) = plugin_platforms(
            &manifests,
            &["telegram", "slack", "plugin:registered"],
            |_| Ok(Arc::new(LocalChannel::default()) as Arc<dyn PluginChannel>),
        );
        let names: Vec<&str> = platforms.iter().map(|platform| platform.name()).collect();
        assert_eq!(names, ["plugin:loopback"]);
        assert_eq!(problems.len(), 3, "{problems:?}");
        assert!(problems.iter().all(|problem| problem.contains("collides")));
    }
}
