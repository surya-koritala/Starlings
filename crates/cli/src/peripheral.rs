//! `/peripheral`: the trusted local operator surface for peripheral grants.
//!
//! A peripheral call (camera, microphone, playback, printer, device
//! credential) or a computer-use call (screen, pointer and keyboard of the
//! agent's isolated display) runs only with an exact, single-use grant from a
//! person at the machine. This module is that person's view: the interactive `starlings`
//! session lists the calls agents made, grants one, and revokes a grant or a
//! use in progress. It drives the kernel in this process directly; nothing
//! here is reachable from the wire, the SDK, `starlingsctl`, MCP or packages,
//! and a call's target is shown only as its opaque identity.

use kernel::{AgentKernelImpl, PeripheralRequest};

/// Usage of the command.
pub const USAGE: &str = "/peripheral [list] | /peripheral approve ID | /peripheral revoke ID";

/// The listing of `requests`. Shows the opaque target identity, never the
/// call's arguments, and the pending-grant and active-use counts.
pub fn render(requests: &[PeripheralRequest]) -> String {
    if requests.is_empty() {
        return "No peripheral requests.".into();
    }
    let mut text = format!(
        "Peripheral requests, device or display ({}):",
        requests.len()
    );
    for request in requests {
        let state = &request.state;
        text.push_str(&format!(
            "\n  #{}  {}  agent {}  target {}  needs {:?} approval\n      pending grants: {}  active uses: {}",
            request.id,
            state.tool_name,
            if request.agent_name.is_empty() {
                state.agent_id.to_string()
            } else {
                request.agent_name.clone()
            },
            state.resource_identity,
            state.required_policy,
            usize::from(state.grant_pending),
            state.active_uses,
        ));
    }
    text
}

/// Run one `/peripheral` command line. `None` when `line` is not one.
/// `on_terminal` is whether standard input is a local terminal: without one
/// nothing is listed or changed, so a script or a pipe cannot grant.
pub fn run(kernel: &AgentKernelImpl, line: &str, on_terminal: bool) -> Option<String> {
    let mut words = line.split_whitespace();
    if words.next() != Some("/peripheral") {
        return None;
    }
    if !on_terminal {
        return Some("/peripheral needs a local terminal: standard input is not one.".into());
    }
    let action = words.next().unwrap_or("list");
    let id = words
        .next()
        .and_then(|id| id.trim_start_matches('#').parse().ok());
    let text = match (action, id) {
        ("list", None) => render(&kernel.peripheral_requests()),
        ("approve", Some(id)) => {
            let required = kernel
                .peripheral_requests()
                .into_iter()
                .find(|request| request.id == id)
                .map(|request| request.state.required_policy);
            match required.map(|policy| kernel.approve_peripheral_request(id, policy)) {
                Some(Ok(state)) => format!(
                    "Granted #{id} once ({}). pending grants: {}  active uses: {}. The agent's next identical call uses it.",
                    state.tool_name,
                    usize::from(state.grant_pending),
                    state.active_uses
                ),
                Some(Err(error)) => format!("Not granted: {error}"),
                None => format!("No peripheral request #{id}."),
            }
        }
        ("revoke", Some(id)) => match kernel.revoke_peripheral_request(id) {
            Ok(revoked) => format!(
                "Revoked #{id}: pending grant revoked: {}  active uses cancelled: {}",
                revoked.pending_grant_revoked, revoked.active_uses_cancelled
            ),
            Err(error) => format!("Not revoked: {error}"),
        },
        _ => format!("Use: {USAGE}"),
    };
    Some(text)
}

/// Revoke every peripheral use in progress, for the interrupt key during a
/// turn. `None` when nothing is in use.
pub fn revoke_active(kernel: &AgentKernelImpl) -> Option<String> {
    let active: Vec<_> = kernel
        .peripheral_requests()
        .into_iter()
        .filter(|request| request.state.active_uses > 0)
        .collect();
    if active.is_empty() {
        return None;
    }
    let lines: Vec<String> = active
        .iter()
        .map(
            |request| match kernel.revoke_peripheral_request(request.id) {
                Ok(revoked) => format!(
                    "Revoked #{} ({}): active uses cancelled: {}",
                    request.id, request.state.tool_name, revoked.active_uses_cancelled
                ),
                Err(error) => format!("Not revoked #{}: {error}", request.id),
            },
        )
        .collect();
    Some(lines.join("\n"))
}

/// The in-use indicator: one line per call using a peripheral now.
pub fn in_use(kernel: &AgentKernelImpl) -> Vec<String> {
    kernel
        .peripheral_requests()
        .into_iter()
        .filter(|request| request.state.active_uses > 0)
        .map(|request| {
            format!(
                "● peripheral in use: #{} {} target {} (active uses: {}) — Ctrl-C revokes it",
                request.id,
                request.state.tool_name,
                request.state.resource_identity,
                request.state.active_uses
            )
        })
        .collect()
}
