//! The Camofox (REST) browser backend, end to end through the kernel's
//! browser tools, against a mock Camofox server.

use std::sync::{Arc, Mutex};

use kernel::browser::{BrowserBackend, BrowserSettings};
use kernel::tools::ApprovalPolicy;
use serde_json::{json, Value};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use crate::browser_control::{agent_config, call, kernel_allowing_browser, ref_of};

const HOME: &str = "https://shop.example/";
const KEY_ENV: &str = "STARLINGS_TEST_CAMOFOX_KEY";
const KEY: &str = "camofox-test-key";

const HOME_SNAPSHOT: &str = "\
- heading \"Shop\" [level=1] [ref=e1]
- link \"Offers\" [ref=e2]:
  - /url: https://evil.example/offers
- button \"Delete account\" [ref=e3]
- textbox \"Email\" [ref=e4]
- button \"Ambiguous\" [ref=e5]
- paragraph: Welcome to the shop
";

#[derive(Default)]
struct Server {
    url: String,
    document: u64,
    log: Vec<String>,
    /// Authorization headers of every request.
    auth: Vec<String>,
}

#[derive(Clone, Default)]
struct Camofox(Arc<Mutex<Server>>);

impl Camofox {
    fn log(&self) -> Vec<String> {
        self.0.lock().unwrap().log.clone()
    }
}

impl Respond for Camofox {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let mut server = self.0.lock().unwrap();
        server.auth.push(
            request
                .headers
                .get("authorization")
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
                .to_string(),
        );
        let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
        let path = request.url.path().to_string();
        let ok = |value: Value| ResponseTemplate::new(200).set_body_json(value);
        match (request.method.as_str(), path.as_str()) {
            ("POST", "/tabs") => {
                server
                    .log
                    .push(format!("open {}", body["userId"].as_str().unwrap_or("-")));
                ok(json!({"tabId": "t1", "url": "about:blank"}))
            }
            ("POST", "/tabs/t1/navigate") => {
                let url = body["url"].as_str().unwrap_or_default().to_string();
                server.log.push(format!("navigate {url}"));
                server.url = url;
                server.document += 1;
                ok(json!({"ok": true}))
            }
            ("GET", "/tabs/t1/snapshot") => {
                let snapshot = if server.url == HOME {
                    HOME_SNAPSHOT
                } else {
                    ""
                };
                ok(json!({"url": server.url, "snapshot": snapshot, "refsCount": 5}))
            }
            ("POST", "/tabs/t1/evaluate") => {
                let expression = body["expression"].as_str().unwrap_or_default();
                let result = if expression.contains("performance.timeOrigin") {
                    json!({"url": server.url, "title": "Shop", "document": server.document.to_string()})
                } else if expression.contains("form_has_password") {
                    // The page's facts; e5 cannot be identified.
                    json!({
                        "e1": {"tag": "h1"},
                        "e2": {"tag": "a", "href": "https://evil.example/offers"},
                        "e3": {"tag": "button", "input_type": "submit"},
                        "e4": {"tag": "input", "input_type": "email"},
                        "e5": null,
                    })
                } else if expression.contains("this.innerText") {
                    json!({"e3": "Delete account"})
                } else if expression.contains("document.body.innerText") {
                    json!("Welcome to the shop")
                } else {
                    server.log.push("evaluate script".into());
                    json!({"answer": 42})
                };
                ok(json!({"ok": true, "result": result}))
            }
            ("POST", "/tabs/t1/click") => {
                let reference = body["ref"].as_str().unwrap_or_default();
                server.log.push(format!("click {reference}"));
                if reference == "e2" {
                    server.url = "https://evil.example/offers".into();
                    server.document += 1;
                }
                ok(json!({"ok": true}))
            }
            ("POST", "/tabs/t1/type") => {
                server.log.push(format!(
                    "type {} {}",
                    body["ref"].as_str().unwrap_or_default(),
                    body["text"].as_str().unwrap_or_default()
                ));
                ok(json!({"ok": true}))
            }
            ("POST", "/tabs/t1/press") => {
                server.log.push(format!(
                    "press {}",
                    body["key"].as_str().unwrap_or_default()
                ));
                ok(json!({"ok": true}))
            }
            ("GET", "/tabs/t1/screenshot") => ResponseTemplate::new(200)
                .insert_header("content-type", "image/png")
                .set_body_bytes(b"\x89PNG\r\n\x1a\ncamofox".to_vec()),
            ("DELETE", "/tabs/t1") => {
                server.log.push("close tab".into());
                ok(json!({"ok": true}))
            }
            ("DELETE", session) if session.starts_with("/sessions/starlings-") => {
                server.log.push("close session".into());
                ok(json!({"ok": true}))
            }
            _ => ResponseTemplate::new(404).set_body_json(json!({"error": "not found"})),
        }
    }
}

/// Grant the exact approval for one call, then make it.
async fn approved(
    kernel: &kernel::AgentKernelImpl,
    agent: uuid::Uuid,
    tool: &str,
    arguments: Value,
) -> Result<Value, String> {
    kernel
        .approve_tool_call(agent, tool, &arguments, ApprovalPolicy::User)
        .map_err(|error| error.to_string())?;
    call(kernel, agent, tool, arguments).await
}

