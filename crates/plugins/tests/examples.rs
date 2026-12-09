//! The example plugins in `examples/plugins/`: one per kind. Every manifest
//! loads and scans clean, the directory reads as an index, and each program
//! answers this crate's adapters over standard input and output (when
//! `python3` is installed; otherwise that part prints `SKIP`).

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

use kernel::connector::{LlmProviderAdapter, StandardMessage};
use plugins::host::{run_command, CommandResult, PluginChannel};
use plugins::index::Index;
use plugins::manifest::PluginManifest;
use plugins::scan::{scan_tree, Severity};
use plugins::PluginKind;
use serde_json::{json, Value};

fn examples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/plugins")
}

/// A plugin program on pipes, without the sandbox: the adapters' side of
/// the protocol is what is under test here.
struct Pipe(Mutex<(Child, ChildStdin, BufReader<ChildStdout>, u64)>);

impl Pipe {
    fn start(directory: &Path) -> Option<Self> {
        let mut child = Command::new("python3")
            .arg(directory.join("main.py"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .ok()?;
        let stdin = child.stdin.take()?;
        let stdout = BufReader::new(child.stdout.take()?);
        Some(Self(Mutex::new((child, stdin, stdout, 0))))
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        let _ = self.0.lock().unwrap().0.kill();
    }
}

#[async_trait::async_trait]
impl PluginChannel for Pipe {
    async fn request(
        &self,
        method: &str,
        params: Value,
        _: Option<Duration>,
    ) -> Result<Value, String> {
        let mut guard = self.0.lock().unwrap();
        let (_, stdin, stdout, id) = &mut *guard;
        *id += 1;
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc": "2.0", "id": *id, "method": method, "params": params})
        )
        .map_err(|error| error.to_string())?;
        let mut line = String::new();
        stdout
            .read_line(&mut line)
            .map_err(|error| error.to_string())?;
        let reply: Value = serde_json::from_str(&line).map_err(|error| error.to_string())?;
        match reply.get("error") {
            Some(error) => Err(error.to_string()),
            None => Ok(reply["result"].clone()),
        }
    }
}

fn manifest(name: &str) -> PluginManifest {
    PluginManifest::load(&examples().join(name)).unwrap()
}

#[test]
fn there_is_one_clean_example_of_every_kind() {
    let index = Index::from_layout(&examples());
    assert_eq!(index.plugins.len(), 8, "{:?}", index.plugins);
    for kind in [
        PluginKind::Tools,
        PluginKind::Commands,
        PluginKind::Hooks,
        PluginKind::Provider,
        PluginKind::Platform,
        PluginKind::Memory,
        PluginKind::Voice,
        PluginKind::Skills,
    ] {
        assert!(
            index
                .plugins
                .iter()
                .any(|plugin| plugin.kinds.contains(&kind)),
            "no example of {kind:?}"
        );
    }
    for plugin in &index.plugins {
        let report = scan_tree(&examples().join(&plugin.source)).unwrap();
        assert_eq!(
            report.verdict,
            Severity::Safe,
            "{}: {:?}",
            plugin.name,
            report.lines()
        );
    }
    assert!(Index::from_layout(&examples().join("writing-kit"))
        .skills
        .iter()
        .any(|skill| skill.name == "tighten-prose"));
}

#[tokio::test]
async fn the_example_programs_answer_the_adapters() {
    let Some(tools) = Pipe::start(&examples().join("word-count")) else {
        println!("SKIP example programs: python3 is not installed");
        return;
    };
    let listed = tools.request("tools/list", json!({}), None).await.unwrap();
    assert_eq!(listed["tools"][0]["name"], "count_words");
    let counted = tools
        .request(
            "tools/call",
            json!({"name": "count_words", "arguments": {"text": "one two\nthree"}}),
            None,
        )
        .await
        .unwrap();
    assert!(counted["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("\"words\": 3"));

    let standup = manifest("standup");
    match run_command(&standup.commands[0], "release week", None)
        .await
        .unwrap()
    {
        CommandResult::Prompt(prompt) => assert!(prompt.ends_with("release week")),
        other => panic!("{other:?}"),
    }

    let model = manifest("echo-model");
    let channel = std::sync::Arc::new(Pipe::start(&examples().join("echo-model")).unwrap());
    let provider = plugins::provider::PluginProvider::new(&model, "echo-1", channel).unwrap();
    let reply = provider
        .create_session()
        .await
        .unwrap()
        .send(vec![StandardMessage::user("hello")])
        .await
        .unwrap();
    assert_eq!(reply.content, "echo: hello");

    let memory = plugins::memory::build(
        &plugins::memory::MemorySettings {
            provider: "plugin:recall-notes".into(),
            ..Default::default()
        },
        Path::new("."),
        |_| {
            Ok(std::sync::Arc::new(
                Pipe::start(&examples().join("recall-notes")).unwrap(),
            ))
        },
    )
    .unwrap()
    .unwrap();
    memory
        .sync_turn("s", "the deploy window is Thursday", "Noted.")
        .await
        .unwrap();
    let recalled = memory.prefetch("s", "when is the deploy").await.unwrap();
    assert!(recalled.unwrap().contains("Thursday"));
    assert_eq!(memory.prefetch("s", "unrelated words").await.unwrap(), None);

    let problems = plugins::voice::register([&manifest("beep-voice")], |_| {
        Ok(std::sync::Arc::new(
            Pipe::start(&examples().join("beep-voice")).unwrap(),
        ))
    });
    assert!(problems.is_empty(), "{problems:?}");
    let mut voice = kernel::drivers::sound::VoiceSettings::default();
    voice.tts.provider = Some("plugin:beep-voice".into());
    voice.stt.provider = Some("plugin:beep-voice".into());
    let (audio, _) = kernel::drivers::sound::speak(
        &voice,
        &kernel::drivers::DirectHttp,
        "two words",
        &Default::default(),
        false,
    )
    .await
    .unwrap();
    assert_eq!(
        audio.duration_ms(),
        Some(375),
        "a beep and a pause per word"
    );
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
    assert_eq!(heard.text, "a recording of 0.4 seconds");

    let chat = Pipe::start(&examples().join("loopback-chat")).unwrap();
    chat.request(
        "starlings/platform/send",
        json!({"chat": "echo", "text": "hi"}),
        None,
    )
    .await
    .unwrap();
    let polled = chat
        .request("starlings/platform/poll", json!({}), None)
        .await
        .unwrap();
    assert_eq!(polled["events"][0]["text"], "hi");

    let hook = |event: Value| {
        let mut child = Command::new("python3")
            .arg(examples().join("no-force-push/hook.py"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(event.to_string().as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let push = |args: Value| json!({"event": "pre_tool_use", "tool": "run_command", "arguments": {"command": "git", "args": args}});
    assert_eq!(hook(push(json!(["push", "--force"])))["decision"], "deny");
    assert_eq!(hook(push(json!(["push"])))["decision"], "allow");
    assert_eq!(manifest("no-force-push").hooks.len(), 2);
}

#[test]
fn the_published_index_matches_the_examples_it_lists() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let index = Index::parse(
        &std::fs::read_to_string(root.join("index.json")).unwrap(),
        false,
    )
    .unwrap();
    assert!(index.repository.is_some());
    assert_eq!(index.plugins.len(), 10);
    assert!(index.skills.len() >= 180, "{}", index.skills.len());
    for entry in &index.plugins {
        let manifest = PluginManifest::load(&root.join(&entry.source)).unwrap();
        assert_eq!(
            (
                &manifest.name,
                &manifest.version,
                &manifest.kinds,
                &manifest.description
            ),
            (
                &entry.name,
                &entry.version,
                &entry.kinds,
                &entry.description
            ),
            "{}",
            entry.source
        );
    }
    for skill in &index.skills {
        let bundle = kernel::skills::SkillBundle::from_dir(root.join(&skill.source)).unwrap();
        assert_eq!(bundle.manifest.name, skill.name);
    }
}
