//! Frames: the iframes of a page, their domain-policy verdicts and the
//! frame refs (`f1`, `f2`, …) a snapshot hands to the model.
//!
//! A frame's content is shown, read and driven only when the domain policy
//! allows the frame's own host and every frame above it. A frame on a
//! non-network URL (`about:blank`, `about:srcdoc`, `data:`, `blob:`) takes
//! its parent's host and verdict.

use std::collections::HashMap;

use serde_json::{json, Value};

use super::{host_label, outline, parse_http_url, AxNode, PageFrame};
use crate::netfilter::EgressPolicy;

/// Most frames a snapshot reports.
pub(super) const MAX_FRAMES: usize = 32;

/// One frame as the kernel judged it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FrameView {
    /// Driver frame id.
    pub id: String,
    /// Frame ref given to the model (`f1`).
    pub reference: String,
    /// Ref of the parent frame (`None`: the main frame).
    pub parent: Option<String>,
    /// Effective host (the parent's for non-network URLs).
    pub host: String,
    /// Frame URL.
    pub url: String,
    /// Frame name attribute.
    pub name: String,
    /// `None` when the content may be used, else why not.
    pub refusal: Option<String>,
}

impl FrameView {
    /// Whether the frame's content may be shown, read and driven.
    pub fn usable(&self) -> bool {
        self.refusal.is_none()
    }

    pub fn report(&self) -> Value {
        let mut value = json!({
            "frame": self.reference,
            "parent": self.parent,
            "host": self.host,
            "name": outline::bounded_label(&self.name, 120),
            "status": if self.usable() { "ok" } else { "refused" },
        });
        match &self.refusal {
            // A refused frame's address is not echoed, only its host.
            Some(reason) => value["reason"] = reason.clone().into(),
            None => value["url"] = self.url.clone().into(),
        }
        value
    }
}

/// Judge `frames` (in document order, parents before children) against
/// `policy`. `main_url` is the page's own URL.
pub(super) fn judge(policy: &EgressPolicy, main_url: &str, frames: &[PageFrame]) -> Vec<FrameView> {
    let main_host = host_label(main_url);
    let mut views: Vec<FrameView> = Vec::new();
    let mut by_id: HashMap<&str, usize> = HashMap::new();
    for (index, frame) in frames.iter().take(MAX_FRAMES).enumerate() {
        let parent = frame
            .parent
            .as_deref()
            .and_then(|parent| by_id.get(parent).map(|at| &views[*at]));
        let (inherited_host, inherited_refusal) = match (parent, &frame.parent) {
            (Some(parent), _) => (
                parent.host.clone(),
                (!parent.usable())
                    .then(|| format!("inside frame {}, which is refused", parent.reference)),
            ),
            (None, Some(_)) => (
                String::new(),
                Some("its parent frame is not part of the page".to_string()),
            ),
            (None, None) => (main_host.clone(), None),
        };
        let (host, own_refusal) = match parse_http_url(&frame.url) {
            Ok((_, host, port)) => (
                host_label(&frame.url),
                policy.check_target(&host, port).err().map(|denial| {
                    format!("the browser domain policy denies this frame's host: {denial}")
                }),
            ),
            Err(_) => (inherited_host, None),
        };
        let refusal = inherited_refusal.or(own_refusal).or_else(|| {
            (!frame.reachable)
                .then(|| "the browser backend cannot reach this frame's content".to_string())
        });
        views.push(FrameView {
            id: frame.id.clone(),
            reference: format!("f{}", index + 1),
            parent: parent.map(|parent| parent.reference.clone()),
            host,
            url: frame.url.clone(),
            name: frame.name.clone(),
            refusal,
        });
        by_id.insert(frame.id.as_str(), index);
    }
    views
}

