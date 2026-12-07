//! Rendering cost of the conversation view on long outputs. Run with
//! `cargo test -p starlings-tui --test render_perf -- --ignored --nocapture`.

use std::time::Instant;

use ratatui::backend::TestBackend;
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use ratatui::Terminal;
use starlings_sdk::{TurnEvent, TurnItem, TurnMode};
use starlings_tui::conversation::ConversationView;

/// The conversation pane as the `starlings-tui` binary draws it: every
/// transcript line, the newest that fit, wrapped.
fn draw(terminal: &mut Terminal<TestBackend>, view: &ConversationView) {
    terminal
        .draw(|frame| {
            let area = frame.area();
            let visible = usize::from(area.height.saturating_sub(2));
            let lines = view.lines();
            let skip = lines.len().saturating_sub(visible);
            let text: Vec<Line<'static>> = lines.into_iter().skip(skip).map(Line::from).collect();
            frame.render_widget(
                Paragraph::new(text)
                    .wrap(Wrap { trim: false })
                    .block(Block::default().borders(Borders::ALL)),
                area,
            );
        })
        .unwrap();
}

#[test]
#[ignore = "measurement; run with --ignored --nocapture"]
fn conversation_view_frame_cost_on_long_output() {
    let mut view = ConversationView::new("agent", "worker");
    view.turn_id = Some("t".into());
    view.apply(TurnEvent::Item(TurnItem::TurnStarted {
        mode: TurnMode::Direct,
    }));
    for index in 0..400 {
        view.apply(TurnEvent::Item(TurnItem::AgentMessage {
            content: format!("paragraph {index}: {}\n", "lorem ipsum dolor ".repeat(40)),
        }));
    }
    let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
    let mut frames = Vec::new();
    let line = "streamed text of a long answer ".repeat(2);
    for _ in 0..200 {
        view.apply(TurnEvent::Item(TurnItem::AgentMessageDelta {
            delta: format!("{line}\n"),
        }));
        let start = Instant::now();
        draw(&mut terminal, &view);
        frames.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    frames.sort_by(f64::total_cmp);
    println!(
        "perf: conversation_view frame_ms p50={:.3} p99={:.3} max={:.3} (400 entries, 120x40)",
        frames[frames.len() / 2],
        frames[frames.len() * 99 / 100],
        frames[frames.len() - 1]
    );
}

fn rss_kb() -> Option<u64> {
    std::fs::read_to_string("/proc/self/status")
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))?
        .trim()
        .trim_end_matches(" kB")
        .parse()
        .ok()
}

/// The chat's frame cost while a long answer streams: the cost of a frame
/// must not grow with what was already said, and memory must not either.
#[test]
#[ignore = "measurement; run with --ignored --nocapture"]
fn chat_frame_cost_does_not_grow_with_the_output() {
    use starlings_tui::chat::{ChatUpdate, ChatView, Painter, Theme};
    let mut view = ChatView::new("thread", &[("/help", "help")]);
    let mut painter = Painter::new(120, 40);
    let theme = Theme::default();
    let mut sink = std::io::sink();
    let now = Instant::now();
    view.apply(
        ChatUpdate::Turn(Box::new(TurnEvent::Item(TurnItem::TurnStarted {
            mode: TurnMode::Direct,
        }))),
        now,
    );
    let line = "streamed **text** of a `long` answer, ".repeat(2);
    let rss_start = rss_kb();
    let mut report = Vec::new();
    let mut frames = Vec::new();
    let mut streamed = 0usize;
    for index in 1..=100_000 {
        let delta = if index % 4 == 0 {
            format!("{line}\n")
        } else {
            line.clone()
        };
        streamed += delta.len();
        view.apply(
            ChatUpdate::Turn(Box::new(TurnEvent::Item(TurnItem::AgentMessageDelta {
                delta,
            }))),
            now,
        );
        let start = Instant::now();
        let frame = view.frame(painter.width(), now);
        painter.paint(&mut sink, &theme, &frame).unwrap();
        frames.push(start.elapsed().as_secs_f64() * 1000.0);
        if [1_000, 10_000, 100_000].contains(&index) {
            let mut window = frames.clone();
            window.sort_by(f64::total_cmp);
            report.push(format!(
                "after {:.1} MB: frame_ms p50={:.4} p99={:.4} max={:.4} rss_kb={:?}",
                streamed as f64 / 1_000_000.0,
                window[window.len() / 2],
                window[window.len() * 99 / 100],
                window[window.len() - 1],
                rss_kb()
            ));
            frames.clear();
        }
    }
    println!("perf: chat_view rss_kb start={rss_start:?}");
    for line in report {
        println!("perf: chat_view {line}");
    }
}
