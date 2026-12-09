//! Frames for the Chromium driver: the page's frame tree, the DevTools
//! sessions of out-of-process iframes, and node ids that name an element in
//! any of them.
//!
//! Same-process iframes are served by the page's own session (per-frame
//! accessibility trees, backend node ids that resolve in that session).
//! Out-of-process iframes (a cross-site frame under site isolation) live in
//! a renderer of their own and have their own DevTools session: a second,
//! raw protocol connection attaches to the page and auto-attaches its
//! iframe targets with flat sessions, so commands can be sent to them.
//!
//! A node id handed to the kernel is `session << 32 | backendNodeId`:
//! session `0` is the page's own session, `n` the `n`-th iframe session this
//! connection has seen.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_tungstenite::tungstenite::Message;
use futures::StreamExt;
use kernel::browser::{AxNode, PageFrame};
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

/// Most frames read per page.
pub(super) const MAX_FRAMES: usize = 32;
const SESSION_SHIFT: u32 = 32;
const BACKEND_MASK: i64 = (1 << SESSION_SHIFT) - 1;

/// Node id of backend node `backend` in session `session`.
pub(super) fn encode(session: usize, backend: i64) -> i64 {
    ((session as i64) << SESSION_SHIFT) | (backend & BACKEND_MASK)
}

/// Session index and backend node id of a node id.
pub(super) fn decode(node: i64) -> (usize, i64) {
    ((node >> SESSION_SHIFT) as usize, node & BACKEND_MASK)
}

/// One frame and the session that serves it (`None`: the page's own).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FrameInfo {
    pub frame: PageFrame,
    pub session: Option<String>,
}

/// Append the frames below `tree` (a `Page.getFrameTree` `frameTree`) to
/// `out`, parents first. `include_root` adds `tree`'s own frame too (the
/// root of an out-of-process iframe's session).
pub(super) fn flatten(
    tree: &Value,
    session: Option<&str>,
    include_root: bool,
    out: &mut Vec<FrameInfo>,
) {
    let mut stack = vec![(tree, include_root)];
    while let Some((node, include)) = stack.pop() {
        if out.len() >= MAX_FRAMES {
            return;
        }
        let frame = &node["frame"];
        if include {
            let text = |key: &str| frame[key].as_str().unwrap_or_default().to_string();
            out.push(FrameInfo {
                frame: PageFrame {
                    id: text("id"),
                    parent: frame["parentId"].as_str().map(str::to_string),
                    url: format!("{}{}", text("url"), text("urlFragment")),
                    name: text("name"),
                    reachable: true,
                },
                session: session.map(str::to_string),
            });
        }
        if let Some(children) = node["childFrames"].as_array() {
            for child in children.iter().rev() {
                stack.push((child, true));
            }
        }
    }
}

/// Merge the frames of the page's own session with those of the
/// out-of-process sessions (`(session, frameTree)`). An out-of-process frame
/// is served by its own session; a frame whose parent is the main frame gets
/// no parent; the result is ordered parents first.
pub(super) fn merge(main_tree: &Value, children: &[(String, Value)]) -> Vec<FrameInfo> {
    let main_id = main_tree["frame"]["id"].as_str().unwrap_or_default();
    let mut all = Vec::new();
    flatten(main_tree, None, false, &mut all);
    for (session, tree) in children {
        let mut own = Vec::new();
        flatten(tree, Some(session), true, &mut own);
        for info in own {
            match all.iter_mut().find(|known| known.frame.id == info.frame.id) {
                Some(known) => {
                    let parent = known.frame.parent.clone();
                    *known = info;
                    known.frame.parent = known.frame.parent.clone().or(parent);
                }
                None => all.push(info),
            }
        }
    }
    for info in &mut all {
        if info.frame.parent.as_deref() == Some(main_id) {
            info.frame.parent = None;
        }
    }
    // Parents before children, keeping document order otherwise.
    let mut ordered: Vec<FrameInfo> = Vec::new();
    let mut pending = all;
    while !pending.is_empty() && ordered.len() < MAX_FRAMES {
        let before = pending.len();
        let mut index = 0;
        while index < pending.len() {
            let ready = pending[index]
                .frame
                .parent
                .as_ref()
                .is_none_or(|parent| ordered.iter().any(|done| &done.frame.id == parent));
            if ready {
                ordered.push(pending.remove(index));
            } else {
                index += 1;
            }
        }
        if pending.len() == before {
            // A parent that is not listed: keep the rest under the main frame
            // reference they carry; the kernel refuses an unknown parent.
            ordered.append(&mut pending);
        }
    }
    ordered.truncate(MAX_FRAMES);
    ordered
}

/// Rewrite the nodes of one frame's accessibility tree for the merged tree:
/// ids prefixed with the frame id, the frame recorded, node ids encoded with
/// the session index, and the document root hung under `owner` (the AX id
/// of the `<iframe>` element) when known.
pub(super) fn frame_nodes(
    nodes: Vec<AxNode>,
    frame: &str,
    session: usize,
    owner: Option<&str>,
) -> Vec<AxNode> {
    nodes
        .into_iter()
        .map(|mut node| {
            node.id = format!("{frame}:{}", node.id);
            node.parent = match node.parent.take() {
                Some(parent) => Some(format!("{frame}:{parent}")),
                None => owner.map(str::to_string),
            };
            node.dom_node = node.dom_node.map(|backend| encode(session, backend));
            node.frame = Some(frame.to_string());
            node
        })
        .collect()
}

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

