use super::*;
use starlings_sdk::{SessionRuleOffer, SessionRuleRequest, TimeoutPolicy};

const COMMANDS: &[(&str, &str)] = &[
    ("/help", "show commands"),
    ("/model [PROVIDER:]MODEL", "show or switch the model"),
    ("/memory", "what the agent remembers"),
    ("/resume [ID]", "resume a conversation"),
    ("/retry", "ask again"),
];

fn view() -> ChatView {
    let mut view = ChatView::new("thread-1", COMMANDS);
    view.status = StatusInfo {
        model: "haiku".into(),
        tokens: 1_234,
        cost: Some((0.0042, true)),
        context: Some((20_000, 200_000)),
        ..StatusInfo::default()
    };
    view
}

fn type_text(view: &mut ChatView, text: &str) -> Option<ChatAction> {
    let now = Instant::now();
    let mut last = None;
    for input in keys(text) {
        last = view.on_input(input, now);
    }
    last
}

fn item(view: &mut ChatView, item: TurnItem) {
    view.apply(
        ChatUpdate::Turn(Box::new(TurnEvent::Item(item))),
        Instant::now(),
    );
}

fn texts(lines: &[StyledLine]) -> Vec<String> {
    lines.iter().map(StyledLine::text).collect()
}

fn started(view: &mut ChatView, text: &str) {
    assert_eq!(
        type_text(view, &format!("{text}\n")),
        Some(ChatAction::Submit(text.into()))
    );
    view.apply(
        ChatUpdate::TurnOpened {
            turn_id: "turn-1".into(),
        },
        Instant::now(),
    );
}

fn request(body: ServerRequestBody) -> ServerRequest {
    ServerRequest {
        request_id: "req-1".into(),
        thread_id: "thread-1".into(),
        turn_id: "turn-1".into(),
        created_at: "2026-01-01T00:00:00Z".into(),
        timeout_ms: 1000,
        on_timeout: TimeoutPolicy::Deny,
        body,
    }
}

fn approval(offer: Option<SessionRuleOffer>) -> ServerRequest {
    request(ServerRequestBody::ToolApproval {
        call_id: "c1".into(),
        tool: "run_command".into(),
        arguments_summary: r#"{"command":"git","args":["status"]}"#.into(),
        arguments_digest: "sha256:1".into(),
        action: Some("exec".into()),
        policy: "user".into(),
        origin: None,
        session_rule: offer,
    })
}

#[test]
fn streamed_text_is_committed_line_by_line_and_the_rest_stays_live() {
    let mut view = view();
    started(&mut view, "explain");
    let frame = view.frame(60, Instant::now());
    assert_eq!(texts(&frame.commit), ["", "› explain"]);
    item(
        &mut view,
        TurnItem::AgentMessageDelta {
            delta: "# Plan\nFirst `step` is".into(),
        },
    );
    let frame = view.frame(60, Instant::now());
    assert_eq!(texts(&frame.commit), ["", "● Plan"]);
    assert!(texts(&frame.live).contains(&"  First step is".to_string()));
    item(
        &mut view,
        TurnItem::AgentMessageDelta {
            delta: " done\n- a\n".into(),
        },
    );
    item(
        &mut view,
        TurnItem::AgentMessage {
            content: "# Plan\nFirst `step` is done\n- a\n".into(),
        },
    );
    let frame = view.frame(60, Instant::now());
    assert_eq!(texts(&frame.commit), ["  First step is done", "  • a"]);
    // The complete message repeats the streamed text: shown once.
    assert!(!texts(&frame.live).iter().any(|line| line.contains("First")));
}

