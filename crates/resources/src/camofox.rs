//! Camofox driver for the kernel's browser subsystem: a Camoufox (Firefox)
//! browser served by a Camofox REST server (`[browser] backend = "camofox"`,
//! default address `http://127.0.0.1:9377`).
//!
//! The server's API is tab based: `POST /tabs` opens a tab for a user id,
//! `GET /tabs/{tab}/snapshot` returns an accessibility snapshot whose
//! elements carry refs (`[ref=e12]`), and `click`, `type`, `press`,
//! `navigate`, `back`, `evaluate` and `screenshot` act on that tab. Every
//! session gets a user id of its own, deleted (with its cookies) when the
//! session closes. A key, when configured, is sent as a bearer token.
//!
//! The kernel names elements by number: ref `e12` is node `12`. The API
//! reports no DOM facts, so the facts the action classifier needs are read
//! with one `evaluate` call per snapshot, locating each element by its role,
//! accessible name and position among elements with the same role and name.
//! An element that cannot be located unambiguously gets no facts, and the
//! kernel then gives it no ref. Because the server acts on its own ref, not
//! on the element the facts were read from, the facts are marked
//! unverified and every element action is classified `unknown` (it needs
//! the user's approval). Policy stays in the kernel: every URL the
//! tools open or land on is checked there before and after the call.
//!
//! Not offered by the API, and refused with the kernel's
//! "does not support" error: choosing an option in a `<select>`, element
//! screenshots, raw DevTools commands, JavaScript dialogs, saved-login
//! filling, and iframe scoping (elements inside iframes are not listed).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use kernel::browser::{
    AxNode, BrowserConnect, BrowserDriver, BrowserLaunch, BrowserPage, ElementFacts, LiveElement,
    PageLocation, UNSUPPORTED_BY_BACKEND,
};
use reqwest::Method;
use serde_json::{json, Value};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_SCREENSHOT_BYTES: usize = 8 * 1024 * 1024;
const MAX_FACT_ELEMENTS: usize = 250;

/// Finds elements by `[ref, role, name, index, count]` and applies `act` to
/// each; returns `{ref: result}`, with `null` for an element that is not
/// exactly one of `count` matches.
const LOCATE_FUNCTION: &str = r#"function(wanted, act, args) {
  const norm = s => String(s || '').replace(/\s+/g, ' ').trim();
  const attr = (el, n) => (el.getAttribute && el.getAttribute(n)) || '';
  const roleOf = el => {
    const explicit = attr(el, 'role').trim().split(/\s+/)[0];
    if (explicit) return explicit;
    const tag = (el.tagName || '').toLowerCase();
    const type = attr(el, 'type').toLowerCase();
    if ((tag === 'a' || tag === 'area') && el.hasAttribute('href')) return 'link';
    if (tag === 'button') return 'button';
    if (tag === 'textarea') return 'textbox';
    if (tag === 'select') return (el.multiple || el.size > 1) ? 'listbox' : 'combobox';
    if (tag === 'option') return 'option';
    if (tag === 'input') {
      if (['button', 'submit', 'reset', 'image'].includes(type)) return 'button';
      if (type === 'checkbox') return 'checkbox';
      if (type === 'radio') return 'radio';
      if (type === 'range') return 'slider';
      if (type === 'number') return 'spinbutton';
      if (type === 'search') return el.hasAttribute('list') ? 'combobox' : 'searchbox';
      if (type === 'hidden' || type === 'file' || type === 'color' || type === 'date') return '';
      return el.hasAttribute('list') ? 'combobox' : 'textbox';
    }
    if (el.isContentEditable && !(el.parentElement && el.parentElement.isContentEditable)) return 'textbox';
    return '';
  };
  const nameOf = el => {
    const label = attr(el, 'aria-label');
    if (norm(label)) return label;
    const by = attr(el, 'aria-labelledby');
    if (by) return by.split(/\s+/).map(id => { const t = document.getElementById(id); return t ? t.textContent : ''; }).join(' ');
    const tag = (el.tagName || '').toLowerCase();
    const type = attr(el, 'type').toLowerCase();
    if (tag === 'input' && ['button', 'submit', 'reset'].includes(type)) return el.value || (type === 'submit' ? 'Submit' : type === 'reset' ? 'Reset' : '');
    if (tag === 'input' && type === 'image') return attr(el, 'alt') || attr(el, 'title');
    if (['input', 'textarea', 'select'].includes(tag)) {
      const labels = el.labels ? Array.from(el.labels).map(l => l.textContent).join(' ') : '';
      return norm(labels) ? labels : (attr(el, 'title') || attr(el, 'placeholder'));
    }
    const text = el.innerText || el.textContent || '';
    if (norm(text)) return text;
    const img = el.querySelector && el.querySelector('img[alt]');
    return (img && img.getAttribute('alt')) || attr(el, 'title');
  };
  const groups = new Map();
  for (const el of document.querySelectorAll('*')) {
    const role = roleOf(el);
    if (!role) continue;
    const key = role + '\u0000' + norm(nameOf(el));
    if (!groups.has(key)) groups.set(key, []);
    groups.get(key).push(el);
  }
  const out = {};
  for (const [ref, role, name, index, count] of wanted) {
    const list = groups.get(role + '\u0000' + norm(name)) || [];
    const el = list.length === count ? list[index] : null;
    try { out[ref] = el ? act.apply(el, args) : null; } catch (_) { out[ref] = null; }
  }
  return out;
}"#;

