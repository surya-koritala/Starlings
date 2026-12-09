//! Scripted terminal sessions of the full-screen chat: keys go in, the
//! frames come out through a virtual terminal, and every turn runs on the
//! real conversation hub and kernel against a scripted, streaming model.

mod support;

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kernel::conversation::TurnMode;
use serde_json::json;
use starlings_cli::chat::{run, Options, TermEvent};
use starlings_cli::commands::Chat;
use starlings_tui::chat::crossterm::event::KeyCode;
use starlings_tui::chat::render::Screen;
use starlings_tui::chat::{keys, Input, Key, Theme};
use support::{register_model, Reply, Rig, PROVIDER};
use tokio::sync::mpsc;

const WIDTH: u16 = 100;
const HEIGHT: u16 = 40;

#[derive(Clone)]
struct Shared(Arc<Mutex<Vec<u8>>>);

impl Write for Shared {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct Term {
    sender: mpsc::UnboundedSender<TermEvent>,
    output: Arc<Mutex<Vec<u8>>>,
    task: tokio::task::JoinHandle<std::io::Result<Chat>>,
}

fn chat_for(rig: &Rig) -> Chat {
    Chat {
        kernel: Arc::clone(&rig.kernel),
        hub: rig.hub.clone(),
        config: kernel::config::Config {
            data_dir: rig.data_dir.clone(),
            llm_provider: PROVIDER.into(),
            default_model: "scripted-model".into(),
            ..kernel::config::Config::default()
        },
        thread: rig.agent,
        provider: PROVIDER.into(),
        model: "scripted-model".into(),
        orchestrated: false,
        dry_run: false,
        workspace: Some(rig.workspace.clone()),
        voice: Default::default(),
        session: Default::default(),
    }
}

fn start(chat: Chat, history: Option<std::path::PathBuf>) -> Term {
    let (sender, receiver) = mpsc::unbounded_channel();
    let output = Arc::new(Mutex::new(Vec::new()));
    let mut writer = Shared(Arc::clone(&output));
    let task = tokio::spawn(async move {
        let options = Options {
            version: "test",
            mode: TurnMode::Direct,
            history,
            continue_run: false,
            theme: Theme::PLAIN,
        };
        run(chat, options, receiver, &mut writer, (WIDTH, HEIGHT)).await
    });
    Term {
        sender,
        output,
        task,
    }
}

impl Term {
    fn screen(&self) -> String {
        let mut screen = Screen::new(WIDTH, HEIGHT);
        screen.feed(&self.output.lock().unwrap());
        screen.text()
    }

    fn type_text(&self, text: &str) {
        for input in keys(text) {
            self.sender.send(Ok(input)).unwrap();
        }
    }

    fn key(&self, key: Key) {
        self.sender.send(Ok(Input::Key(key))).unwrap();
    }