/// Keep the nodes the model may see: the main frame's, and those of frames
/// that are usable. A node of a frame the page does not list is dropped.
/// The root node of each usable frame becomes a `frame` line naming the
/// frame's ref and host, so the outline shows where a frame starts.
pub(super) fn visible_nodes(nodes: Vec<AxNode>, views: &[FrameView]) -> Vec<AxNode> {
    let by_id: HashMap<&str, &FrameView> =
        views.iter().map(|view| (view.id.as_str(), view)).collect();
    let frame_of: HashMap<String, Option<String>> = nodes
        .iter()
        .map(|node| (node.id.clone(), node.frame.clone()))
        .collect();
    nodes
        .into_iter()
        .filter_map(|mut node| {
            let Some(frame) = node.frame.clone() else {
                return Some(node);
            };
            let view = by_id.get(frame.as_str()).filter(|view| view.usable())?;
            let root = node
                .parent
                .as_ref()
                .and_then(|parent| frame_of.get(parent))
                .is_none_or(|parent_frame| parent_frame.as_deref() != Some(frame.as_str()));
            if root {
                node.role = "frame".into();
                node.name = format!("{} {}", view.reference, view.host);
                node.dom_node = None;
                node.ignored = false;
            }
            Some(node)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(id: &str, parent: Option<&str>, url: &str) -> PageFrame {
        PageFrame {
            id: id.into(),
            parent: parent.map(str::to_string),
            url: url.into(),
            name: String::new(),
            reachable: true,
        }
    }

    fn policy() -> EgressPolicy {
        EgressPolicy::new(
            ["shop.example".to_string(), "*.pay.example".to_string()],
            ["ads.pay.example".to_string()],
            [],
        )
    }

    #[test]
    fn frames_get_refs_hosts_and_verdicts() {
        let views = judge(
            &policy(),
            "https://shop.example/cart",
            &[
                frame("A", None, "https://checkout.pay.example/form"),
                frame("B", None, "https://ads.pay.example/banner"),
                frame("C", Some("B"), "about:blank"),
                frame("D", None, "about:srcdoc"),
                frame("E", Some("A"), "https://evil.example/"),
                frame("F", Some("Z"), "https://shop.example/"),
            ],
        );
        let summary: Vec<(&str, Option<&str>, &str, bool)> = views
            .iter()
            .map(|view| {
                (
                    view.reference.as_str(),
                    view.parent.as_deref(),
                    view.host.as_str(),
                    view.usable(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            vec![
                ("f1", None, "checkout.pay.example", true),
                ("f2", None, "ads.pay.example", false),
                // about:blank inside a denied frame inherits the denial.
                ("f3", Some("f2"), "ads.pay.example", false),
                // srcdoc of the main frame takes the page's host.
                ("f4", None, "shop.example", true),
                ("f5", Some("f1"), "evil.example", false),
                // An unknown parent is refused whatever the frame's host.
                ("f6", None, "shop.example", false),
            ]
        );
        let denied = views[1].report();
        assert_eq!(denied["status"], "refused");
        assert!(denied.get("url").is_none(), "{denied}");
        assert!(views[2]
            .refusal
            .as_deref()
            .unwrap()
            .starts_with("inside frame f2"));
    }

    #[test]
    fn unreachable_frames_are_refused_and_the_count_is_bounded() {
        let mut far = frame("A", None, "https://shop.example/");
        far.reachable = false;
        let views = judge(&policy(), "https://shop.example/", &[far]);
        assert!(views[0]
            .refusal
            .as_deref()
            .unwrap()
            .contains("cannot reach"));
        let many: Vec<PageFrame> = (0..MAX_FRAMES + 5)
            .map(|index| frame(&index.to_string(), None, "about:blank"))
            .collect();
        assert_eq!(
            judge(&policy(), "https://shop.example/", &many).len(),
            MAX_FRAMES
        );
    }

    #[test]
    fn only_usable_frames_reach_the_outline() {
        let node = |id: &str, parent: Option<&str>, frame: Option<&str>, role: &str| AxNode {
            id: id.into(),
            parent: parent.map(str::to_string),
            frame: frame.map(str::to_string),
            role: role.into(),
            name: id.into(),
            dom_node: Some(1),
            ..AxNode::default()
        };
        let views = judge(
            &policy(),
            "https://shop.example/",
            &[
                frame("A", None, "https://checkout.pay.example/"),
                frame("B", None, "https://ads.pay.example/"),
            ],
        );
        let kept = visible_nodes(
            vec![
                node("root", None, None, "RootWebArea"),
                node("ifr", Some("root"), None, "Iframe"),
                node("a-root", Some("ifr"), Some("A"), "RootWebArea"),
                node("a-pay", Some("a-root"), Some("A"), "button"),
                node("b-root", Some("root"), Some("B"), "RootWebArea"),
                node("b-ad", Some("b-root"), Some("B"), "button"),
                node("x", Some("root"), Some("X"), "button"),
            ],
            &views,
        );
        let ids: Vec<(&str, &str, &str)> = kept
            .iter()
            .map(|node| (node.id.as_str(), node.role.as_str(), node.name.as_str()))
            .collect();
        assert_eq!(
            ids,
            vec![
                ("root", "RootWebArea", "root"),
                ("ifr", "Iframe", "ifr"),
                ("a-root", "frame", "f1 checkout.pay.example"),
                ("a-pay", "button", "a-pay"),
            ]
        );
    }
}
