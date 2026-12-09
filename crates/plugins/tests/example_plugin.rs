//! The example plugin program, installed from a directory and started by the
//! kernel in the process sandbox: its tool goes through the syscall gate,
//! and its slash command, model provider, chat platform, memory provider and
//! voice provider answer over the same standard input and output.
//!
//! Where the platform's sandbox is missing the test prints `SKIP` and
//! returns, unless `STARLINGS_REQUIRE_NATIVE_SANDBOX` is set.

use std::sync::Arc;

use kernel::connector::{LlmProviderAdapter, StandardMessage};
use kernel::process_sandbox::ProcessSandboxSettings;
use kernel::resources::ResourceBroker;
use kernel::tools::ApprovalPolicy;
use kernel::{AgentConfig, AgentKernelImpl, Priority};
use plugins::grant::{Grant, SecurityMode};
use plugins::host::{run_command, CommandResult, Loaded, McpChannel};
use plugins::scan::ScanMode;
use plugins::source::Location;
use plugins::{PluginChannel, PluginSettings};
use serde_json::json;

const EXAMPLE: &str = env!("CARGO_BIN_EXE_starlings-plugin-example");

fn sandbox_available() -> bool {
    match kernel::process_sandbox::availability(&ProcessSandboxSettings::default()) {
        Ok(_) => true,
        Err(reason) if std::env::var_os("STARLINGS_REQUIRE_NATIVE_SANDBOX").is_some() => {
            panic!("the native process sandbox is required here: {reason}")
        }
        Err(reason) => {
            println!("SKIP example plugin: {reason}");
            false
        }
    }
}

#[tokio::test]
async fn the_example_plugin_serves_every_kind_from_the_sandbox() {
    if !sandbox_available() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("example");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(
        source.join("plugin.toml"),
        format!(
            r#"name = "example"
version = "1.0.0"
description = "Every kind at once"
[run]
command = "{EXAMPLE}"
readonly_paths = ["{}"]
[[commands]]
name = "shout"
description = "upper-case the text"
[provider]
models = ["echo-1"]
tools = true
[platform]
edits = true
[memory]
[voice]
"#,
            std::path::Path::new(EXAMPLE).parent().unwrap().display()
        ),
    )
    .unwrap();

    let settings = PluginSettings {
        dir: Some(temp.path().join("installed")),
        ..Default::default()
    };
    let store = settings.store();
    store
        .install(&Location::Path(source), true, ScanMode::Warn, false)
        .unwrap();
    // The program lives in the build directory, outside the plugin's own:
    // the user grants it explicitly, as `--grant-path` does.
    let requested = Grant::requested(&store.manifest("example").unwrap());
    let explicit = Grant {
        readonly_paths: requested.readonly_paths.clone(),
        ..Grant::default()
    };
    store
        .set_grant(
            "example",
            Grant::at_install(&requested, SecurityMode::Open, &explicit),
        )
        .unwrap();

    let mut config = kernel::config::Config::default();
    let mut loaded = Loaded::from_settings(&settings);
    assert!(
        loaded.apply(&mut config).is_empty(),
        "{:?}",
        loaded.problems
    );
    let manifest = loaded.plugin("example").unwrap().clone();
    let kernel = AgentKernelImpl::new().unwrap();
    kernel.configure_mcp(config.mcp.clone()).unwrap();

    // Tools: an ordinary MCP tool behind the gate.
    let agent = kernel
        .create_agent_full(AgentConfig {
            name: "plugin-user".into(),
            task: "use plugin tools".into(),
            llm_provider: "test".into(),
            permission_profile: "standard".into(),
            priority: Priority::default(),
            sandbox_config: None,
        })
        .await
        .unwrap()
        .id;
    for status in kernel.connect_mcp_servers().await {
        assert!(status.last_error.is_none(), "{status:?}");
    }
    let arguments = json!({"text": "hello from the sandbox"});
    let _ = kernel.approve_tool_call(
        agent,
        "mcp__example__echo",
        &arguments,
        ApprovalPolicy::User,
    );
    let (prepared, _slot) = kernel
        .tool_registry
        .authorize_and_acquire_call(
            &kernel.syscall_gate,
            agent,
            "mcp__example__echo",
            &arguments,
        )
        .await
        .unwrap();
    let response = kernel
        .resource_broker
        .execute(prepared.request)
        .await
        .unwrap();
    assert!(response.success, "{response:?}");
    assert!(response.data.to_string().contains("hello from the sandbox"));

    let channel: Arc<dyn PluginChannel> = McpChannel::new(kernel.mcp().clone(), "example");

    // A slash command answered by the program.
    let command = &manifest.commands[0];
    match run_command(command, "quiet words", Some(channel.as_ref()))
        .await
        .unwrap()
    {
        CommandResult::Text(text) => assert_eq!(text, "QUIET WORDS"),
        other => panic!("{other:?}"),
    }

    // A model provider.
    let provider =
        plugins::provider::PluginProvider::new(&manifest, "echo-1", channel.clone()).unwrap();
    let session = provider.create_session().await.unwrap();
    let reply = session
        .send(vec![StandardMessage::user("are you there")])
        .await
        .unwrap();
    assert_eq!(reply.content, "echo: are you there");

    // A memory provider.
    let memory = plugins::memory::build(
        &plugins::memory::MemorySettings {
            provider: "plugin:example".into(),
            ..Default::default()
        },
        temp.path(),
        |_| Ok(channel.clone()),
    )
    .unwrap()
    .unwrap();
    memory
        .sync_turn("s1", "my favourite colour is teal", "Noted.")
        .await
        .unwrap();
    let recalled = memory
        .prefetch("s1", "which colour")
        .await
        .unwrap()
        .unwrap();
    assert!(recalled.contains("teal"), "{recalled}");

    // A voice provider: what it speaks it transcribes back.
    let problems = plugins::voice::register([&manifest], |_| Ok(channel.clone()));
    assert!(problems.is_empty(), "{problems:?}");
    let mut voice = kernel::drivers::sound::VoiceSettings::default();
    voice.tts.provider = Some("plugin:example".into());
    voice.stt.provider = Some("plugin:example".into());
    let (audio, _) = kernel::drivers::sound::speak(
        &voice,
        &kernel::drivers::DirectHttp,
        "testing one two",
        &Default::default(),
        false,
    )
    .await
    .unwrap();
    let heard = kernel::drivers::sound::transcribe(
        &voice,
        &kernel::drivers::DirectHttp,
        &audio.bytes,
        "reply.wav",
        &Default::default(),
        None,
    )
    .await
    .unwrap();
    assert_eq!(heard.text, "testing one two");

    // A chat platform: what is sent comes back as an incoming message.
    let sent = channel
        .request(
            "starlings/platform/send",
            json!({"chat": "c1", "text": "ping"}),
            None,
        )
        .await
        .unwrap();
    assert_eq!(sent["id"], "m1");
    let polled = channel
        .request("starlings/platform/poll", json!({}), None)
        .await
        .unwrap();
    assert_eq!(polled["events"][0]["text"], "pong");
}
