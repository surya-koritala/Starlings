//! Page-level browser calls: JavaScript dialogs (`browser_dialog`), raw
//! DevTools commands (`browser_cdp`), scripts (`browser_exec`) and saved
//! logins (`browser_vault`).
//!
//! Each is classified per call like an element action: the kernel computes a
//! context (what dialog, which method, which script digest, which login and
//! host) and the approval the call needs, the gate binds both into the
//! request, and the call runs only when the same context still holds.

use std::time::Duration;

use serde_json::{json, Value};

use super::{
    host_label, lock, outline, parse_http_url, stale_frame, ActionClass, BrowserManager,
    BrowserPage, Live, PageDialog, Slot, Snapshot, ACTION_CONTEXT_PARAMETER, UNTRUSTED_WEB_CONTENT,
};
use crate::tools::ApprovalPolicy;
use crate::AgentId;
use std::sync::Arc;

/// Operations that still work while a JavaScript dialog is open.
pub(super) const WORKS_WITH_DIALOG: &[&str] = &["dialog", "cdp", "vault"];
/// Largest `browser_exec` script.
const MAX_SCRIPT_BYTES: usize = 64 * 1024;
/// Longest one script or DevTools call may take.
const MAX_SCRIPT_TIMEOUT_SECS: u64 = 25;
/// DevTools method names that only read (`DOM.getDocument`,
/// `Page.captureScreenshot`, ...).
const READ_METHOD_PREFIXES: &[&str] = &["get", "describe", "query", "capture", "search"];

/// The error of a call made while `dialog` blocks the page.
pub(super) fn dialog_blocks(dialog: &PageDialog) -> String {
    format!(
        "a JavaScript {} dialog is open and the page is paused until it is answered: \"{}\". Call browser_dialog to accept or dismiss it.",
        dialog.kind,
        outline::bounded_label(&dialog.message, 300)
    )
}

/// The `action` argument of a call, or `""`.
pub(super) fn action_of(parameters: &Value) -> &str {
    parameters
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// Add the dialog `page` has open, if any, to a tool result.
pub(super) fn report_dialog(result: &mut Value, page: &dyn BrowserPage) {
    if let Some(dialog) = page.dialog() {
        result["dialog"] = dialog_value(&dialog);
    }
}

fn dialog_value(dialog: &PageDialog) -> Value {
    json!({
        "kind": dialog.kind,
        "message": outline::bounded_label(&dialog.message, 1000),
        "default_prompt": outline::bounded_label(&dialog.default_prompt, 200),
        "trust": UNTRUSTED_WEB_CONTENT,
    })
}

fn required<'a>(parameters: &'a Value, name: &str) -> Result<&'a str, String> {
    parameters
        .get(name)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("'{name}' must be a non-empty string"))
}

/// The `frame` a script or DevTools call is scoped to, as bound into its
/// context: the frame's ref and host from the latest snapshot.
fn frame_context(parameters: &Value, snapshot: Option<&Snapshot>) -> Result<Value, String> {
    match parameters.get("frame") {
        None | Some(Value::Null) => Ok(Value::Null),
        Some(Value::String(reference)) => {
            let view = snapshot
                .ok_or_else(|| stale_frame(reference))?
                .frame(reference)?;
            Ok(json!({"ref": view.reference, "host": view.host}))
        }
        Some(_) => Err("'frame' must be a string".into()),
    }
}

fn read_only_method(method: &str) -> bool {
    method.split_once('.').is_some_and(|(_, name)| {
        READ_METHOD_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix))
    })
}

