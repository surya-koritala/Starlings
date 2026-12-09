//! Commands only the desktop app runs: an SSH tunnel to a server elsewhere
//! (here through a stand-in `ssh` that listens where `-L` says).

mod support;

use std::sync::Arc;

use serde_json::json;
use starlings_cli::app::{App, Surface};
use support::{Reply, Rig, PROVIDER};

async fn app(rig: &Rig, surface: Surface) -> Arc<App> {
    let config = kernel::config::Config {
        data_dir: rig.data_dir.clone(),
        llm_provider: PROVIDER.into(),
        default_model: "scripted-model".into(),
        setup_complete: true,
        ..kernel::config::Config::default()
    };
    App::start(
        Arc::clone(&rig.kernel),
        rig.hub.clone(),
        config,
        rig.data_dir.join("config.toml"),
        surface,
    )
    .await
    .unwrap()
}

#[cfg(unix)]
#[tokio::test]
async fn an_ssh_tunnel_opens_reports_and_stops() {
    use std::os::unix::fs::PermissionsExt;
    let rig = Rig::new(|_| Reply::Text("ok".into())).await;
    let fake = rig.data_dir.join("fake-ssh");
    std::fs::write(
        &fake,
        "#!/usr/bin/env python3\nimport socket, sys, time\nforward = sys.argv[sys.argv.index('-L') + 1]\nassert sys.argv[-2] == '--', sys.argv\nport = int(forward.split(':')[0])\ns = socket.socket(); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)\ns.bind(('127.0.0.1', port)); s.listen(8)\nwhile True:\n    c, _ = s.accept(); c.close()\n",
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::env::set_var("STARLINGS_SSH", &fake);

    let web = app(&rig, Surface::Web).await;
    let refused = web
        .call("ssh_tunnel_start", json!({"host": "box"}), &|_| {})
        .await
        .unwrap_err();
    assert!(refused.contains("desktop app"), "{refused}");

    let desktop = app(&rig, Surface::Desktop).await;
    let bad = desktop
        .call(
            "ssh_tunnel_start",
            json!({"host": "-oProxyCommand=x"}),
            &|_| {},
        )
        .await
        .unwrap_err();
    assert!(bad.contains("not an SSH destination"), "{bad}");

    let opened = desktop
        .call(
            "ssh_tunnel_start",
            json!({"host": "ada@box", "remote_port": 7780}),
            &|_| {},
        )
        .await
        .unwrap();
    let url = opened["url"].as_str().unwrap().to_string();
    assert!(url.starts_with("http://127.0.0.1:"), "{opened}");
    let status = desktop
        .call("ssh_tunnel", json!({}), &|_| {})
        .await
        .unwrap();
    assert_eq!(status["url"], url);
    assert_eq!(status["host"], "ada@box");
    assert_eq!(
        desktop
            .call("ssh_tunnel_stop", json!({}), &|_| {})
            .await
            .unwrap(),
        json!(true)
    );
    assert!(desktop
        .call("ssh_tunnel", json!({}), &|_| {})
        .await
        .unwrap()
        .is_null());
}
