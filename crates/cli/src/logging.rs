//! Structured-logging initialization for the CLI binaries.
//!
//! Installs a `tracing_subscriber` fmt subscriber so the kernel's existing
//! `tracing::info!/warn!` lines (persistence, auth, …) actually emit. Driven by
//! `RUST_LOG` (env-filter), defaulting to `info`. Set `LOG_FORMAT=json` (or
//! `STARLINGS_LOG_FORMAT=json`) to emit machine-readable JSON for log ingestion;
//! any other value (or unset) keeps the human-readable format.
//!
//! Shared by both `main.rs` (the `starlings` CLI) and `bin/starlings-server.rs` via a
//! `#[path]` include, so the two entry points initialize logging identically.

use std::io::Write;
use std::sync::{Mutex, OnceLock};

use tracing_subscriber::EnvFilter;

/// When set, log lines go to this file instead of standard error (the
/// full-screen chat owns the terminal while it runs).
static REDIRECT: OnceLock<Mutex<std::fs::File>> = OnceLock::new();

/// Send every later log line to `path` (appended) instead of standard error.
#[allow(dead_code)]
pub fn redirect_to_file(path: &std::path::Path) -> std::io::Result<()> {
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    let _ = REDIRECT.set(Mutex::new(file));
    Ok(())
}

/// When set, every log line is also appended here, without colour codes
/// (the dashboard's logs page reads it).
static TEE: OnceLock<Mutex<std::fs::File>> = OnceLock::new();

/// Also append every later log line to `path`.
#[allow(dead_code)] // `starlings` includes this file and does not use it.
pub fn tee_to_file(path: &std::path::Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    let _ = TEE.set(Mutex::new(file));
    Ok(())
}

/// `text` without ANSI colour sequences.
fn plain(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.iter().copied();
    while let Some(byte) = bytes.next() {
        if byte == 0x1b {
            for next in bytes.by_ref() {
                if next.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(byte);
        }
    }
    out
}

fn tee(buf: &[u8]) {
    if let Some(file) = TEE.get() {
        let _ = file
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .write_all(&plain(buf));
    }
}

/// Standard output, and the tee file once one is set.
struct Stdout;

impl Write for Stdout {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        tee(buf);
        std::io::stdout().write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        std::io::stdout().flush()
    }
}

/// Standard error, or the redirect file once one is set.
struct Stderr;

impl Write for Stderr {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        tee(buf);
        match REDIRECT.get() {
            Some(file) => file
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .write(buf),
            None => std::io::stderr().write(buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match REDIRECT.get() {
            Some(file) => file
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .flush(),
            None => std::io::stderr().flush(),
        }
    }
}

/// Install the global tracing subscriber. Idempotent-safe to call once at
/// startup; a second call is ignored (so it never panics if something already
/// set a global subscriber).
#[allow(dead_code)] // `starlings` includes this file and logs to standard error.
pub fn init_logging() {
    init(false)
}

/// Like [`init_logging`], but every line goes to standard error. Used by
/// `starlings`, whose standard output carries the answer (`-c`, pipe mode) or
/// a protocol (`starlings acp`).
#[allow(dead_code)] // `starlings-server` includes this file and does not use it.
pub fn init_logging_to_stderr() {
    init(true)
}

fn init(stderr: bool) {
    // Default to `info` when RUST_LOG is unset or unparseable.
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));

    let json = matches!(log_format().as_deref(), Some("json") | Some("JSON"));

    if stderr && json {
        let _ = tracing_subscriber::fmt()
            .json()
            .with_env_filter(filter)
            .with_current_span(true)
            .with_span_list(true)
            .with_writer(|| Stderr)
            .try_init();
    } else if stderr {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_target(false)
            .with_ansi(false)
            .with_writer(|| Stderr)
            .try_init();
    } else if json {
        let _ = tracing_subscriber::fmt()
            .json()
            .with_env_filter(filter)
            // Correlation IDs and the bounded component path live on spans.
            // Include both the leaf and its parents in machine-readable logs
            // so an operator can follow wire → kernel → provider/tool/storage.
            .with_current_span(true)
            .with_span_list(true)
            .with_writer(|| Stdout)
            .try_init();
    } else {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_target(false)
            .with_writer(|| Stdout)
            .try_init();
    }
}

/// Read the requested log format from `LOG_FORMAT`, falling back to
/// `STARLINGS_LOG_FORMAT`. Returns the lowercased value, or `None` if unset/empty.
fn log_format() -> Option<String> {
    let raw = std::env::var("LOG_FORMAT")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            kernel::config::legacy_env::var("STARLINGS_LOG_FORMAT")
                .ok()
                .filter(|s| !s.is_empty())
        });
    raw.map(|s| s.to_ascii_lowercase())
}