impl BrowserManager {
    /// Classify a dialog, DevTools, script or saved-login call: the context
    /// bound into the request and the approval it needs. `dialog` is the
    /// dialog the page had open when last seen, `snapshot` the latest
    /// snapshot (for a `frame` argument).
    pub(super) fn assess_page_call(
        &self,
        operation: &str,
        parameters: &Value,
        dialog: Option<&PageDialog>,
        snapshot: Option<&Snapshot>,
    ) -> Result<(Value, ApprovalPolicy), String> {
        let settings = self.settings();
        match operation {
            "dialog" => {
                let action = action_of(parameters);
                if !matches!(action, "accept" | "dismiss") {
                    return Err("'action' must be accept or dismiss".into());
                }
                let dialog = dialog.ok_or("no JavaScript dialog is open on the page")?;
                Ok((
                    json!({
                        "class": ActionClass::Input.as_str(),
                        "action": action,
                        "dialog": {"kind": dialog.kind, "message": dialog.message},
                    }),
                    ApprovalPolicy::None,
                ))
            }
            "cdp" => {
                let method = required(parameters, "method")?;
                let params = parameters.get("params").cloned().unwrap_or(Value::Null);
                if !(params.is_null() || params.is_object()) {
                    return Err("'params' must be an object".into());
                }
                let read = read_only_method(method);
                let mut context = json!({
                    "class": if read { ActionClass::Read } else { ActionClass::Unknown }.as_str(),
                    "method": method,
                    "params_sha256": crate::resources::opaque_identity(params.to_string().as_bytes()),
                });
                let frame = frame_context(parameters, snapshot)?;
                if !frame.is_null() {
                    context["frame"] = frame;
                }
                Ok((
                    context,
                    if read {
                        ApprovalPolicy::None
                    } else {
                        settings.script_approval.policy()
                    },
                ))
            }
            "exec" => {
                let script = required(parameters, "script")?;
                if script.len() > MAX_SCRIPT_BYTES || script.contains('\0') {
                    return Err(format!(
                        "'script' is longer than {MAX_SCRIPT_BYTES} bytes or contains NUL"
                    ));
                }
                let mut context = json!({
                    "class": ActionClass::Unknown.as_str(),
                    "script_bytes": script.len(),
                    "script_sha256": crate::resources::opaque_identity(script.as_bytes()),
                });
                let frame = frame_context(parameters, snapshot)?;
                if !frame.is_null() {
                    context["frame"] = frame;
                }
                Ok((context, settings.script_approval.policy()))
            }
            "vault" => match action_of(parameters) {
                "list" => Ok((
                    json!({"class": ActionClass::Read.as_str(), "action": "list"}),
                    ApprovalPolicy::None,
                )),
                "fill" => {
                    let name = required(parameters, "name")?;
                    let vault = self
                        .vault()
                        .ok_or("no saved-login vault is installed in this kernel")?;
                    let login = vault
                        .get(name)?
                        .ok_or_else(|| format!("no saved login is named '{name}'"))?;
                    Ok((
                        json!({
                            "class": ActionClass::SecretEntry.as_str(),
                            "action": "fill",
                            "login": login.name,
                            "host": login.host,
                            "submit": parameters.get("submit").and_then(Value::as_bool).unwrap_or(false),
                        }),
                        settings.vault_approval.policy(),
                    ))
                }
                _ => Err("'action' must be list or fill".into()),
            },
            other => Err(format!("unsupported browser operation '{other}'")),
        }
    }

    /// The context the gate bound into this call, checked against the page
    /// as it is now. A call that never passed the gate does not run.
    fn gated(
        &self,
        operation: &str,
        parameters: &Value,
        slot: &Slot,
        live: &Live,
    ) -> Result<Value, String> {
        let gated = parameters
            .get(ACTION_CONTEXT_PARAMETER)
            .filter(|context| context.is_object())
            .ok_or("browser call has no kernel action context")?;
        let snapshot = lock(&slot.snapshot).clone();
        let (current, _) = self.assess_page_call(
            operation,
            parameters,
            live.page.dialog().as_ref(),
            snapshot.as_deref(),
        )?;
        if &current != gated {
            return Err("the page changed since this call was checked, so it was not performed; look at the page again".into());
        }
        Ok(current)
    }

    pub(super) async fn dialog(
        &self,
        agent: AgentId,
        slot: &Arc<Slot>,
        live: &mut Live,
        parameters: &Value,
    ) -> Result<Value, String> {
        let gated = self.gated("dialog", parameters, slot, live)?;
        let accept = action_of(parameters) == "accept";
        let prompt_text = parameters.get("prompt_text").and_then(Value::as_str);
        let host = host_label(
            &live
                .page
                .location()
                .await
                .map(|l| l.url)
                .unwrap_or_default(),
        );
        live.page.handle_dialog(accept, prompt_text).await?;
        self.log(
            agent,
            "dialog",
            ActionClass::Input.as_str(),
            &host,
            &format!(" accepted={accept}"),
        );
        let mut result = json!({
            "action_class": ActionClass::Input.as_str(),
            "handled": gated["dialog"],
            "accepted": accept,
            "trust": UNTRUSTED_WEB_CONTENT,
        });
        report_dialog(&mut result, live.page.as_ref());
        Ok(result)
    }