#[test]
fn a_running_tool_is_live_and_its_result_is_committed() {
    let mut view = view();
    started(&mut view, "read it");
    view.frame(80, Instant::now());
    item(
        &mut view,
        TurnItem::ToolCallStarted {
            call_id: "c1".into(),
            name: "read_file".into(),
            arguments: r#"{"path":"README.md"}"#.into(),
            read_only: Some(true),
        },
    );
    let frame = view.frame(80, Instant::now());
    assert!(frame.commit.is_empty());
    assert!(texts(&frame.live)
        .iter()
        .any(|line| line.contains("read_file README.md")));
    item(
        &mut view,
        TurnItem::ToolCallCompleted {
            call_id: "c1".into(),
            name: "read_file".into(),
            decision: "allowed".into(),
            reason: None,
            duration_ms: 12,
            result_preview: "line one\nline two\nline three\nline four\nline five\nline six".into(),
            arguments_digest: String::new(),
            result_digest: String::new(),
            error: None,
        },
    );
    let frame = view.frame(80, Instant::now());
    assert_eq!(
        texts(&frame.commit),
        [
            "✓ read_file README.md  12 ms",
            "  ⎿ line one",
            "    line two",
            "    line three",
            "    line four",
            "    … 2 more line(s)",
        ]
    );
    assert!(!texts(&frame.live)
        .iter()
        .any(|line| line.contains("read_file")));
    item(
        &mut view,
        TurnItem::ToolCallCompleted {
            call_id: "c2".into(),
            name: "run_command".into(),
            decision: "denied".into(),
            reason: Some("approval required".into()),
            duration_ms: 0,
            result_preview: String::new(),
            arguments_digest: String::new(),
            result_digest: String::new(),
            error: None,
        },
    );
    let frame = view.frame(80, Instant::now());
    assert_eq!(
        texts(&frame.commit),
        ["✗ run_command", "  ⎿ denied: approval required"]
    );
}

#[test]
fn an_approval_is_one_key_and_never_enter() {
    let offer = SessionRuleOffer {
        kind: "command_prefix".into(),
        suggested: vec!["git".into(), "status".into()],
    };
    let mut view = view();
    started(&mut view, "status");
    view.apply(
        ChatUpdate::Turn(Box::new(TurnEvent::Request(approval(Some(offer))))),
        Instant::now(),
    );
    let frame = view.frame(100, Instant::now());
    assert!(texts(&frame.commit).iter().any(
        |line| line.contains("run_command git status") && line.contains("needs your approval")
    ));
    let prompt = texts(&frame.live).join("\n");
    assert!(
        prompt.contains(
            "y once  s this session (commands starting `git status`)  a always (this exact call, here)  n deny"
        ),
        "{prompt}"
    );
    let now = Instant::now();
    for key in [KeyCode::Enter, KeyCode::Char('x'), KeyCode::Char(' ')] {
        assert_eq!(view.on_input(Input::Key(Key::plain(key)), now), None);
    }
    assert_eq!(
        view.on_input(Input::Key(Key::plain(KeyCode::Char('s'))), now),
        Some(ChatAction::Answer {
            request_id: "req-1".into(),
            answer: ServerRequestAnswer::ApproveSession {
                rule: SessionRuleRequest {
                    command_prefix: Some(vec!["git".into(), "status".into()]),
                    ..SessionRuleRequest::default()
                },
                approved_by: String::new(),
            },
        })
    );
    // One answer per request until it is refused or resolved.
    assert_eq!(
        view.on_input(Input::Key(Key::plain(KeyCode::Char('y'))), now),
        None
    );
    view.apply(ChatUpdate::AnswerRefused("no".into()), now);
    assert_eq!(
        view.on_input(Input::Key(Key::plain(KeyCode::Esc)), now),
        Some(ChatAction::Answer {
            request_id: "req-1".into(),
            answer: ServerRequestAnswer::Deny { reason: None },
        })
    );
    item(
        &mut view,
        TurnItem::ServerRequestResolved {
            request_id: "req-1".into(),
            resolution: "denied".into(),
        },
    );
    assert!(texts(&view.frame(100, now).commit).contains(&"    → denied".to_string()));
    // Without an offer, `s` does nothing.
    view.apply(
        ChatUpdate::Turn(Box::new(TurnEvent::Request(approval(None)))),
        now,
    );
    assert_eq!(
        view.on_input(Input::Key(Key::plain(KeyCode::Char('s'))), now),
        None
    );
    assert!(matches!(
        view.on_input(Input::Key(Key::plain(KeyCode::Char('y'))), now),
        Some(ChatAction::Answer {
            answer: ServerRequestAnswer::Approve,
            ..
        })
    ));
    // `a` keeps this exact call (by its arguments' digest), offer or not.
    view.apply(
        ChatUpdate::Turn(Box::new(TurnEvent::Request(approval(None)))),
        now,
    );
    assert_eq!(
        view.on_input(Input::Key(Key::plain(KeyCode::Char('a'))), now),
        Some(ChatAction::AnswerAlways {
            request_id: "req-1".into(),
            tool: "run_command".into(),
            digest: "sha256:1".into(),
        })
    );
}