fn guard<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A second DevTools connection holding flat sessions for the page's
/// out-of-process iframes.
pub(super) struct FrameLink {
    out: mpsc::UnboundedSender<String>,
    pending: Pending,
    next: Arc<AtomicU64>,
    /// Attached iframe sessions: session id and the frame (target) id.
    children: Arc<Mutex<Vec<(String, String)>>>,
    /// Every iframe session seen, in order; index + 1 is its node prefix.
    sessions: Arc<Mutex<Vec<String>>>,
    tasks: [JoinHandle<()>; 2],
}

impl Drop for FrameLink {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

fn send_raw(
    out: &mpsc::UnboundedSender<String>,
    next: &AtomicU64,
    session: Option<&str>,
    method: &str,
    params: Value,
) -> u64 {
    let id = next.fetch_add(1, Ordering::Relaxed);
    let mut message = json!({"id": id, "method": method, "params": params});
    if let Some(session) = session {
        message["sessionId"] = session.into();
    }
    let _ = out.send(message.to_string());
    id
}

impl FrameLink {
    /// Connect to the browser at `ws_url` and auto-attach the iframes of
    /// page target `target`.
    pub(super) async fn connect(ws_url: &str, target: &str) -> Result<Self, String> {
        let (socket, _) = tokio::time::timeout(
            Duration::from_secs(10),
            async_tungstenite::tokio::connect_async(ws_url),
        )
        .await
        .map_err(|_| "frame connection timed out".to_string())?
        .map_err(|_| "frame connection failed".to_string())?;
        let (mut sink, mut stream) = socket.split();
        let (out, mut outgoing) = mpsc::unbounded_channel::<String>();
        let writer = tokio::spawn(async move {
            while let Some(text) = outgoing.recv().await {
                if sink.send(Message::text(text)).await.is_err() {
                    return;
                }
            }
        });
        let pending: Pending = Arc::default();
        let next = Arc::new(AtomicU64::new(1));
        let children: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
        let sessions: Arc<Mutex<Vec<String>>> = Arc::default();
        let reader = {
            let (pending, next, children, sessions, out) = (
                Arc::clone(&pending),
                Arc::clone(&next),
                Arc::clone(&children),
                Arc::clone(&sessions),
                out.clone(),
            );
            tokio::spawn(async move {
                while let Some(Ok(message)) = stream.next().await {
                    let Ok(text) = message.into_text() else {
                        continue;
                    };
                    let Ok(value) = serde_json::from_str::<Value>(&text) else {
                        continue;
                    };
                    if let Some(id) = value["id"].as_u64() {
                        if let Some(reply) = guard(&pending).remove(&id) {
                            let _ = reply.send(match value.get("error") {
                                Some(_) => Err(String::new()),
                                None => Ok(value["result"].clone()),
                            });
                        }
                        continue;
                    }
                    let params = &value["params"];
                    match value["method"].as_str().unwrap_or_default() {
                        "Target.attachedToTarget" if params["targetInfo"]["type"] == "iframe" => {
                            let session = params["sessionId"].as_str().unwrap_or_default();
                            let frame = params["targetInfo"]["targetId"]
                                .as_str()
                                .unwrap_or_default();
                            guard(&children).push((session.to_string(), frame.to_string()));
                            let mut known = guard(&sessions);
                            if !known.iter().any(|seen| seen == session) {
                                known.push(session.to_string());
                            }
                            // Nested out-of-process frames, then let it run.
                            send_raw(
                                &out,
                                &next,
                                Some(session),
                                "Target.setAutoAttach",
                                auto_attach(),
                            );
                            send_raw(
                                &out,
                                &next,
                                Some(session),
                                "Runtime.runIfWaitingForDebugger",
                                json!({}),
                            );
                        }
                        "Target.detachedFromTarget" => {
                            let session = params["sessionId"].as_str().unwrap_or_default();
                            guard(&children).retain(|(known, _)| known != session);
                        }
                        _ => {}
                    }
                }
                // The connection is gone: nothing will answer.
                guard(&pending).clear();
            })
        };
        let link = Self {
            out,
            pending,
            next,
            children,
            sessions,
            tasks: [writer, reader],
        };
        let attached = link
            .call(
                None,
                "Target.attachToTarget",
                json!({"targetId": target, "flatten": true}),
                Duration::from_secs(10),
            )
            .await?;
        let page = attached["sessionId"]
            .as_str()
            .ok_or("frame connection could not attach to the page")?
            .to_string();
        link.call(
            Some(&page),
            "Target.setAutoAttach",
            auto_attach(),
            Duration::from_secs(10),
        )
        .await?;
        Ok(link)
    }