const LOCATION_EXPRESSION: &str =
    "({url: location.href, title: document.title, document: String(performance.timeOrigin)})";

/// Roles whose inline snapshot text is the element's value.
const VALUE_ROLES: &[&str] = &["textbox", "searchbox", "combobox", "spinbutton", "slider"];
/// Roles typed into: Enter there submits rather than activates.
const TEXT_ROLES: &[&str] = &["textbox", "searchbox", "combobox", "spinbutton"];

/// A driver for the `camofox` backend only. `resources::cdp::ChromiumDriver`
/// also serves it, so a build with the Chromium driver needs nothing else.
#[derive(Debug, Default, Clone, Copy)]
pub struct CamofoxDriver;

#[async_trait::async_trait]
impl BrowserDriver for CamofoxDriver {
    async fn launch(&self, launch: BrowserLaunch) -> Result<Arc<dyn BrowserPage>, String> {
        match launch.connect {
            Some(BrowserConnect::Rest { endpoint, api_key }) => open(&endpoint, api_key).await,
            _ => Err("the Camofox driver serves only the camofox backend".into()),
        }
    }
}

/// Open a tab on the Camofox server at `endpoint`.
pub(crate) async fn open(
    endpoint: &str,
    api_key: Option<String>,
) -> Result<Arc<dyn BrowserPage>, String> {
    let client = reqwest::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .build()
        .map_err(|_| "the Camofox client could not be built".to_string())?;
    let mut page = CamofoxPage {
        client,
        base: endpoint.trim_end_matches('/').to_string(),
        api_key,
        user: format!("starlings-{}", uuid_like()),
        tab: String::new(),
        known: Mutex::default(),
    };
    let opened = page
        .call(
            Method::POST,
            "/tabs",
            Some(json!({"sessionKey": "starlings", "url": "about:blank"})),
        )
        .await?;
    page.tab = opened["tabId"]
        .as_str()
        .or_else(|| opened["id"].as_str())
        .filter(|tab| {
            !tab.is_empty()
                && tab
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))
        })
        .ok_or("the Camofox server did not open a tab")?
        .to_string();
    Ok(Arc::new(page))
}

/// A random id without another dependency: the hash state is seeded per
/// process and the counter and clock make each call distinct.
fn uuid_like() -> String {
    use std::hash::{BuildHasher, Hasher};
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u64(COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    hasher.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos()),
    );
    format!("{:016x}", hasher.finish())
}