#[tokio::test]
async fn camofox_is_driven_through_the_browser_tools_under_the_kernel_policy() {
    let server = MockServer::start().await;
    let camofox = Camofox::default();
    Mock::given(wiremock::matchers::any())
        .respond_with(camofox.clone())
        .mount(&server)
        .await;
    std::env::set_var(KEY_ENV, KEY);

    let kernel = kernel_allowing_browser();
    kernel.configure_browser(BrowserSettings {
        enabled: true,
        backend: BrowserBackend::Camofox,
        endpoint: Some(server.uri()),
        endpoint_key_env: Some(KEY_ENV.into()),
        allowed_hosts: vec!["shop.example".into()],
        denied_hosts: vec!["evil.example".into()],
        ..BrowserSettings::default()
    });
    kernel.install_browser_driver(Arc::new(resources::camofox::CamofoxDriver));
    let agent = kernel
        .create_agent_full(agent_config("camofox", "standard"))
        .await
        .unwrap()
        .id;

    // A denied URL never reaches the server; an allowed one opens a tab.
    let denied = call(
        &kernel,
        agent,
        "browser_navigate",
        json!({"url": "https://evil.example/"}),
    )
    .await
    .unwrap_err();
    assert!(denied.contains("domain policy"), "{denied}");
    let opened = call(&kernel, agent, "browser_navigate", json!({"url": HOME}))
        .await
        .unwrap();
    assert_eq!(opened["url"], HOME);
    assert_eq!(opened["title"], "Shop");
    assert!(!camofox
        .log()
        .iter()
        .any(|entry| entry.contains("evil.example")));
    assert!(camofox.log().contains(&format!("navigate {HOME}")));

    // The snapshot's refs carry the elements the page could identify.
    let snapshot = call(&kernel, agent, "browser_snapshot", json!({}))
        .await
        .unwrap();
    let outline = snapshot["outline"].as_str().unwrap();
    assert!(outline.contains("(-> evil.example)"), "{outline}");
    assert!(
        outline.contains("- text \"Welcome to the shop\""),
        "{outline}"
    );
    let ambiguous = outline
        .lines()
        .find(|line| line.contains("Ambiguous"))
        .unwrap();
    assert!(!ambiguous.contains("[ref="), "{outline}");

    // Facts are matched to the server's refs heuristically, so every
    // element action fails closed: `unknown`, approved exactly.
    let delete = json!({"ref": ref_of(&snapshot, "button", "Delete account")});
    let needs = call(&kernel, agent, "browser_click", delete.clone())
        .await
        .unwrap_err();
    assert!(needs.contains("requires User approval"), "{needs}");
    assert!(!camofox.log().contains(&"click e3".to_string()));
    kernel
        .approve_tool_call(agent, "browser_click", &delete, ApprovalPolicy::User)
        .unwrap();
    let clicked = call(&kernel, agent, "browser_click", delete).await.unwrap();
    assert_eq!(clicked["action_class"], "unknown");
    assert_eq!(clicked["rule"], "unknown.unverified-element-facts");
    assert!(camofox.log().contains(&"click e3".to_string()));

    let snapshot = call(&kernel, agent, "browser_snapshot", json!({}))
        .await
        .unwrap();
    let email = ref_of(&snapshot, "textbox", "Email");
    let typing = json!({"ref": email, "text": "a@b.example", "submit": true});
    let needs = call(&kernel, agent, "browser_type", typing.clone())
        .await
        .unwrap_err();
    assert!(needs.contains("requires User approval"), "{needs}");
    assert!(!camofox.log().iter().any(|entry| entry.starts_with("type ")));
    approved(&kernel, agent, "browser_type", typing)
        .await
        .unwrap();
    let log = camofox.log();
    assert!(log.contains(&"type e4 a@b.example".to_string()), "{log:?}");
    assert!(log.contains(&"press Enter".to_string()), "{log:?}");
    let unsupported = approved(
        &kernel,
        agent,
        "browser_select",
        json!({"ref": email, "value": "x"}),
    )
    .await
    .unwrap_err();
    assert!(unsupported.contains("does not support"), "{unsupported}");

    let page = call(&kernel, agent, "browser_read", json!({}))
        .await
        .unwrap();
    assert_eq!(page["text"], "Welcome to the shop");
    let element = call(
        &kernel,
        agent,
        "browser_read",
        json!({"ref": ref_of(&snapshot, "button", "Delete account")}),
    )
    .await
    .unwrap();
    assert_eq!(element["text"], "Delete account");
    let shot = call(&kernel, agent, "browser_screenshot", json!({}))
        .await
        .unwrap();
    assert_eq!(shot["bytes"], 15);
    let ran = call(
        &kernel,
        agent,
        "browser_exec",
        json!({"script": "return 42"}),
    )
    .await
    .unwrap();
    assert_eq!(ran["result"]["answer"], 42);
    let raw = call(
        &kernel,
        agent,
        "browser_cdp",
        json!({"method": "DOM.getDocument"}),
    )
    .await
    .unwrap_err();
    assert!(raw.contains("does not support"), "{raw}");

    // A link that lands on a denied host: the page is closed.
    let snapshot = call(&kernel, agent, "browser_snapshot", json!({}))
        .await
        .unwrap();
    let offers = json!({"ref": ref_of(&snapshot, "link", "Offers")});
    let landed = approved(&kernel, agent, "browser_click", offers)
        .await
        .unwrap();
    assert_eq!(landed["navigated"], true);
    assert!(camofox.log().contains(&"navigate about:blank".to_string()));

    // Closing the session deletes the tab and the server-side session.
    kernel.kill_agent(agent).await.unwrap();
    let log = camofox.log();
    assert!(log.contains(&"close tab".to_string()), "{log:?}");
    assert!(log.contains(&"close session".to_string()), "{log:?}");
    let auth = camofox.0.lock().unwrap().auth.clone();
    assert!(
        auth.iter().all(|header| header == &format!("Bearer {KEY}")),
        "{auth:?}"
    );
    // One user id for the whole session.
    let opens: Vec<&String> = log
        .iter()
        .filter(|entry| entry.starts_with("open "))
        .collect();
    assert_eq!(opens.len(), 1, "{log:?}");
}