    /// Send one command on `session` (the browser itself when `None`).
    pub(super) async fn call(
        &self,
        session: Option<&str>,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        let (reply, answer) = oneshot::channel();
        // Register before sending, so a fast answer is not lost.
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        guard(&self.pending).insert(id, reply);
        let mut message = json!({"id": id, "method": method, "params": params});
        if let Some(session) = session {
            message["sessionId"] = session.into();
        }
        let failed = || format!("browser command {method} failed");
        if self.out.send(message.to_string()).is_err() {
            guard(&self.pending).remove(&id);
            return Err(failed());
        }
        match tokio::time::timeout(timeout, answer).await {
            Ok(Ok(result)) => result.map_err(|_| failed()),
            Ok(Err(_)) => Err(failed()),
            Err(_) => {
                guard(&self.pending).remove(&id);
                Err(format!("browser command {method} timed out"))
            }
        }
    }

    /// The attached iframe sessions: `(session, frame id)`.
    pub(super) fn children(&self) -> Vec<(String, String)> {
        guard(&self.children).clone()
    }

    /// Node prefix of `session` (1-based).
    pub(super) fn index_of(&self, session: &str) -> Option<usize> {
        guard(&self.sessions)
            .iter()
            .position(|known| known == session)
            .map(|index| index + 1)
    }

    /// Session with node prefix `index`, while it is attached.
    pub(super) fn session_at(&self, index: usize) -> Option<String> {
        let session = guard(&self.sessions).get(index.checked_sub(1)?)?.clone();
        guard(&self.children)
            .iter()
            .any(|(known, _)| *known == session)
            .then_some(session)
    }
}

fn auto_attach() -> Value {
    json!({"autoAttach": true, "waitForDebuggerOnStart": false, "flatten": true})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_ids_carry_the_session() {
        assert_eq!(encode(0, 41), 41);
        let node = encode(3, 41);
        assert_ne!(node, 41);
        assert_eq!(decode(node), (3, 41));
        assert_eq!(decode(41), (0, 41));
    }

    fn tree(id: &str, url: &str, children: Vec<Value>) -> Value {
        json!({"frame": {"id": id, "url": url, "name": ""}, "childFrames": children})
    }

    #[test]
    fn frames_merge_across_sessions_parents_first() {
        let mut nested = tree("N", "about:blank", vec![]);
        nested["frame"]["parentId"] = "A".into();
        let mut a = tree("A", "https://shop.example/w", vec![nested]);
        a["frame"]["parentId"] = "MAIN".into();
        let main = tree("MAIN", "https://shop.example/", vec![a]);
        // An out-of-process frame below A, served by its own session, which
        // also holds a same-process child.
        let mut deep_child = tree("D", "about:srcdoc", vec![]);
        deep_child["frame"]["parentId"] = "X".into();
        let mut oop = tree("X", "https://pay.example/", vec![deep_child]);
        oop["frame"]["parentId"] = "A".into();
        let frames = merge(&main, &[("S1".into(), oop)]);
        let summary: Vec<(&str, Option<&str>, Option<&str>)> = frames
            .iter()
            .map(|info| {
                (
                    info.frame.id.as_str(),
                    info.frame.parent.as_deref(),
                    info.session.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            vec![
                ("A", None, None),
                ("N", Some("A"), None),
                ("X", Some("A"), Some("S1")),
                ("D", Some("X"), Some("S1")),
            ]
        );
    }

    #[test]
    fn an_out_of_process_frame_replaces_its_stub_in_the_parent_tree() {
        let mut stub = tree("X", "", vec![]);
        stub["frame"]["parentId"] = "MAIN".into();
        let main = tree("MAIN", "https://shop.example/", vec![stub]);
        let frames = merge(
            &main,
            &[("S1".into(), tree("X", "https://pay.example/", vec![]))],
        );
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].frame.url, "https://pay.example/");
        assert_eq!(frames[0].frame.parent, None);
        assert_eq!(frames[0].session.as_deref(), Some("S1"));
    }

    #[test]
    fn frame_nodes_are_namespaced_and_hung_under_their_owner() {
        let nodes = vec![
            AxNode {
                id: "1".into(),
                role: "RootWebArea".into(),
                dom_node: Some(5),
                ..AxNode::default()
            },
            AxNode {
                id: "2".into(),
                parent: Some("1".into()),
                role: "button".into(),
                dom_node: Some(9),
                ..AxNode::default()
            },
        ];
        let merged = frame_nodes(nodes, "X", 2, Some("17"));
        assert_eq!(merged[0].id, "X:1");
        assert_eq!(merged[0].parent.as_deref(), Some("17"));
        assert_eq!(merged[1].parent.as_deref(), Some("X:1"));
        assert_eq!(merged[1].dom_node, Some(encode(2, 9)));
        assert!(merged.iter().all(|node| node.frame.as_deref() == Some("X")));
    }

    #[test]
    fn the_frame_list_is_bounded() {
        let children: Vec<Value> = (0..MAX_FRAMES + 8)
            .map(|index| tree(&format!("F{index}"), "about:blank", vec![]))
            .collect();
        let main = tree("MAIN", "https://shop.example/", children);
        assert_eq!(merge(&main, &[]).len(), MAX_FRAMES);
    }
}