/// One element of the latest snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Known {
    role: String,
    name: String,
    /// Position in the snapshot (document order).
    position: usize,
    facts: Option<ElementFacts>,
}

/// The `[ref, role, name, index, count]` entries `LOCATE_FUNCTION` needs for
/// `nodes`: `index` is the element's position among the snapshot's
/// elements with the same role and name, `count` how many there are. The
/// page side answers only when it finds exactly `count` candidates.
fn wanted(known: &HashMap<i64, Known>, nodes: &[i64]) -> Vec<Value> {
    let mut ordered: Vec<(&i64, &Known)> = known.iter().collect();
    ordered.sort_by_key(|(_, element)| element.position);
    let mut counts: HashMap<(&str, &str), usize> = HashMap::new();
    for (_, element) in &ordered {
        *counts
            .entry((element.role.as_str(), element.name.as_str()))
            .or_default() += 1;
    }
    let mut seen: HashMap<(&str, &str), usize> = HashMap::new();
    ordered
        .iter()
        .filter_map(|(node, element)| {
            let key = (element.role.as_str(), element.name.as_str());
            let index = seen.entry(key).or_default();
            let position = *index;
            *index += 1;
            nodes.contains(node).then(|| {
                json!([
                    format!("e{node}"),
                    element.role,
                    element.name,
                    position,
                    counts[&key]
                ])
            })
        })
        .collect()
}

/// The answers of `LOCATE_FUNCTION` for `nodes`; anything else it returns,
/// and every `null` (no unambiguous candidate), is dropped.
fn located(result: &Value, nodes: &[i64]) -> HashMap<i64, Value> {
    result
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(reference, value)| {
            let node = reference.strip_prefix('e')?.parse().ok()?;
            (nodes.contains(&node) && !value.is_null()).then(|| (node, value.clone()))
        })
        .collect()
}

struct CamofoxPage {
    client: reqwest::Client,
    base: String,
    api_key: Option<String>,
    user: String,
    tab: String,
    known: Mutex<HashMap<i64, Known>>,
}

