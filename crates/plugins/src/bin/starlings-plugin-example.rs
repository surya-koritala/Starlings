//! The example plugin on standard input and output: one JSON-RPC message
//! per line (see `plugins::example`).

use std::io::{BufRead, Write};

fn main() {
    let mut state = plugins::example::State::default();
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if let Some(reply) = plugins::example::answer_line(&mut state, &line) {
            if writeln!(stdout, "{reply}")
                .and_then(|()| stdout.flush())
                .is_err()
            {
                break;
            }
        }
    }
}
