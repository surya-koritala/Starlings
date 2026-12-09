//! Provider sign-in from the setup dialog: the page is told the device code
//! (or the address to open) while the sign-in runs, and the token ends up in
//! the credential store, as `starlings login` leaves it.

mod support;

use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use starlings_cli::app::{App, Surface};
use support::{Reply, Rig, PROVIDER};
use wiremock::matchers::{body_string_contains, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn a_device_sign_in_shows_its_code_and_stores_the_token() {
    let rig = Rig::new(|_| Reply::Text("ok".into())).await;
    // Keys and tokens go to an owner-only file beside this configuration.
    let config_path = rig.data_dir.join("config.toml");
    std::env::set_var("STARLINGS_CONFIG", &config_path);
    std::env::set_var("STARLINGS_CREDENTIAL_STORE", "file");

    let idp = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/device"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "device_code": "dev-1", "user_code": "WXYZ-1234",
            "verification_uri": "https://idp.example/activate", "interval": 1, "expires_in": 60
        })))
        .mount(&idp)
        .await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .and(body_string_contains("device_code=dev-1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "access-1", "refresh_token": "refresh-1", "expires_in": 3600
        })))
        .mount(&idp)
        .await;
    std::fs::write(
        &config_path,
        format!(
            "llm_provider = \"{PROVIDER}\"\ndefault_model = \"scripted-model\"\ndata_dir = {:?}\nsetup_complete = true\n\n[api_keys]\n\n[auth.providers.mockidp]\nprovider = \"{PROVIDER}\"\nflow = \"device\"\nclient_id = \"client-1\"\nauthorize_url = \"{uri}/authorize\"\ntoken_url = \"{uri}/token\"\ndevice_url = \"{uri}/device\"\n",
            rig.data_dir.display().to_string(),
            uri = idp.uri()
        ),
    )
    .unwrap();
    let config = kernel::config::Config::try_load_from(&config_path).unwrap();
    let app = App::start(
        Arc::clone(&rig.kernel),
        rig.hub.clone(),
        config,
        config_path.clone(),
        Surface::Web,
    )
    .await
    .unwrap();

    let listed = app
        .call("sign_ins", json!({"provider": PROVIDER}), &|_| {})
        .await
        .unwrap();
    let entry = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == "mockidp")
        .unwrap_or_else(|| panic!("{listed}"));
    assert_eq!(entry["signed_in"], false);
    assert!(entry["refused"].is_null());

    let seen: Arc<Mutex<Vec<Value>>> = Arc::default();
    let record = Arc::clone(&seen);
    let result = app
        .call(
            "sign_in",
            json!({"name": "mockidp", "device": true}),
            &move |event| record.lock().unwrap().push(event),
        )
        .await
        .unwrap();
    assert!(
        result["message"].as_str().unwrap().contains("mockidp"),
        "{result}"
    );
    let events = seen.lock().unwrap().clone();
    assert_eq!(
        events,
        vec![
            json!({"sign_in": "device", "url": "https://idp.example/activate", "code": "WXYZ-1234", "opened": false})
        ]
    );
    // The page never receives the token; the store has it.
    assert!(!result.to_string().contains("access-1"));
    let listed = app
        .call("sign_ins", json!({"provider": PROVIDER}), &|_| {})
        .await
        .unwrap();
    assert!(listed
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry["name"] == "mockidp" && entry["signed_in"] == true));
    let unknown = app
        .call("sign_in", json!({"name": "nobody"}), &|_| {})
        .await
        .unwrap_err();
    assert!(unknown.contains("no sign-in named"), "{unknown}");
}
