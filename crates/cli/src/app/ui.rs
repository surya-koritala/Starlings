//! The window side of the `desktop_ui` tools: the backend's
//! [`kernel::drivers::console::ClientUi`].
//!
//! While a window runs a turn (`start_turn`) it is attached to that
//! conversation. A tool call becomes a `ui_action` item on the turn's item
//! stream, `{item: "ui_action", id, tool, arguments}`; the window acts and
//! answers with the `ui_answer` command, `{id, result}` or `{id, error}`.
//! A window that ends its turn before answering fails the call.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

use kernel::drivers::console::ClientUi;
use kernel::AgentId;
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot};

use super::App;

type Answer = Result<Value, String>;

struct Window {
    serial: u64,
    items: mpsc::UnboundedSender<Value>,
}

struct Pending {
    serial: u64,
    answer: oneshot::Sender<Answer>,
}

/// The backend's client windows, one per conversation running a turn.
#[derive(Default)]
pub struct UiBridge {
    serials: AtomicU64,
    windows: Mutex<HashMap<AgentId, Window>>,
    pending: Mutex<HashMap<String, Pending>>,
    app: std::sync::OnceLock<Weak<App>>,
}

/// A window's hold on a conversation; dropping it detaches the window and
/// fails what it has not answered.
pub struct Attached {
    bridge: Arc<UiBridge>,
    thread: AgentId,
    serial: u64,
}

impl Drop for Attached {
    fn drop(&mut self) {
        let mut windows = self.bridge.windows.lock().expect("windows lock");
        if windows
            .get(&self.thread)
            .is_some_and(|window| window.serial == self.serial)
        {
            windows.remove(&self.thread);
        }
        drop(windows);
        // Dropping the senders fails the waiting calls.
        self.bridge
            .pending
            .lock()
            .expect("pending lock")
            .retain(|_, pending| pending.serial != self.serial);
    }
}

impl UiBridge {
    pub(super) fn set_app(&self, app: &Arc<App>) {
        let _ = self.app.set(Arc::downgrade(app));
    }

    /// Attach a window to `thread`; its `ui_action` items arrive on the
    /// receiver. A later window of the same conversation takes over.
    pub fn attach(self: &Arc<Self>, thread: AgentId) -> (Attached, mpsc::UnboundedReceiver<Value>) {
        let serial = self.serials.fetch_add(1, Ordering::Relaxed);
        let (items, receiver) = mpsc::unbounded_channel();
        self.windows
            .lock()
            .expect("windows lock")
            .insert(thread, Window { serial, items });
        let attached = Attached {
            bridge: Arc::clone(self),
            thread,
            serial,
        };
        (attached, receiver)
    }

    /// A window's answer to request `id`. False when nothing waits for it.
    pub fn answer(&self, id: &str, answer: Answer) -> bool {
        let pending = self.pending.lock().expect("pending lock").remove(id);
        pending.is_some_and(|pending| pending.answer.send(answer).is_ok())
    }

    async fn ask(&self, agent: AgentId, tool: &str, arguments: Value) -> Answer {
        let id = uuid::Uuid::new_v4().to_string();
        let (answer, receiver) = oneshot::channel();
        {
            let windows = self.windows.lock().expect("windows lock");
            let window = windows
                .get(&agent)
                .ok_or("no window is showing this conversation")?;
            self.pending.lock().expect("pending lock").insert(
                id.clone(),
                Pending {
                    serial: window.serial,
                    answer,
                },
            );
            let item = json!({"item": "ui_action", "id": id, "tool": tool, "arguments": arguments});
            if window.items.send(item).is_err() {
                self.pending.lock().expect("pending lock").remove(&id);
                return Err("the window closed".into());
            }
        }
        receiver
            .await
            .map_err(|_| "the window closed before it answered".to_string())?
    }
}

#[async_trait::async_trait]
impl ClientUi for UiBridge {
    fn attached(&self, agent: AgentId) -> bool {
        self.windows
            .lock()
            .expect("windows lock")
            .contains_key(&agent)
    }

    async fn request(&self, agent: AgentId, tool: &str, arguments: Value) -> Answer {
        if tool != "desktop_project" {
            return self.ask(agent, tool, arguments).await;
        }
        let app = self
            .app
            .get()
            .and_then(Weak::upgrade)
            .ok_or("the app is shutting down")?;
        match app.project(agent, &arguments).await? {
            Project::Done(result) => Ok(result),
            Project::Window(arguments) => self.ask(agent, tool, arguments).await,
        }
    }
}

