//! A context engine served by a plugin (`[context] engine =
//! "plugin:<name>"`): the kernel's [`ContextEngine`] over
//! `starlings/context/compact` and `starlings/context/assemble`.

use std::sync::Arc;

use kernel::connector::StandardMessage;
use kernel::context::{ContextEngine, CONTEXT_ENGINE_TIMEOUT};
use serde_json::{json, Value};

use crate::host::PluginChannel;
use crate::manifest::{ContextEngineSpec, PluginManifest};

/// The context engine of one plugin.
pub struct PluginContextEngine {
    name: String,
    spec: ContextEngineSpec,
    channel: Arc<dyn PluginChannel>,
}

impl PluginContextEngine {
    /// The engine of `manifest` (which must have a `[context_engine]` table).
    pub fn new(manifest: &PluginManifest, channel: Arc<dyn PluginChannel>) -> Result<Self, String> {
        let spec = manifest
            .context_engine
            .clone()
            .ok_or_else(|| format!("plugin '{}' is not a context engine", manifest.name))?;
        Ok(Self {
            name: manifest.name.clone(),
            spec,
            channel,
        })
    }
}

#[async_trait::async_trait]
impl ContextEngine for PluginContextEngine {
    fn name(&self) -> &str {
        &self.name
    }

    async fn compact(
        &self,
        conversation: &str,
        transcript: &str,
        focus: Option<&str>,
        max_tokens: u32,
    ) -> Result<Option<String>, String> {
        if !self.spec.compact {
            return Ok(None);
        }
        let reply = self
            .channel
            .request(
                "starlings/context/compact",
                json!({"conversation": conversation, "transcript": transcript, "focus": focus, "max_tokens": max_tokens}),
                Some(CONTEXT_ENGINE_TIMEOUT),
            )
            .await?;
        match reply.get("text") {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) => Ok(Some(text.clone())),
            Some(_) => Err("`text` must be a string or null".into()),
        }
    }

    async fn assemble(
        &self,
        conversation: &str,
        messages: &[StandardMessage],
    ) -> Result<Option<Vec<StandardMessage>>, String> {
        if !self.spec.assemble {
            return Ok(None);
        }
        let reply = self
            .channel
            .request(
                "starlings/context/assemble",
                json!({"conversation": conversation, "messages": messages}),
                Some(CONTEXT_ENGINE_TIMEOUT),
            )
            .await?;
        match reply.get("messages") {
            None | Some(Value::Null) => Ok(None),
            Some(messages) => serde_json::from_value(messages.clone())
                .map(Some)
                .map_err(|error| format!("`messages`: {error}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::example::LocalChannel;

    #[tokio::test]
    async fn the_engine_relays_compaction_and_assembly_to_the_program() {
        let manifest = PluginManifest::parse(
            "name = \"ctx\"\nversion = \"1.0.0\"\n[run]\ncommand = \"x\"\n[context_engine]\nassemble = true\n",
        )
        .unwrap();
        assert_eq!(
            manifest.kinds,
            [crate::PluginKind::Tools, crate::PluginKind::Context]
        );
        let engine =
            PluginContextEngine::new(&manifest, Arc::new(LocalChannel::default())).unwrap();
        let summary = engine
            .compact("c1", "user: alpha\nassistant: beta", Some("alpha"), 200)
            .await
            .unwrap()
            .unwrap();
        assert!(summary.contains("alpha"), "{summary}");
        let messages = vec![
            StandardMessage::system("root"),
            StandardMessage::user("hello"),
        ];
        let assembled = engine.assemble("c1", &messages).await.unwrap().unwrap();
        assert_eq!(assembled.len(), 3);
        assert_eq!(assembled[2].content, "[example context engine]");
        let off = PluginManifest::parse(
            "name = \"ctx\"\nversion = \"1.0.0\"\n[run]\ncommand = \"x\"\n[context_engine]\ncompact = false\n",
        )
        .unwrap();
        let engine = PluginContextEngine::new(&off, Arc::new(LocalChannel::default())).unwrap();
        assert_eq!(engine.compact("c", "t", None, 10).await.unwrap(), None);
        assert_eq!(engine.assemble("c", &messages).await.unwrap(), None);
    }
}