fn known(page: &CamofoxPage) -> std::sync::MutexGuard<'_, HashMap<i64, Known>> {
    page.known
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl CamofoxPage {
    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<reqwest::Response, String> {
        let url = format!("{}{path}", self.base);
        let mut request = self.client.request(method.clone(), &url);
        request = match body {
            Some(mut body) => {
                body["userId"] = self.user.clone().into();
                request.json(&body)
            }
            None => request.query(&[("userId", &self.user)]),
        };
        if let Some(key) = &self.api_key {
            request = request.bearer_auth(key);
        }
        // Errors name the operation, never the server's text: it may quote
        // a page or a URL.
        let operation = path.rsplit('/').next().unwrap_or("tabs");
        let response = request
            .send()
            .await
            .map_err(|_| format!("the Camofox server did not answer ({operation})"))?;
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        Err(match status.as_u16() {
            401 | 403 => format!(
                "the Camofox server refused {operation} (HTTP {}); set its API key in the variable named by `[browser] endpoint_key_env`",
                status.as_u16()
            ),
            404 if operation == "evaluate" => "the Camofox server does not offer script evaluation".into(),
            code => format!("the Camofox server failed {operation} (HTTP {code})"),
        })
    }

    async fn call(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value, String> {
        let response = self.send(method, path, body).await?;
        response
            .json()
            .await
            .map_err(|_| "the Camofox server sent a malformed answer".to_string())
    }

    fn tab_path(&self, action: &str) -> String {
        format!("/tabs/{}/{action}", self.tab)
    }

    async fn act(&self, action: &str, body: Value) -> Result<Value, String> {
        self.call(Method::POST, &self.tab_path(action), Some(body))
            .await
    }

    async fn evaluate(&self, expression: &str) -> Result<Value, String> {
        let answer = self
            .act("evaluate", json!({"expression": expression}))
            .await?;
        if let Some(error) = answer.get("error").filter(|error| !error.is_null()) {
            let reason = error.as_str().unwrap_or("script failed");
            return Err(format!(
                "script failed: {}",
                reason.chars().take(500).collect::<String>()
            ));
        }
        Ok(answer["result"].clone())
    }

    /// Apply `function` (with `this` bound to the element) to the elements
    /// `nodes` of the latest snapshot.
    async fn locate(
        &self,
        nodes: &[i64],
        function: &str,
        args: Value,
    ) -> Result<HashMap<i64, Value>, String> {
        let wanted = wanted(&known(self), nodes);
        if wanted.is_empty() {
            return Ok(HashMap::new());
        }
        let result = self
            .evaluate(&format!(
                "({LOCATE_FUNCTION})({}, {function}, {args})",
                Value::Array(wanted)
            ))
            .await?;
        Ok(located(&result, nodes))
    }

    /// Read the snapshot, remember its elements and their facts.
    async fn refresh(&self) -> Result<Vec<AxNode>, String> {
        let answer = self
            .call(Method::GET, &self.tab_path("snapshot"), None)
            .await?;
        let text = answer["snapshot"].as_str().unwrap_or_default();
        let nodes = parse_snapshot(text);
        let interactive: Vec<i64> = {
            let mut known = known(self);
            known.clear();
            let mut repeated = Vec::new();
            for (position, node) in nodes.iter().enumerate() {
                let Some(dom) = node.dom_node else { continue };
                let element = Known {
                    role: node.role.clone(),
                    name: node.name.clone(),
                    position,
                    facts: None,
                };
                if known.insert(dom, element).is_some() {
                    repeated.push(dom);
                }
            }
            nodes
                .iter()
                .filter(|node| kernel::browser::outline::is_interactive(&node.role))
                .filter_map(|node| node.dom_node)
                // A ref the snapshot gives twice names no one element.
                .filter(|dom| !repeated.contains(dom))
                .take(MAX_FACT_ELEMENTS)
                .collect()
        };
        let facts = self
            .locate(&interactive, crate::browser_js::FACTS_FUNCTION, json!([]))
            .await
            .unwrap_or_default();
        let mut known = known(self);
        for (node, value) in facts {
            if let (Some(element), Ok(mut facts)) = (
                known.get_mut(&node),
                serde_json::from_value::<ElementFacts>(value),
            ) {
                // Matched by role, name and position, not read from the
                // element the server clicks: every action is `unknown`.
                facts.unverified = true;
                element.facts = Some(facts);
            }
        }
        Ok(nodes)
    }

    fn reference(node: i64) -> String {
        format!("e{node}")
    }
}

#[async_trait::async_trait]
impl BrowserPage for CamofoxPage {
    async fn navigate(&self, url: &str) -> Result<(), String> {
        known(self).clear();
        self.act("navigate", json!({"url": url})).await.map(|_| ())
    }

    async fn back(&self) -> Result<bool, String> {
        let before = self.location().await?;
        self.act("back", json!({})).await?;
        known(self).clear();
        Ok(self.location().await?.document != before.document)
    }

    async fn location(&self) -> Result<PageLocation, String> {
        let value = self.evaluate(LOCATION_EXPRESSION).await?;
        let text = |key: &str| value[key].as_str().unwrap_or_default().to_string();
        Ok(PageLocation {
            url: text("url"),
            title: text("title"),
            document: format!("{}@{}", text("document"), text("url")),
        })
    }

    async fn accessibility_tree(&self) -> Result<Vec<AxNode>, String> {
        self.refresh().await
    }

    async fn element_facts(&self, node: i64) -> Result<ElementFacts, String> {
        known(self)
            .get(&node)
            .and_then(|element| element.facts.clone())
            .ok_or_else(|| "the element could not be identified on the page".into())
    }

    async fn element(&self, node: i64) -> Result<LiveElement, String> {
        self.refresh().await?;
        let element = known(self)
            .get(&node)
            .cloned()
            .ok_or("the element no longer exists")?;
        Ok(LiveElement {
            role: element.role,
            name: element.name,
            facts: element
                .facts
                .ok_or("the element could not be identified on the page")?,
        })
    }

    async fn click(&self, node: i64) -> Result<(), String> {
        self.act("click", json!({"ref": Self::reference(node)}))
            .await
            .map(|_| ())
    }

    async fn type_text(&self, node: i64, text: &str, submit: bool) -> Result<(), String> {
        self.act("type", json!({"ref": Self::reference(node), "text": text}))
            .await?;
        if submit {
            self.act("press", json!({"key": "Enter"})).await?;
        }
        Ok(())
    }

    async fn select(&self, _node: i64, _value: &str) -> Result<String, String> {
        Err(UNSUPPORTED_BY_BACKEND.into())
    }

    async fn press(&self, node: Option<i64>, key: &str) -> Result<(), String> {
        let Some(node) = node else {
            return self.act("press", json!({"key": key})).await.map(|_| ());
        };
        let role = known(self)
            .get(&node)
            .map(|element| element.role.clone())
            .ok_or("the element no longer exists")?;
        let text_entry = TEXT_ROLES.contains(&role.as_str());
        match key {
            // Activating a control is a click on it.
            "Enter" | "Space" if !text_entry => self.click(node).await,
            // A field is focused by clicking it, then gets the key.
            _ if text_entry => {
                self.click(node).await?;
                self.act("press", json!({"key": key})).await.map(|_| ())
            }
            // Other keys on a control would need focus without activation.
            _ => Err(UNSUPPORTED_BY_BACKEND.into()),
        }
    }

    async fn text(
        &self,
        node: Option<i64>,
        frame: Option<&str>,
        max_chars: usize,
    ) -> Result<String, String> {
        let value = match (node, frame) {
            (_, Some(_)) => return Err(UNSUPPORTED_BY_BACKEND.into()),
            (Some(node), None) => self
                .locate(
                    &[node],
                    crate::browser_js::TEXT_FUNCTION,
                    json!([max_chars]),
                )
                .await?
                .remove(&node)
                .ok_or("the element could not be identified on the page")?,
            (None, None) => {
                self.evaluate(&format!(
                    "(document.body ? document.body.innerText : '').slice(0, {max_chars})"
                ))
                .await?
            }
        };
        Ok(value.as_str().unwrap_or_default().to_string())
    }

    async fn screenshot(&self, node: Option<i64>) -> Result<Vec<u8>, String> {
        if node.is_some() {
            return Err(UNSUPPORTED_BY_BACKEND.into());
        }
        let response = self
            .send(Method::GET, &self.tab_path("screenshot"), None)
            .await?;
        let json = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.contains("json"));
        let body = response
            .bytes()
            .await
            .map_err(|_| "the Camofox screenshot could not be read".to_string())?;
        let bytes = if json {
            let value: Value = serde_json::from_slice(&body)
                .map_err(|_| "the Camofox screenshot was malformed".to_string())?;
            let data = ["screenshot", "data", "image"]
                .iter()
                .find_map(|key| value[key].as_str())
                .unwrap_or_default();
            let data = data.rsplit(',').next().unwrap_or_default();
            base64::engine::general_purpose::STANDARD
                .decode(data)
                .map_err(|_| "the Camofox screenshot was malformed".to_string())?
        } else {
            body.to_vec()
        };
        if bytes.is_empty() || bytes.len() > MAX_SCREENSHOT_BYTES {
            return Err("browser screenshot is empty or exceeds the output limit".into());
        }
        Ok(bytes)
    }

    async fn close(&self) {
        let _ = self
            .send(Method::DELETE, &format!("/tabs/{}", self.tab), None)
            .await;
        // The session's cookies and storage go with its user id.
        let _ = self
            .send(Method::DELETE, &format!("/sessions/{}", self.user), None)
            .await;
    }

    async fn run_script(
        &self,
        frame: Option<&str>,
        script: &str,
        _timeout: Duration,
    ) -> Result<Value, String> {
        if frame.is_some() {
            return Err(UNSUPPORTED_BY_BACKEND.into());
        }
        self.evaluate(&format!("(async () => {{\n{script}\n}})()"))
            .await
    }
}