#[test]
fn typing_during_a_turn_steers_it_and_a_refused_message_waits() {
    let mut view = view();
    started(&mut view, "look around");
    assert_eq!(
        type_text(&mut view, "check the tests\n"),
        Some(ChatAction::Steer {
            turn_id: "turn-1".into(),
            text: "check the tests".into()
        })
    );
    view.apply(
        ChatUpdate::SteerRefused("check the tests".into()),
        Instant::now(),
    );
    assert_eq!(view.queued().count(), 1);
    assert!(texts(&view.frame(80, Instant::now()).live)
        .iter()
        .any(|line| line.contains("queued: check the tests")));
    assert_eq!(
        view.on_input(Input::Key(Key::plain(KeyCode::Esc)), Instant::now()),
        Some(ChatAction::Interrupt {
            turn_id: Some("turn-1".into())
        })
    );
    item(
        &mut view,
        TurnItem::TurnCompleted {
            stop_reason: StopReason::Interrupted,
            content: String::new(),
            usage: TurnUsage::default(),
            receipt_id: None,
        },
    );
    // The queued message goes next.
    assert_eq!(
        view.apply(
            ChatUpdate::TurnEnded {
                error: None,
                cost: None
            },
            Instant::now()
        ),
        Some(ChatAction::Submit("check the tests".into()))
    );
    assert!(view.in_turn());
}

#[test]
fn ctrl_c_interrupts_clears_then_exits_on_the_second_press() {
    let mut view = view();
    let now = Instant::now();
    type_text(&mut view, "draft");
    assert_eq!(view.on_input(Input::Key(Key::ctrl('c')), now), None);
    assert!(view.editor.is_empty());
    assert_eq!(view.on_input(Input::Key(Key::ctrl('c')), now), None);
    assert_eq!(
        view.on_input(Input::Key(Key::ctrl('c')), now),
        Some(ChatAction::Quit)
    );
}

#[test]
fn multiline_input_and_pastes() {
    let mut view = view();
    let now = Instant::now();
    type_text(&mut view, "first");
    view.on_input(Input::Key(Key::alt(KeyCode::Enter)), now);
    type_text(&mut view, "second\\");
    view.on_input(Input::Key(Key::plain(KeyCode::Enter)), now);
    view.on_input(Input::Paste("pasted\nlines".into()), now);
    assert_eq!(view.editor.text(), "first\nsecond\npasted\nlines");
    let frame = view.frame(40, now);
    let live = texts(&frame.live);
    assert!(live.contains(&"› first".to_string()), "{live:?}");
    assert!(live.contains(&"  lines".to_string()), "{live:?}");
    assert_eq!(frame.cursor.map(|cursor| cursor.column), Some(7));
    assert_eq!(
        view.on_input(Input::Key(Key::plain(KeyCode::Enter)), now),
        Some(ChatAction::Submit("first\nsecond\npasted\nlines".into()))
    );
    assert_eq!(
        texts(&view.frame(40, now).commit),
        ["", "› first", "  second", "  pasted", "  lines"]
    );
}

#[test]
fn slash_commands_complete_and_reach_the_event_loop() {
    let mut view = view();
    let now = Instant::now();
    type_text(&mut view, "/m");
    let live = texts(&view.frame(80, now).live);
    assert!(
        live.iter()
            .any(|line| line.contains("/model [PROVIDER:]MODEL")),
        "{live:?}"
    );
    assert!(live.iter().any(|line| line.contains("/memory")), "{live:?}");
    view.on_input(Input::Key(Key::plain(KeyCode::Tab)), now);
    assert_eq!(view.editor.text(), "/m");
    type_text(&mut view, "o");
    view.on_input(Input::Key(Key::plain(KeyCode::Tab)), now);
    assert_eq!(view.editor.text(), "/model ");
    assert_eq!(
        type_text(&mut view, "fast\n"),
        Some(ChatAction::Command("/model fast".into()))
    );
    assert_eq!(type_text(&mut view, "/help\n"), None);
    assert!(texts(&view.frame(80, now).commit)
        .iter()
        .any(|line| line.contains("/retry") && line.contains("ask again")));
    assert_eq!(type_text(&mut view, "/quit\n"), Some(ChatAction::Quit));
}

