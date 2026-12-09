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

/// The rotating log file of `[logging] file`, once configured.
static LOG_FILE: OnceLock<Mutex<Rotating>> = OnceLock::new();
/// Set while the full-screen chat owns the terminal.
static MUTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A log file that moves aside (`.1` newest) when it reaches `max_bytes`.
struct Rotating {
    path: std::path::PathBuf,
    /// Opened at the first line, so a run that logs nothing creates nothing.
    file: Option<std::fs::File>,
    size: u64,
    max_bytes: u64,
    max_files: u32,
}

impl Rotating {
    fn new(path: &std::path::Path, max_bytes: u64, max_files: u32) -> Self {
        Self {
            path: path.to_path_buf(),
            file: None,
            size: 0,
            max_bytes,
            max_files,
        }
    }

    fn open(&mut self) -> std::io::Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        self.size = file.metadata().map_or(0, |metadata| metadata.len());
        self.file = Some(file);
        Ok(())
    }

    fn numbered(&self, number: u32) -> std::path::PathBuf {
        let mut name = self.path.as_os_str().to_os_string();
        name.push(format!(".{number}"));
        name.into()
    }

    fn write(&mut self, buf: &[u8]) {
        if self.max_bytes > 0 && self.size > 0 && self.size + buf.len() as u64 > self.max_bytes {
            if self.max_files == 0 {
                let _ = std::fs::remove_file(&self.path);
            } else {
                for number in (1..self.max_files).rev() {
                    let _ = std::fs::rename(self.numbered(number), self.numbered(number + 1));
                }
                let _ = std::fs::rename(&self.path, self.numbered(1));
            }
            self.file = None;
        }
        if self.file.is_none() && self.open().is_err() {
            return;
        }
        if let Some(file) = &mut self.file {
            if file.write_all(buf).is_ok() {
                self.size += buf.len() as u64;
            }
        }
    }
}

/// Start logging to standard error at `[logging] level` (unless `RUST_LOG`
/// says otherwise) and, with `[logging] file`, to the rotating log file.
#[allow(dead_code)]
pub fn configure(settings: &kernel::config::client::LoggingSettings, data_dir: &std::path::Path) {
    if settings.file {
        let _ = LOG_FILE.set(Mutex::new(Rotating::new(
            &starlings_cli::report_cmd::log_file(data_dir),
            settings.max_bytes,
            settings.max_files,
        )));
    }
    init(true, &settings.level);
}

/// Also write every later log line to the rotating `[logging] file`
/// (`starlings-server`, whose log goes to standard output; the dashboard's
/// logs page reads the file).
#[allow(dead_code)] // `starlings` includes this file and does not use it.
pub fn also_to_file(
    settings: &kernel::config::client::LoggingSettings,
    data_dir: &std::path::Path,
) {
    if settings.file {
        let _ = LOG_FILE.set(Mutex::new(Rotating::new(
            &starlings_cli::report_cmd::log_file(data_dir),
            settings.max_bytes,
            settings.max_files,
        )));
    }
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

/// Standard output, and the log file once one is set.
struct Stdout;

impl Write for Stdout {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if let Some(file) = LOG_FILE.get() {
            file.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .write(&plain(buf));
        }
        std::io::stdout().write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        std::io::stdout().flush()
    }
}

/// Keep log lines off standard error from here on (the full-screen chat
/// owns the terminal). Without a log file they go to `fallback`.
#[allow(dead_code)]
pub fn leave_terminal(fallback: &std::path::Path) {
    if LOG_FILE.get().is_some() {
        MUTED.store(true, std::sync::atomic::Ordering::SeqCst);
    } else {
        let _ = redirect_to_file(fallback);
    }
}

/// Standard error, or the redirect file once one is set; the log file too.
struct Stderr;

impl Write for Stderr {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        // `[privacy]`: the line as a log may show it, same length reported.
        let len = buf.len();
        let text = String::from_utf8_lossy(buf);
        let redacted = kernel::privacy::for_logs(&text);
        let buf = if matches!(redacted, std::borrow::Cow::Owned(_)) {
            redacted.as_bytes()
        } else {
            buf
        };
        self.write_line(buf).map(|_| len)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.flush_all()
    }
}

impl Stderr {
    fn write_line(&mut self, buf: &[u8]) -> std::io::Result<()> {
        if let Some(file) = LOG_FILE.get() {
            file.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .write(buf);
            if MUTED.load(std::sync::atomic::Ordering::SeqCst) {
                return Ok(());
            }
        }
        match REDIRECT.get() {
            Some(file) => file
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .write_all(buf),
            None => std::io::stderr().write_all(buf),
        }
    }

    fn flush_all(&mut self) -> std::io::Result<()> {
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
    init(false, "info")
}

/// Like [`init_logging`], but every line goes to standard error. Used by
/// `starlings`, whose standard output carries the answer (`-c`, pipe mode) or
/// a protocol (`starlings acp`).
#[allow(dead_code)] // `starlings-server` includes this file and does not use it.
pub fn init_logging_to_stderr() {
    init(true, "info")
}

fn init(stderr: bool, level: &str) {
    // `level` (default `info`) when RUST_LOG is unset or unparseable.
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::try_new(level).unwrap_or_else(|_| EnvFilter::new("info")));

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