/// Read a quoted name (`"…"` with backslash escapes) at the start of `text`;
/// returns the name and the rest.
fn quoted(text: &str) -> Option<(String, &str)> {
    let body = text.strip_prefix('"')?;
    let mut name = String::new();
    let mut chars = body.char_indices();
    while let Some((at, character)) = chars.next() {
        match character {
            '\\' => {
                if let Some((_, escaped)) = chars.next() {
                    name.push(escaped);
                }
            }
            '"' => return Some((name, &body[at + 1..])),
            other => name.push(other),
        }
    }
    None
}

/// Parse a Camofox (Playwright-style) accessibility snapshot:
///
/// ```text
/// - heading "Shop" [level=1] [ref=e1]
/// - link "Next" [ref=e2]:
///   - /url: https://shop.example/next
/// - textbox "Email" [ref=e3]: a@b.example
/// - paragraph: Welcome
/// ```
///
/// Refs of the form `e<number>` become node ids; refs of elements inside
/// iframes (`f1e2`) are not taken.
fn parse_snapshot(text: &str) -> Vec<AxNode> {
    let mut nodes: Vec<AxNode> = Vec::new();
    // (depth, node index) of the open ancestors.
    let mut stack: Vec<(usize, usize)> = Vec::new();
    for line in text.lines() {
        let indent = line.len() - line.trim_start_matches(' ').len();
        let Some(rest) = line.trim_start_matches(' ').strip_prefix("- ") else {
            continue;
        };
        let depth = indent / 2;
        while stack.last().is_some_and(|(open, _)| *open >= depth) {
            stack.pop();
        }
        let parent = stack.last().map(|(_, index)| *index);
        if rest.starts_with('/') {
            // A property of the parent (`/url`, `/placeholder`); the facts
            // read from the page carry what the classifier needs.
            continue;
        }
        let role_end = rest.find([' ', ':']).unwrap_or(rest.len());
        let role = rest[..role_end].to_string();
        let mut rest = rest[role_end..].trim_start();
        let mut name = String::new();
        if let Some((quoted_name, after)) = quoted(rest) {
            name = quoted_name;
            rest = after.trim_start();
        }
        let mut node = AxNode {
            id: nodes.len().to_string(),
            parent: parent.map(|index| nodes[index].id.clone()),
            role,
            name,
            ..AxNode::default()
        };
        while let Some(attribute) = rest.strip_prefix('[') {
            let Some(end) = attribute.find(']') else {
                break;
            };
            let (key, value) = match attribute[..end].split_once('=') {
                Some((key, value)) => (key, Some(value)),
                None => (&attribute[..end], None),
            };
            match (key, value) {
                ("ref", Some(reference)) => {
                    node.dom_node = reference
                        .strip_prefix('e')
                        .and_then(|number| number.parse().ok());
                }
                ("checked" | "pressed", value) => {
                    node.checked = Some(value.unwrap_or("true").to_string());
                }
                ("disabled", _) => node.disabled = true,
                ("expanded", value) => node.expanded = Some(value != Some("false")),
                ("active", _) => node.focused = true,
                _ => {}
            }
            rest = attribute[end + 1..].trim_start();
        }
        let inline = rest
            .strip_prefix(':')
            .map(str::trim)
            .filter(|inline| !inline.is_empty())
            .map(|inline| {
                quoted(inline)
                    .map(|(text, _)| text)
                    .unwrap_or_else(|| inline.to_string())
            });
        let index = nodes.len();
        let mut text_child = None;
        match inline {
            Some(inline) if node.role == "text" => node.name = inline,
            Some(inline) if VALUE_ROLES.contains(&node.role.as_str()) => node.value = inline,
            Some(inline) => text_child = Some(inline),
            None => {}
        }
        let id = node.id.clone();
        nodes.push(node);
        if let Some(inline) = text_child {
            nodes.push(AxNode {
                id: nodes.len().to_string(),
                parent: Some(id),
                role: "text".into(),
                name: inline,
                ..AxNode::default()
            });
        }
        stack.push((depth, index));
    }
    nodes
}