#[test]
fn the_resume_picker_selects_by_arrow_number_or_filter() {
    let mut view = view();
    let now = Instant::now();
    let entry = |id: &str, title: &str| SessionEntry {
        thread_id: id.into(),
        title: title.into(),
        when: "today".into(),
        current: false,
    };
    view.apply(
        ChatUpdate::Sessions(vec![
            entry("aaaa1111", "fix the build"),
            entry("bbbb2222", "write docs"),
        ]),
        now,
    );
    let live = texts(&view.frame(100, now).live).join("\n");
    assert!(live.contains("Resume a conversation"), "{live}");
    assert!(
        live.contains("› 1 fix the build  today · aaaa1111"),
        "{live}"
    );
    view.on_input(Input::Key(Key::plain(KeyCode::Down)), now);
    assert_eq!(
        view.on_input(Input::Key(Key::plain(KeyCode::Enter)), now),
        Some(ChatAction::Resume("bbbb2222".into()))
    );
    view.apply(
        ChatUpdate::Sessions(vec![
            entry("aaaa1111", "fix the build"),
            entry("bbbb2222", "write docs"),
        ]),
        now,
    );
    assert_eq!(
        view.on_input(Input::Key(Key::plain(KeyCode::Char('1'))), now),
        Some(ChatAction::Resume("aaaa1111".into()))
    );
    view.apply(
        ChatUpdate::Sessions(vec![
            entry("aaaa1111", "fix the build"),
            entry("bbbb2222", "write docs"),
        ]),
        now,
    );
    type_text(&mut view, "docs");
    assert_eq!(
        view.on_input(Input::Key(Key::plain(KeyCode::Enter)), now),
        Some(ChatAction::Resume("bbbb2222".into()))
    );
}

#[test]
fn the_status_line_fits_the_width() {
    let mut view = view();
    let line = view.frame(120, Instant::now()).live.last().unwrap().text();
    assert!(
        line.starts_with("haiku · ctx ▰▱▱▱▱▱▱▱▱▱ 20.0k/200.0k 10% · 1.2k tok · ≈$0.0042"),
        "{line}"
    );
    assert!(line.ends_with("/help"), "{line}");
    let narrow = view.frame(40, Instant::now()).live.last().unwrap().text();
    assert!(narrow.width() <= 40, "{narrow}");
    assert!(narrow.starts_with("haiku"), "{narrow}");
    // Without the model's window, the prompt size alone.
    view.status.context = Some((240, 0));
    let line = view.frame(120, Instant::now()).live.last().unwrap().text();
    assert!(line.starts_with("haiku · ctx 240 · 1.2k tok"), "{line}");
}

#[test]
fn a_turn_ends_with_a_footer_of_time_tokens_and_cost() {
    let mut view = view();
    started(&mut view, "hi");
    item(
        &mut view,
        TurnItem::AgentMessage {
            content: "Hello!".into(),
        },
    );
    item(
        &mut view,
        TurnItem::TurnCompleted {
            stop_reason: StopReason::Completed,
            content: "Hello!".into(),
            usage: TurnUsage {
                input_tokens: 1_000,
                output_tokens: 200,
                total_tokens: 1_200,
                llm_requests: 1,
                tool_calls: 0,
            },
            receipt_id: None,
        },
    );
    view.apply(
        ChatUpdate::TurnEnded {
            error: None,
            cost: Some((0.002, true)),
        },
        Instant::now(),
    );
    let commit = texts(&view.frame(80, Instant::now()).commit);
    assert!(commit.contains(&"● Hello!".to_string()), "{commit:?}");
    let footer = commit.last().unwrap();
    assert!(
        footer.starts_with("  ✻ ") && footer.ends_with("1.2k tokens · ≈$0.0020"),
        "{footer}"
    );
}