    pub(super) async fn script(
        &self,
        agent: AgentId,
        slot: &Arc<Slot>,
        live: &mut Live,
        operation: &str,
        parameters: &Value,
    ) -> Result<Value, String> {
        let gated = self.gated(operation, parameters, slot, live)?;
        let frame = Self::optional_frame(slot, live, parameters).await?;
        let settings = self.settings();
        let timeout = Duration::from_secs(
            settings
                .script_timeout_secs
                .clamp(1, MAX_SCRIPT_TIMEOUT_SECS),
        );
        let value = if operation == "cdp" {
            let method = required(parameters, "method")?;
            let params = parameters.get("params").cloned().unwrap_or(Value::Null);
            if method == "Page.navigate" {
                let url = params["url"].as_str().unwrap_or_default();
                let (_, host, port) = parse_http_url(url)?;
                live.policy.check_target(&host, port).map_err(|denial| {
                    format!("navigation denied by the browser domain policy: {denial}")
                })?;
            }
            live.page
                .cdp(frame.as_deref(), method, params, timeout)
                .await?
        } else {
            live.page
                .run_script(frame.as_deref(), required(parameters, "script")?, timeout)
                .await?
        };
        // The page may have changed in any way: the snapshot's refs are void.
        lock(&slot.snapshot).take();
        let location = live.page.location().await.unwrap_or_default();
        if let Ok((_, host, port)) = parse_http_url(&location.url) {
            if live.policy.check_target(&host, port).is_err() {
                let _ = live.page.navigate("about:blank").await;
                return Err("the call took the page to a host the browser domain policy denies; the page was closed".into());
            }
        }
        let class = gated["class"].as_str().unwrap_or("unknown").to_string();
        let text = value.to_string();
        let limit = settings.script_max_result_bytes.max(1);
        let mut result = json!({
            "action_class": class,
            "performed": operation,
            "url": location.url,
            "blocked_requests": slot.drain_blocked(),
            "trust": UNTRUSTED_WEB_CONTENT,
        });
        if text.len() > limit {
            let mut end = limit;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            result["result_text"] = text[..end].into();
            result["truncated"] = true.into();
            result["result_bytes"] = text.len().into();
        } else {
            result["result"] = value;
        }
        for key in ["method", "frame"] {
            if let Some(value) = gated.get(key) {
                result[key] = value.clone();
            }
        }
        report_dialog(&mut result, live.page.as_ref());
        self.log(
            agent,
            operation,
            &class,
            &host_label(&location.url),
            &gated
                .get("method")
                .and_then(Value::as_str)
                .map(|method| format!(" method={method}"))
                .unwrap_or_default(),
        );
        Ok(result)
    }

    pub(super) fn vault_list(&self) -> Result<Value, String> {
        let vault = self
            .vault()
            .ok_or("no saved-login vault is installed in this kernel")?;
        Ok(json!({
            "action_class": ActionClass::Read.as_str(),
            "logins": vault.list()?,
        }))
    }

    pub(super) async fn vault_fill(
        &self,
        agent: AgentId,
        slot: &Arc<Slot>,
        live: &mut Live,
        parameters: &Value,
    ) -> Result<Value, String> {
        if let Some(dialog) = live.page.dialog() {
            return Err(dialog_blocks(&dialog));
        }
        let gated = self.gated("vault", parameters, slot, live)?;
        let vault = self
            .vault()
            .ok_or("no saved-login vault is installed in this kernel")?;
        let name = required(parameters, "name")?;
        let login = vault
            .get(name)?
            .ok_or_else(|| format!("no saved login is named '{name}'"))?;
        let location = live.page.location().await?;
        let page_host = parse_http_url(&location.url)
            .map(|(_, host, _)| host)
            .map_err(|_| "the page is not an http(s) page".to_string())?;
        if !login.matches_host(&page_host) {
            return Err(format!(
                "the login '{}' belongs to {}, not to the open page's host {}",
                login.name, login.host, page_host
            ));
        }
        let submit = gated["submit"].as_bool().unwrap_or(false);
        let secret = vault.secret(&login.name)?;
        let filled = live
            .page
            .fill_login(&login.username, secret.as_str(), submit)
            .await
            .map_err(|_| "the login could not be typed into the page".to_string())?;
        drop(secret);
        lock(&slot.snapshot).take();
        let after = live.page.location().await.unwrap_or_default();
        self.log(
            agent,
            "vault",
            ActionClass::SecretEntry.as_str(),
            &host_label(&location.url),
            &format!(" login={} submitted={}", login.name, filled.submitted),
        );
        if !filled.password {
            return Err("no visible password field was found on the page".into());
        }
        let mut result = json!({
            "action_class": ActionClass::SecretEntry.as_str(),
            "login": login.name,
            "username_filled": filled.username,
            "password_filled": filled.password,
            "submitted": filled.submitted,
            "url": after.url,
            "trust": UNTRUSTED_WEB_CONTENT,
        });
        report_dialog(&mut result, live.page.as_ref());
        Ok(result)
    }
}