    async fn wait_for(&self, needle: &str) -> String {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let screen = self.screen();
            if screen.contains(needle) {
                return screen;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the screen never showed {needle:?}:\n{screen}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Wait for the turn's footer (`✻ … tokens`), the `count`th one.
    async fn wait_turns(&self, count: usize) -> String {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let screen = self.screen();
            if screen.matches("  ✻ ").count() >= count {
                return screen;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "turn {count} never ended:\n{screen}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn quit(self) -> Chat {
        self.type_text("/quit\n");
        tokio::time::timeout(Duration::from_secs(20), self.task)
            .await
            .expect("the chat did not exit")
            .unwrap()
            .unwrap()
    }
}

#[tokio::test]
async fn a_turn_streams_text_and_shows_tool_calls_as_they_run() {
    let rig = Rig::new(|call| match call.tool_results.len() {
        0 => Reply::Tool("read_file", json!({"path": "README.md"})),
        _ => Reply::stream(0, &["The readme says ", "**kestrel**.\n", "Done."], 5),
    })
    .await;
    std::fs::write(rig.workspace.join("README.md"), "kestrel-fixture\n").unwrap();
    let term = start(chat_for(&rig), None);
    term.wait_for("/help commands").await;
    term.type_text("what is in the readme?\n");
    let screen = term.wait_turns(1).await;
    let lines: Vec<&str> = screen.lines().collect();
    let asked = lines
        .iter()
        .position(|line| *line == "› what is in the readme?")
        .unwrap_or_else(|| panic!("{screen}"));
    assert!(
        lines[asked + 1].starts_with("✓ read_file README.md"),
        "{screen}"
    );
    assert_eq!(lines[asked + 2], "  ⎿ kestrel-fixture", "{screen}");
    assert_eq!(lines[asked + 3], "", "{screen}");
    assert_eq!(lines[asked + 4], "● The readme says kestrel.", "{screen}");
    assert_eq!(lines[asked + 5], "  Done.", "{screen}");
    assert!(
        lines[asked + 6].starts_with("  ✻ ") && lines[asked + 6].contains("1 tool call(s)"),
        "{screen}"
    );
    // The status line shows the model and this conversation's tokens.
    let status = lines.last().unwrap();
    assert!(status.starts_with("scripted-model · "), "{status}");
    assert!(status.contains(" tok"), "{status}");
    let chat = term.quit().await;
    assert_eq!(chat.thread, rig.agent);
}

#[tokio::test]
async fn an_approval_takes_one_key_and_nothing_runs_on_a_denial() {
    let rig = Rig::with_profile("elevated", |call| match call.tool_results.len() {
        0 => Reply::Tool("delete_file", json!({"path": "a.txt"})),
        _ => Reply::Text("finished".into()),
    })
    .await;
    std::fs::write(rig.workspace.join("a.txt"), "keep me").unwrap();
    let term = start(chat_for(&rig), None);
    term.type_text("delete a.txt\n");
    let screen = term.wait_for("allow? y once").await;
    assert!(screen.contains("? delete_file a.txt"), "{screen}");
    // Enter and other keys answer nothing.
    term.key(Key::plain(KeyCode::Enter));
    term.type_text("x");
    term.key(Key::plain(KeyCode::Char('n')));
    let screen = term.wait_turns(1).await;
    assert!(screen.contains("→ denied"), "{screen}");
    assert!(rig.workspace.join("a.txt").exists());

    term.type_text("delete a.txt\n");
    term.wait_for("allow? y once").await;
    term.key(Key::plain(KeyCode::Char('y')));
    let screen = term.wait_turns(2).await;
    assert!(screen.contains("→ approved"), "{screen}");
    assert!(!rig.workspace.join("a.txt").exists());
    term.quit().await;
}

#[tokio::test]
async fn typing_while_the_agent_works_steers_the_running_turn() {
    let rig = Rig::new(|call| match call.tool_results.len() {
        0 => Reply::After(
            Duration::from_millis(600),
            Box::new(Reply::Tool("list_directory", json!({"path": "."}))),
        ),
        _ => Reply::Text(format!("heard: {}", call.prompt)),
    })
    .await;
    let term = start(chat_for(&rig), None);
    term.type_text("look around\n");
    term.wait_for("working").await;
    term.type_text("also check the tests\n");
    let screen = term.wait_turns(1).await;
    assert!(
        screen.contains("↳ the agent took: also check the tests"),
        "{screen}"
    );
    assert!(screen.contains("● heard: also check the tests"), "{screen}");
    term.quit().await;
}

#[tokio::test]
async fn escape_stops_a_turn_and_the_next_one_runs() {
    let rig = Rig::new(|call| {
        if call.prompt.contains("wait") {
            Reply::Hold("thinking about it".into())
        } else {
            Reply::Text("ready".into())
        }
    })
    .await;
    let term = start(chat_for(&rig), None);
    term.type_text("wait for me\n");
    term.wait_for("thinking about it").await;
    term.key(Key::plain(KeyCode::Esc));
    let screen = term.wait_turns(1).await;
    assert!(screen.contains("✻ interrupted"), "{screen}");
    term.type_text("are you there?\n");
    let screen = term.wait_turns(2).await;
    assert!(screen.contains("● ready"), "{screen}");
    term.quit().await;
}

#[tokio::test]
async fn compressing_after_an_interrupted_turn_still_summarises() {
    let rig = Rig::new(|call| {
        if call.prompt.contains("wait") {
            Reply::Hold("thinking".into())
        } else {
            Reply::Text("Summary: said hello.".into())
        }
    })
    .await;
    let term = start(chat_for(&rig), None);
    term.type_text("hello\n");
    term.wait_turns(1).await;
    term.type_text("wait for me\n");
    term.wait_for("thinking").await;
    term.key(Key::plain(KeyCode::Esc));
    term.wait_turns(2).await;
    term.type_text("/compress\n");
    let screen = term.wait_for("context compacted").await;
    assert!(screen.contains("older message(s) summarised"), "{screen}");
    term.quit().await;
}

#[tokio::test]
async fn a_multiline_paste_is_sent_whole() {
    let rig =
        Rig::new(|call| Reply::Text(format!("got {} lines", call.prompt.lines().count()))).await;
    let term = start(chat_for(&rig), None);
    term.type_text("review this:");
    term.key(Key::alt(KeyCode::Enter));
    let pasted: String = (0..30)
        .map(|line| format!("fn line_{line}() {{}}\r\n"))
        .collect();
    term.sender.send(Ok(Input::Paste(pasted))).unwrap();
    term.wait_for("[pasted text #1 · 30 lines]").await;
    term.type_text("\n");
    let screen = term.wait_turns(1).await;
    assert!(screen.contains("● got 31 lines"), "{screen}");
    let prompt = rig.recorder.prompts.lock().unwrap()[0].clone();
    assert!(
        prompt.starts_with("review this:\nfn line_0() {}\nfn line_1() {}"),
        "{prompt}"
    );
    term.quit().await;
}

#[tokio::test]
async fn slash_commands_report_switch_models_retry_and_resume() {
    let counter = Arc::new(Mutex::new(0));
    let rig = {
        let counter = Arc::clone(&counter);
        Rig::new(move |_| {
            let mut count = counter.lock().unwrap();
            *count += 1;
            Reply::Text(format!("answer {count}"))
        })
        .await
    };
    let large = register_model(&rig.kernel, "scripted-large", "large-model", |call| {
        Reply::Text(format!("large saw {} messages", call.transcript.len()))
    });
    let history = rig.data_dir.join("input_history");
    let term = start(chat_for(&rig), Some(history.clone()));

    term.type_text("/cost\n");
    term.wait_for("No usage in this conversation yet.").await;
    term.type_text("first question\n");
    term.wait_turns(1).await;
    term.type_text("/status\n");
    let screen = term.wait_for("  conversation  ").await;
    assert!(
        screen.contains("model         scripted-model (provider scripted)"),
        "{screen}"
    );
    assert!(
        screen.contains("  context       1000 prompt tokens of a 200000-token window"),
        "{screen}"
    );
    term.type_text("/cost\n");
    let screen = term.wait_for("  total ").await;
    assert!(screen.contains("scripted-model"), "{screen}");
    term.type_text("/memory\n");
    term.wait_for("No memory entries yet.").await;
    term.type_text("/skills\n");
    term.wait_for("No skills apply to this conversation.").await;

    // /retry takes the exchange back and asks it again.
    term.type_text("/retry\n");
    let screen = term.wait_turns(2).await;
    assert!(screen.contains("● answer 2"), "{screen}");
    let transcript = rig
        .recorder
        .transcripts
        .lock()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert_eq!(
        transcript
            .iter()
            .filter(|(role, text)| role == "user" && text == "first question")
            .count(),
        1,
        "{transcript:?}"
    );
    assert!(
        !transcript.iter().any(|(_, text)| text == "answer 1"),
        "{transcript:?}"
    );

    // /model is the session's model switch: the scripted provider has no
    // models to list, so it says how to switch. The kernel's switch moves
    // the conversation to another model, history and all.
    term.type_text("/model\n");
    term.wait_for("/model PROVIDER:MODEL").await;
    rig.kernel
        .set_agent_provider(rig.agent, &"scripted-large".to_string())
        .unwrap();
    term.type_text("second question\n");
    let screen = term.wait_turns(3).await;
    assert!(screen.contains("● large saw"), "{screen}");
    assert_eq!(large.models.lock().unwrap().as_slice(), ["large-model"]);
    let seen = large.transcripts.lock().unwrap()[0].clone();
    assert!(seen.iter().any(|(_, text)| text == "answer 2"), "{seen:?}");

    // /clear starts over; /resume picks the earlier conversation back up.
    term.type_text("/clear\n");
    term.wait_for("── new conversation").await;
    term.type_text("/resume\n");
    let screen = term.wait_for("Resume a conversation").await;
    assert!(screen.contains("first question"), "{screen}");
    term.type_text("first");
    term.key(Key::plain(KeyCode::Enter));
    let screen = term
        .wait_for(&format!("── conversation {}", &rig.agent.to_string()[..8]))
        .await;
    assert!(screen.contains("Resumed "), "{screen}");
    let chat = term.quit().await;
    assert_eq!(chat.thread, rig.agent);

    // What was typed is remembered for the next session.
    let remembered = std::fs::read_to_string(&history).unwrap();
    assert!(remembered.contains("\"first question\""), "{remembered}");
    assert!(remembered.contains("\"/retry\""), "{remembered}");
}

#[tokio::test]
async fn the_goal_the_queue_and_shell_commands_drive_turns() {
    let rig = Rig::new(|call| {
        if call.prompt.contains("reach the summit") {
            // The goal's first turn works; its next one finishes.
            return if call.transcript.iter().any(|(_, text)| text == "climbing") {
                Reply::Text("GOAL ACHIEVED\nat the top".into())
            } else {
                Reply::Text("climbing".into())
            };
        }
        if call.prompt.contains("slow question") {
            return Reply::After(
                Duration::from_millis(600),
                Box::new(Reply::Text("slow done".into())),
            );
        }
        Reply::Text(format!("saw {}", call.prompt.lines().last().unwrap_or("")))
    })
    .await;
    let term = start(chat_for(&rig), None);

    // A goal runs turn after turn until the agent says it is reached.
    term.type_text("/goal reach the summit\n");
    let screen = term.wait_for("Goal achieved after").await;
    assert!(screen.contains("● climbing"), "{screen}");
    assert_eq!(rig.recorder.prompts.lock().unwrap().len(), 2);

    // `!command` output is shown, and goes to the agent with the next message.
    term.type_text("!echo shell-output-42\n");
    term.wait_for("shell-output-42").await;

    // A prompt queued during a turn runs when it ends.
    term.type_text("slow question\n");
    term.wait_for("slow question").await;
    term.type_text("/queue queued prompt\n");
    let screen = term.wait_for("● saw queued prompt").await;
    assert!(screen.contains("● slow done"), "{screen}");
    let prompts = rig.recorder.prompts.lock().unwrap().clone();
    assert!(
        prompts[2].contains("shell-output-42") && prompts[2].contains("slow question"),
        "{prompts:?}"
    );
    assert!(prompts[3].ends_with("queued prompt"), "{prompts:?}");

    // The conversation gets a title and is saved to a file.
    term.type_text("/title Summit work\n");
    term.wait_for("Title: Summit work").await;
    term.type_text("/save notes.md\n");
    term.wait_for("Saved ").await;
    let saved = std::fs::read_to_string(rig.workspace.join("notes.md")).unwrap();
    assert!(
        saved.contains("slow question") && saved.contains("slow done"),
        "{saved}"
    );

    // A feature this build lacks says so.
    term.type_text("/voice on\n");
    term.wait_for("voice is not available in this build").await;

    // A shell command's escape sequences are shown inert: the screen is
    // not cleared.
    term.type_text("!printf '\\033[2J\\033[Hwiped'\n");
    let screen = term.wait_for("wiped").await;
    assert!(screen.contains("Title: Summit work"), "{screen}");
    term.quit().await;
}

#[tokio::test]
async fn the_agents_overlay_is_a_tree_with_controls_per_agent() {
    let rig = Rig::new(|_| Reply::Text("hello there".into())).await;
    let child = rig
        .kernel
        .spawn_supervised_agent(
            rig.agent,
            kernel::supervisor::SubagentSpec {
                name: "helper".into(),
                task: "look around".into(),
                read_only: true,
                drop_capabilities: Vec::new(),
                private_workspace: false,
                llm_provider: None,
            },
        )
        .await
        .unwrap();
    let child_id: String = child.to_string().chars().take(8).collect();
    let term = start(chat_for(&rig), None);
    term.type_text("first question\n");
    term.wait_turns(1).await;

    // The overlay: this conversation with its sub-agent under it.
    term.type_text("/agents\n");
    let screen = term.wait_for("Agents (Enter for its controls)").await;
    assert!(screen.contains("this conversation"), "{screen}");
    assert!(screen.contains(&format!("└ {child_id} helper")), "{screen}");
    // Its controls; `open` shows its messages, `stop` ends it.
    term.key(Key::plain(KeyCode::Down));
    term.key(Key::plain(KeyCode::Enter));
    let screen = term.wait_for("go on").await;
    assert!(screen.contains("end it at once"), "{screen}");
    term.type_text("stop");
    term.key(Key::plain(KeyCode::Enter));
    term.wait_for(&format!("{child_id} helper: stopped")).await;
    // This conversation cannot be stopped from here.
    let own: String = rig.agent.to_string().chars().take(8).collect();
    term.type_text(&format!("/agents stop {own}\n"));
    term.wait_for("This is the conversation itself").await;
    term.type_text(&format!("/agents show {own}\n"));
    term.wait_for("● hello there").await;
    term.quit().await;
}

#[tokio::test]
async fn the_line_repl_streams_the_answer_as_it_arrives() {
    use starlings_cli::session::{run_turn, Terminal};
    let rig = Rig::new(|_| Reply::stream(0, &["one ", "two ", "three"], 5)).await;
    let mut text = Vec::new();
    let mut out = Vec::new();
    let mut progress = Vec::new();
    let mut read_line = |_: &str| None;
    let report = {
        let mut terminal = Terminal {
            read_line: Some(&mut read_line),
            out: &mut out,
            progress: &mut progress,
            interrupt: Arc::new(tokio::sync::Notify::new()),
            events: None,
            stream_text: Some(&mut text),
        };
        run_turn(
            &rig.hub,
            rig.agent,
            "count",
            TurnMode::Direct,
            &mut terminal,
        )
        .await
        .unwrap()
    };
    assert!(report.streamed);
    assert_eq!(String::from_utf8(text).unwrap(), "one two three\n");
}

#[tokio::test]
async fn the_line_repl_prints_escape_sequences_as_inert_text() {
    use starlings_cli::session::{run_turn, Terminal};
    let rig =
        Rig::new(|_| Reply::stream(0, &["safe \x1b[2J\x1b[H", "\x1b]0;title\x07 done"], 1)).await;
    let mut text = Vec::new();
    let mut out = Vec::new();
    let mut progress = Vec::new();
    let mut read_line = |_: &str| None;
    {
        let mut terminal = Terminal {
            read_line: Some(&mut read_line),
            out: &mut out,
            progress: &mut progress,
            interrupt: Arc::new(tokio::sync::Notify::new()),
            events: None,
            stream_text: Some(&mut text),
        };
        run_turn(&rig.hub, rig.agent, "go", TurnMode::Direct, &mut terminal)
            .await
            .unwrap();
    }
    let text = String::from_utf8(text).unwrap();
    assert_eq!(text, "safe ␛[2J␛[H␛]0;title␇ done\n");
}