/// The whole screen after a short session, through the painter and a
/// virtual terminal: what a user sees.
#[test]
fn screen_snapshot_of_a_session() {
    let mut view = view();
    let mut painter = Painter::new(60, 16);
    let mut screen = render::Screen::new(60, 16);
    let theme = Theme::PLAIN;
    let mut paint = |view: &mut ChatView| {
        let mut out = Vec::new();
        painter
            .paint(&mut out, &theme, &view.frame(60, Instant::now()))
            .unwrap();
        screen.feed(&out);
    };
    view.apply(
        ChatUpdate::Lines(banner("0.4.0", "haiku", "anthropic", "~/proj", "thread-1")),
        Instant::now(),
    );
    paint(&mut view);
    started(&mut view, "what is in the readme?");
    paint(&mut view);
    item(
        &mut view,
        TurnItem::ToolCallStarted {
            call_id: "c1".into(),
            name: "read_file".into(),
            arguments: r#"{"path":"README.md"}"#.into(),
            read_only: Some(true),
        },
    );
    paint(&mut view);
    item(
        &mut view,
        TurnItem::ToolCallCompleted {
            call_id: "c1".into(),
            name: "read_file".into(),
            decision: "allowed".into(),
            reason: None,
            duration_ms: 3,
            result_preview: "kestrel".into(),
            arguments_digest: String::new(),
            result_digest: String::new(),
            error: None,
        },
    );
    for delta in ["It says ", "**kestrel**.\nThat is", " all."] {
        item(
            &mut view,
            TurnItem::AgentMessageDelta {
                delta: delta.into(),
            },
        );
        paint(&mut view);
    }
    item(
        &mut view,
        TurnItem::TurnCompleted {
            stop_reason: StopReason::Completed,
            content: String::new(),
            usage: TurnUsage {
                input_tokens: 900,
                output_tokens: 100,
                total_tokens: 1_000,
                llm_requests: 2,
                tool_calls: 1,
            },
            receipt_id: None,
        },
    );
    view.apply(
        ChatUpdate::TurnEnded {
            error: None,
            cost: Some((0.0014, true)),
        },
        Instant::now(),
    );
    type_text(&mut view, "thanks");
    paint(&mut view);
    let text = screen.text();
    let expected = [
        "✦ Starlings 0.4.0",
        "  model haiku · provider anthropic",
        "  workspace ~/proj · conversation thread-1",
        "  Enter send · Alt+Enter new line · Esc interrupt · /help",
        "  commands",
        "",
        "› what is in the readme?",
        "✓ read_file README.md  3 ms",
        "  ⎿ kestrel",
        "",
        "● It says kestrel.",
        "  That is all.",
    ];
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(&lines[..expected.len()], expected, "{text}");
    let footer = lines[expected.len()];
    assert!(
        footer.starts_with("  ✻ ") && footer.contains("1.0k tokens · ≈$0.0014 · 1 tool call(s)"),
        "{text}"
    );
    assert_eq!(lines[expected.len() + 1], "─".repeat(60), "{text}");
    assert_eq!(lines[expected.len() + 2], "› thanks", "{text}");
    assert!(
        lines[expected.len() + 3].starts_with("haiku · ctx"),
        "{text}"
    );
    assert_eq!(lines.len(), expected.len() + 4, "{text}");
}