/// What `desktop_project` leaves to the window.
pub(super) enum Project {
    /// Answered by the backend.
    Done(Value),
    /// The window acts on these arguments when the turn ends.
    Window(Value),
}

impl App {
    /// `desktop_project`: list answers here; open sets the folder of new
    /// conversations; open and switch are carried out by the window.
    pub(super) async fn project(
        &self,
        thread: AgentId,
        arguments: &Value,
    ) -> Result<Project, String> {
        let action = arguments["action"].as_str().unwrap_or_default();
        match action {
            "list" => Ok(Project::Done(json!({
                "project": self.workspace().map(|path| path.display().to_string()),
                "conversations": self.sessions(json!({"current": thread.to_string()})).await?,
            }))),
            "open" => {
                let path = arguments["path"].as_str().unwrap_or_default().trim();
                let folder =
                    std::fs::canonicalize(path).map_err(|error| format!("{path}: {error}"))?;
                if !folder.is_dir() {
                    return Err(format!("{} is not a folder", folder.display()));
                }
                *self.workspace.lock().expect("workspace lock") = Some(folder.clone());
                Ok(Project::Window(
                    json!({"action": "open", "path": folder.display().to_string()}),
                ))
            }
            "switch" => {
                let wanted = arguments["conversation"]
                    .as_str()
                    .unwrap_or_default()
                    .trim();
                let sessions = self
                    .sessions(json!({"current": thread.to_string()}))
                    .await?;
                let lower = wanted.to_lowercase();
                let found = sessions
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|session| {
                        session["thread"] == wanted
                            || session["title"]
                                .as_str()
                                .is_some_and(|title| title.to_lowercase().contains(&lower))
                    })
                    .ok_or_else(|| format!("no conversation matches '{wanted}'"))?;
                Ok(Project::Window(json!({
                    "action": "switch",
                    "thread": found["thread"],
                    "title": found["title"],
                })))
            }
            other => Err(format!("unknown action `{other}`")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_request_reaches_the_attached_window_and_waits_for_its_answer() {
        let bridge = Arc::new(UiBridge::default());
        let thread = AgentId::new_v4();
        assert!(!bridge.attached(thread));
        let (attached, mut items) = bridge.attach(thread);
        assert!(bridge.attached(thread) && !bridge.attached(AgentId::new_v4()));
        let asking = {
            let bridge = Arc::clone(&bridge);
            tokio::spawn(async move {
                bridge
                    .request(thread, "focus_pane", json!({"pane": "terminal"}))
                    .await
            })
        };
        let item = items.recv().await.unwrap();
        assert_eq!(item["item"], "ui_action");
        assert_eq!(item["tool"], "focus_pane");
        assert_eq!(item["arguments"], json!({"pane": "terminal"}));
        let id = item["id"].as_str().unwrap();
        assert!(bridge.answer(id, Ok(json!({"focused": "terminal"}))));
        assert!(!bridge.answer(id, Ok(json!(null))), "answered once");
        assert_eq!(
            asking.await.unwrap().unwrap(),
            json!({"focused": "terminal"})
        );
        drop(attached);
        assert!(!bridge.attached(thread));
        let error = bridge
            .request(thread, "show_tip", json!({"text": "hi"}))
            .await
            .unwrap_err();
        assert!(error.contains("no window"), "{error}");
    }

    #[tokio::test]
    async fn a_window_that_detaches_fails_what_it_did_not_answer() {
        let bridge = Arc::new(UiBridge::default());
        let thread = AgentId::new_v4();
        let (attached, mut items) = bridge.attach(thread);
        let asking = {
            let bridge = Arc::clone(&bridge);
            tokio::spawn(async move { bridge.request(thread, "read_terminal", json!({})).await })
        };
        items.recv().await.unwrap();
        // A second window of the conversation takes over; the first one
        // leaving does not detach it, but its own request fails.
        let (_second, _items) = bridge.attach(thread);
        drop(attached);
        assert!(bridge.attached(thread));
        let error = asking.await.unwrap().unwrap_err();
        assert!(error.contains("before it answered"), "{error}");
    }
}
