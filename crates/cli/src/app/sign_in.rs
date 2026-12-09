//! Provider sign-in from the setup dialog and the keys page: the
//! sign-ins `starlings login` offers, run with the page showing the address
//! to open or the device code.

use serde_json::{json, Value};
use tokio::sync::mpsc;

use super::{arg, App, Events, Surface};
use crate::auth::{self, oauth};

/// Sends what the person must do to the page that asked; the desktop app
/// also opens the address in the browser, as `starlings login` does.
struct PagePrompt {
    events: mpsc::UnboundedSender<Value>,
    open_browser: bool,
}

impl oauth::Prompt for PagePrompt {
    fn open(&mut self, url: &str) {
        let opened = self.open_browser && auth::open_in_browser(url);
        let _ = self
            .events
            .send(json!({ "sign_in": "open", "url": url, "opened": opened }));
    }

    fn device(&mut self, url: &str, code: &str) {
        let opened = self.open_browser && auth::open_in_browser(url);
        let _ = self
            .events
            .send(json!({ "sign_in": "device", "url": url, "code": code, "opened": opened }));
    }
}

impl App {
    /// The sign-ins, optionally only those of `provider`, with whether each
    /// may be used and whether it is signed in.
    pub(super) fn sign_ins(&self, args: &Value) -> Result<Value, String> {
        let provider = arg::<Option<String>>(args, "provider")?;
        let config = self.config();
        Ok(json!(auth::entries(&config)?
            .into_iter()
            .filter(|entry| provider
                .as_ref()
                .is_none_or(|provider| *provider == entry.provider))
            .map(|entry| json!({
                "name": entry.name,
                "title": entry.title,
                "provider": entry.provider,
                "flow": entry.flow,
                "device": !entry.device_url.is_empty(),
                "refused": auth::refusal(&config, &entry),
                "signed_in": auth::load_tokens(&entry.name).is_some(),
            }))
            .collect::<Vec<_>>()))
    }

    /// Sign in with `name` (`device` for the device flow). Events carry the
    /// address to open or the code to type; the result is what to tell the
    /// person.
    pub(super) async fn sign_in(&self, args: &Value, events: Events<'_>) -> Result<Value, String> {
        let name: String = arg(args, "name")?;
        let device = arg::<Option<bool>>(args, "device")?.unwrap_or(false);
        let config = self.config();
        let entry = auth::entry(&config, &name)?;
        let flow = if device {
            oauth::Flow::Device
        } else {
            entry.flow
        };
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let mut prompt = PagePrompt {
            events: sender,
            open_browser: self.surface == Surface::Desktop,
        };
        let signing_in = auth::sign_in(&config, &entry, flow, &mut prompt);
        tokio::pin!(signing_in);
        let result = loop {
            tokio::select! {
                result = &mut signing_in => break result,
                Some(event) = receiver.recv() => events(event),
            }
        };
        while let Ok(event) = receiver.try_recv() {
            events(event);
        }
        let message = result?;
        self.reload_config().await?;
        Ok(json!({ "message": message }))
    }
}