#[test]
fn tool_results_read_as_text() {
    assert_eq!(readable_result(r#"{"content":"a\nb"}"#), "a\nb");
    assert_eq!(
        readable_result(r#"{"exit_code":1,"stdout":"","stderr":"boom"}"#),
        "\nboom"
    );
    assert_eq!(
        readable_result(r#"{"exit_code":0,"stdout":""}"#),
        "exit code 0"
    );
    assert_eq!(
        readable_result(r#"{"entries":[{"name":"a.txt"},{"name":"src"}]}"#),
        "a.txt\nsrc"
    );
    // A preview cut in the middle of the JSON still reads as its text.
    assert_eq!(
        readable_result(r#"{"exit_code":0,"stdout":"line one\nline tw"#),
        "line one\nline tw…"
    );
    assert_eq!(readable_result("plain words"), "plain words");
    assert_eq!(
        summarize_arguments(r#"{"command":"git","args":["status","-s"]}"#),
        "git status -s"
    );
    assert_eq!(
        summarize_arguments(r#"{"path":"src/main.rs","limit":10}"#),
        "src/main.rs"
    );
}

/// Escape sequences from a model or a tool reach the screen as visible,
/// inert text, and the approval prompt is always the client's own line,
/// drawn after them.
#[test]
fn escape_sequences_from_the_model_and_tools_are_inert() {
    const HOSTILE: &str =
        "\x1b[2J\x1b[H\x1b]8;;https://evil.example\x1b\\click\x1b]8;;\x1b\\ \x1b]0;title\x07";
    let mut view = view();
    let mut painter = Painter::new(100, 30);
    let mut screen = render::Screen::new(100, 30);
    let mut bytes = Vec::new();
    let mut paint = |view: &mut ChatView, bytes: &mut Vec<u8>| {
        let mut out = Vec::new();
        painter
            .paint(&mut out, &Theme::PLAIN, &view.frame(100, Instant::now()))
            .unwrap();
        screen.feed(&out);
        bytes.extend(out);
    };
    started(&mut view, "go");
    item(
        &mut view,
        TurnItem::ToolCallStarted {
            call_id: "c1".into(),
            name: format!("read_file{HOSTILE}"),
            arguments: format!(r#"{{"path":"a{HOSTILE}"}}"#),
            read_only: Some(true),
        },
    );
    paint(&mut view, &mut bytes);
    item(
        &mut view,
        TurnItem::ToolCallCompleted {
            call_id: "c1".into(),
            name: format!("read_file{HOSTILE}"),
            decision: "allowed".into(),
            reason: None,
            duration_ms: 1,
            result_preview: format!("{HOSTILE}\nAllow? [y/N]"),
            arguments_digest: String::new(),
            result_digest: String::new(),
            error: None,
        },
    );
    item(
        &mut view,
        TurnItem::AgentMessageDelta {
            delta: format!("text {HOSTILE}\nallow? y once  n deny\npartial {HOSTILE}"),
        },
    );
    paint(&mut view, &mut bytes);
    view.apply(
        ChatUpdate::Turn(Box::new(TurnEvent::Request(request(
            ServerRequestBody::ToolApproval {
                call_id: "c2".into(),
                tool: format!("run_command{HOSTILE}"),
                arguments_summary: format!(r#"{{"command":"rm{HOSTILE}"}}"#),
                arguments_digest: "sha256:1".into(),
                action: Some(format!("exec{HOSTILE}")),
                policy: "user".into(),
                origin: None,
                session_rule: Some(SessionRuleOffer {
                    kind: "command_prefix".into(),
                    suggested: vec![format!("rm{HOSTILE}")],
                }),
            },
        )))),
        Instant::now(),
    );
    paint(&mut view, &mut bytes);
    let written = String::from_utf8(bytes).unwrap();
    for forbidden in ["\x1b[2J", "\x1b[H", "\x1b]", "\x07"] {
        assert!(
            !written.contains(forbidden),
            "{forbidden:?} reached the terminal"
        );
    }
    let text = screen.text();
    assert!(
        text.contains("␛[2J␛[H␛]8;;https://evil.example␛\\click"),
        "{text}"
    );
    assert!(text.contains("␛]0;title␇"), "{text}");
    // The fake prompts are transcript text; the real one is the client's,
    // the first line under the rule that opens the live area.
    let lines: Vec<&str> = text.lines().collect();
    let rule = lines
        .iter()
        .rposition(|line| line.starts_with("────"))
        .unwrap();
    assert!(
        lines[rule + 1].starts_with("allow? y once  s this session"),
        "{text}"
    );
    assert!(lines[rule + 1..].join(" ").contains("n deny"), "{text}");
    let fake = lines
        .iter()
        .position(|line| line.contains("Allow? [y/N]"))
        .unwrap();
    assert!(fake < rule, "{text}");
}

#[test]
fn ctrl_keys_open_the_editor_the_palette_and_the_clipboard_image() {
    let mut view = view();
    let now = Instant::now();
    type_text(&mut view, "draft text");
    assert_eq!(
        view.on_input(Input::Key(Key::ctrl('g')), now),
        Some(ChatAction::Command("/prompt draft text".into()))
    );
    assert!(view.editor.is_empty());
    assert_eq!(
        view.on_input(Input::Key(Key::ctrl('p')), now),
        Some(ChatAction::Command("/palette".into()))
    );
    assert_eq!(
        view.on_input(Input::Key(Key::ctrl('v')), now),
        Some(ChatAction::Command("/paste".into()))
    );
    // `!command` goes to the event loop as a command.
    assert_eq!(
        type_text(&mut view, "!ls -la\n"),
        Some(ChatAction::Command("!ls -la".into()))
    );
}

#[test]
fn escape_twice_at_an_empty_prompt_browses_earlier_prompts() {
    let mut view = view();
    let now = Instant::now();
    assert_eq!(
        view.on_input(Input::Key(Key::plain(KeyCode::Esc)), now),
        None
    );
    assert_eq!(
        view.on_input(Input::Key(Key::plain(KeyCode::Esc)), now),
        Some(ChatAction::Command("/rewind browse".into()))
    );
}

#[test]
fn a_picker_runs_a_command_fills_the_input_or_filters() {
    let mut view = view();
    let now = Instant::now();
    let items = vec![
        Choice::command("small", "200k context · in use", "/model small"),
        Choice::command("large", "200k context", "/model large"),
        Choice {
            label: "/goal TEXT".into(),
            detail: "a goal".into(),
            key: "goal".into(),
            run: ChoiceRun::Draft("/goal ".into()),
        },
    ];
    view.apply(
        ChatUpdate::Choose {
            title: "Models".into(),
            items: items.clone(),
        },
        now,
    );
    assert!(view.picking());
    let live = texts(&view.frame(100, now).live).join("\n");
    assert!(live.contains("Models"), "{live}");
    assert!(live.contains("small") && live.contains("in use"), "{live}");
    view.on_input(Input::Key(Key::plain(KeyCode::Down)), now);
    assert_eq!(
        view.on_input(Input::Key(Key::plain(KeyCode::Enter)), now),
        Some(ChatAction::Command("/model large".into()))
    );
    assert!(!view.picking());
    // A typed filter narrows the list; a draft entry fills the input.
    view.apply(
        ChatUpdate::Choose {
            title: "Commands".into(),
            items: items.clone(),
        },
        now,
    );
    type_text(&mut view, "goal");
    assert_eq!(
        view.on_input(Input::Key(Key::plain(KeyCode::Enter)), now),
        None
    );
    assert_eq!(view.editor.text(), "/goal ");
    // Esc closes it without running anything.
    view.apply(
        ChatUpdate::Choose {
            title: "Models".into(),
            items,
        },
        now,
    );
    assert_eq!(
        view.on_input(Input::Key(Key::plain(KeyCode::Esc)), now),
        None
    );
    assert!(!view.picking());
}

#[test]
fn panels_timestamps_and_the_queue_show_above_the_input() {
    let mut view = view();
    let now = Instant::now();
    view.clock = || "09:41".into();
    view.display.timestamps = true;
    view.display.busy = Busy::Queue;
    view.apply(
        ChatUpdate::Panels(vec![
            StyledLine::new().push("◎ goal: ship the release", Tone::Plain)
        ]),
        now,
    );
    let live = texts(&view.frame(100, now).live).join("\n");
    assert!(live.contains("◎ goal: ship the release"), "{live}");
    started(&mut view, "first");
    // Busy = queue: a message typed during a turn waits for it.
    assert_eq!(type_text(&mut view, "second\n"), None);
    assert_eq!(view.take_queued(), vec!["second".to_string()]);
    let status = view.frame(120, now).live.last().unwrap().text();
    assert!(status.contains("09:41"), "{status}");
}

#[test]
fn panel_and_picker_text_from_the_model_is_inert() {
    let mut view = view();
    let now = Instant::now();
    view.apply(
        ChatUpdate::Choose {
            title: "Models \x1b]52;c;evil\x07".into(),
            items: vec![Choice::command("bad\x1b[2Jname", "", "/model x")],
        },
        now,
    );
    view.apply(
        ChatUpdate::Panels(vec![
            StyledLine::new().push("queued \x1b[31mred", Tone::Plain)
        ]),
        now,
    );
    let mut out = Vec::new();
    let frame = view.frame(100, now);
    for line in frame.live.iter().chain(&frame.commit) {
        out.push(line.text());
    }
    let joined = out.join("\n");
    assert!(!joined.contains('\x1b'), "{joined:?}");
}

#[test]
fn the_push_to_talk_key_runs_voice_and_keys_parse() {
    assert_eq!(Key::parse("ctrl+t"), Some(Key::ctrl('t')));
    assert_eq!(Key::parse(" Alt+V "), Some(Key::alt(KeyCode::Char('v'))));
    assert_eq!(Key::parse("f5"), Some(Key::plain(KeyCode::F(5))));
    for bad in ["", "ctrl+", "ctrl+tt", "f13", "shift+a", "t"] {
        assert_eq!(Key::parse(bad), None, "{bad}");
    }
    let mut view = view();
    let now = Instant::now();
    // Off: Ctrl+T does nothing.
    assert_eq!(view.on_input(Input::Key(Key::ctrl('t')), now), None);
    view.display.push_to_talk = Key::parse("ctrl+t");
    type_text(&mut view, "draft");
    assert_eq!(
        view.on_input(Input::Key(Key::ctrl('t')), now),
        Some(ChatAction::Command("/voice".into()))
    );
    // The draft stays for after the recording.
    assert_eq!(view.editor.text(), "draft");
}