#[cfg(test)]
mod tests {
    use super::*;

    /// id, parent, role, name, value, node.
    type Row<'a> = (
        &'a str,
        Option<&'a str>,
        &'a str,
        &'a str,
        &'a str,
        Option<i64>,
    );

    #[test]
    fn snapshots_become_nodes_with_refs_states_and_text() {
        let nodes = parse_snapshot(
            "- heading \"Shop \\\"Main\\\"\" [level=1] [ref=e1]\n\
             - navigation:\n  \
               - link \"Next\" [ref=e2]:\n    \
                 - /url: https://shop.example/next\n\
             - textbox \"Email\" [ref=e3]: a@b.example\n\
             - checkbox \"Agree\" [checked] [disabled] [ref=e4]\n\
             - paragraph: Welcome home\n\
             - button \"In frame\" [ref=f1e2]\n\
             - text: Plain\n",
        );
        let summary: Vec<Row> = nodes
            .iter()
            .map(|node| {
                (
                    node.id.as_str(),
                    node.parent.as_deref(),
                    node.role.as_str(),
                    node.name.as_str(),
                    node.value.as_str(),
                    node.dom_node,
                )
            })
            .collect();
        assert_eq!(
            summary,
            vec![
                ("0", None, "heading", "Shop \"Main\"", "", Some(1)),
                ("1", None, "navigation", "", "", None),
                ("2", Some("1"), "link", "Next", "", Some(2)),
                ("3", None, "textbox", "Email", "a@b.example", Some(3)),
                ("4", None, "checkbox", "Agree", "", Some(4)),
                ("5", None, "paragraph", "", "", None),
                ("6", Some("5"), "text", "Welcome home", "", None),
                ("7", None, "button", "In frame", "", None),
                ("8", None, "text", "Plain", "", None),
            ]
        );
        assert_eq!(nodes[4].checked.as_deref(), Some("true"));
        assert!(nodes[4].disabled);
    }

    fn element(role: &str, name: &str, position: usize) -> Known {
        Known {
            role: role.into(),
            name: name.into(),
            position,
            facts: None,
        }
    }

    #[test]
    fn elements_are_located_by_document_position_among_equals() {
        // Ref numbers out of document order (refs kept from an earlier
        // snapshot): the position, not the number, decides the index.
        let known: HashMap<i64, Known> = [
            (9, element("button", "Buy", 0)),
            (2, element("button", "Buy", 1)),
            (5, element("link", "Buy", 2)),
        ]
        .into_iter()
        .collect();
        assert_eq!(
            wanted(&known, &[2, 9, 5]),
            vec![
                json!(["e9", "button", "Buy", 0, 2]),
                json!(["e2", "button", "Buy", 1, 2]),
                json!(["e5", "link", "Buy", 0, 1]),
            ]
        );
        assert_eq!(
            wanted(&known, &[2]),
            vec![json!(["e2", "button", "Buy", 1, 2])]
        );
    }

    #[test]
    fn a_mismatched_candidate_set_yields_no_facts() {
        // The page found a different number of candidates (null), answered
        // for a ref it was not asked about, or sent a malformed ref.
        let result = json!({
            "e2": null,
            "e7": {"tag": "button"},
            "x3": {"tag": "button"},
            "e9": {"tag": "a"},
        });
        let found = located(&result, &[2, 9]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[&9]["tag"], "a");
        assert!(located(&json!("not an object"), &[2]).is_empty());
    }

    #[test]
    fn malformed_lines_do_not_panic() {
        for text in [
            "-",
            "- \"unterminated",
            "- button [ref=",
            "  - x:\n- y [a][b=c]: \"q",
        ] {
            let _ = parse_snapshot(text);
        }
    }
}
