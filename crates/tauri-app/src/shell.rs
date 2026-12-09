//! The desktop shell around the chat window: tray, native notifications,
//! the system-wide quick-entry key and its window, the status window, the
//! update channel and automatic checks, and the terminal and preview panes.
//! Each behaviour follows `desktop.toml` (`crate::prefs`).
//!
//! Windows learn of shell events (a tray menu choice, an available update,
//! a changed turn status) on a channel they register with
//! `desktop_subscribe`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use serde_json::{json, Value};
use tauri::menu::{IsMenuItem, Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{
    ipc::Channel, AppHandle, Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    Window, WindowEvent, Wry,
};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_updater::{Updater, UpdaterExt};
use tokio::io::{AsyncBufReadExt, BufReader};

use crate::commands::DesktopUpdateView;
use crate::prefs::{self, DesktopPrefs, TrayAction, CWD_MARKER};

const MAIN: &str = "main";
const QUICK_ENTRY: &str = "quick-entry";
const HUD: &str = "hud";
const TRAY: &str = "main";
const MAX_PREVIEW_BYTES: u64 = 8 * 1024 * 1024;
const MAX_NOTIFICATION_CHARS: usize = 400;

/// State of the shell, managed by Tauri.
pub struct ShellState {
    path: PathBuf,
    prefs: Mutex<DesktopPrefs>,
    load_error: Option<String>,
    subscribers: Mutex<HashMap<String, Channel<Value>>>,
    status: Mutex<Value>,
    hotkey_error: Mutex<Option<String>>,
    focused: AtomicBool,
    terminals: Mutex<HashMap<String, tokio::sync::oneshot::Sender<()>>>,
    announced_update: Mutex<Option<String>>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl ShellState {
    /// Read `desktop.toml`; a file that does not parse is reported in the
    /// preferences view and the defaults are used until it is saved again.
    pub fn load() -> Self {
        let path = prefs::path();
        let (prefs, load_error) = match DesktopPrefs::load(&path) {
            Ok(prefs) => (prefs, None),
            Err(error) => (DesktopPrefs::default(), Some(error)),
        };
        Self {
            path,
            prefs: Mutex::new(prefs),
            load_error,
            subscribers: Mutex::new(HashMap::new()),
            status: Mutex::new(json!({ "running": false })),
            hotkey_error: Mutex::new(None),
            focused: AtomicBool::new(true),
            terminals: Mutex::new(HashMap::new()),
            announced_update: Mutex::new(None),
        }
    }

    pub fn prefs(&self) -> DesktopPrefs {
        lock(&self.prefs).clone()
    }

    fn view(&self) -> Value {
        json!({
            "prefs": self.prefs(),
            "path": self.path.display().to_string(),
            "load_error": self.load_error,
            "hotkey_error": lock(&self.hotkey_error).clone(),
            "platform": std::env::consts::OS,
            "preview_endpoint": prefs::PREVIEW_UPDATE_ENDPOINT,
        })
    }
}

fn state(app: &AppHandle) -> State<'_, ShellState> {
    app.state::<ShellState>()
}

/// Send `event` to every window that subscribed (or only to `only`).
fn emit(app: &AppHandle, only: Option<&str>, event: Value) {
    let shell = state(app);
    let mut subscribers = lock(&shell.subscribers);
    subscribers.retain(|label, channel| {
        if only.is_some_and(|only| only != label) {
            return true;
        }
        channel.send(event.clone()).is_ok()
    });
}

fn show_main(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(MAIN) {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn open_quick_entry(app: &AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window(QUICK_ENTRY) {
        let _ = window.show();
        let _ = window.set_focus();
        emit(app, Some(QUICK_ENTRY), json!({ "kind": "focus" }));
        return Ok(());
    }
    WebviewWindowBuilder::new(
        app,
        QUICK_ENTRY,
        WebviewUrl::App("index.html#quick-entry".into()),
    )
    .title("Starlings quick entry")
    .inner_size(680.0, 260.0)
    .resizable(true)
    .decorations(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .center()
    .build()
    .map(|_| ())
    .map_err(|error| format!("cannot open the quick-entry window: {error}"))
}

fn apply_hud(app: &AppHandle, enabled: bool) {
    match (app.get_webview_window(HUD), enabled) {
        (Some(window), false) => {
            let _ = window.close();
        }
        (None, true) => {
            if let Err(error) =
                WebviewWindowBuilder::new(app, HUD, WebviewUrl::App("index.html#hud".into()))
                    .title("Starlings status")
                    .inner_size(260.0, 72.0)
                    .resizable(false)
                    .decorations(false)
                    .always_on_top(true)
                    .skip_taskbar(true)
                    .focused(false)
                    .build()
            {
                tracing::warn!("cannot open the status window: {error}");
            }
        }
        _ => {}
    }
}

fn apply_hotkey(app: &AppHandle, prefs: &DesktopPrefs) {
    let shortcuts = app.global_shortcut();
    let _ = shortcuts.unregister_all();
    let accelerator = prefs.shortcuts.quick_entry.trim();
    let result = if !prefs.shortcuts.quick_entry_enabled || accelerator.is_empty() {
        Ok(())
    } else {
        accelerator
            .parse::<Shortcut>()
            .map_err(|error| format!("'{accelerator}' is not a key combination: {error}"))
            .and_then(|shortcut| {
                shortcuts
                    .register(shortcut)
                    .map_err(|error| format!("the system refused the key '{accelerator}': {error}"))
            })
    };
    if let Err(error) = &result {
        tracing::warn!("quick-entry key: {error}");
    }
    *lock(&state(app).hotkey_error) = result.err();
}

fn tray_menu(app: &AppHandle, labels: &HashMap<String, String>) -> tauri::Result<Menu<Wry>> {
    let items = TrayAction::ALL
        .into_iter()
        .map(|action| {
            let label = labels
                .get(action.id())
                .map(String::as_str)
                .filter(|label| !label.trim().is_empty())
                .unwrap_or(action.label());
            MenuItem::with_id(app, action.id(), label, true, None::<&str>)
        })
        .collect::<tauri::Result<Vec<_>>>()?;
    let items: Vec<&dyn IsMenuItem<Wry>> = items
        .iter()
        .map(|item| item as &dyn IsMenuItem<Wry>)
        .collect();
    Menu::with_items(app, &items)
}

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let menu = tray_menu(app, &HashMap::new())?;
    let mut tray = TrayIconBuilder::with_id(TRAY)
        .menu(&menu)
        .tooltip("Starlings")
        .on_menu_event(|app, event| {
            if let Some(action) = TrayAction::from_id(event.id().as_ref()) {
                run_tray_action(app, action);
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app).map(|_| ())
}

fn apply_tray(app: &AppHandle, enabled: bool) {
    match app.tray_by_id(TRAY) {
        Some(tray) => {
            let _ = tray.set_visible(enabled);
        }
        None if enabled => {
            if let Err(error) = build_tray(app) {
                tracing::warn!("no tray icon: {error}");
            }
        }
        None => {}
    }
}

fn run_tray_action(app: &AppHandle, action: TrayAction) {
    match action {
        TrayAction::Show => show_main(app),
        TrayAction::NewConversation => {
            show_main(app);
            emit(app, Some(MAIN), json!({ "kind": "new_conversation" }));
        }
        TrayAction::QuickEntry => {
            if let Err(error) = open_quick_entry(app) {
                tracing::warn!("{error}");
            }
        }
        TrayAction::CheckForUpdates => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                check_and_announce(&app, true).await;
            });
        }
        TrayAction::Quit => app.exit(0),
    }
}

fn clip(text: &str) -> String {
    let text = text.trim();
    if text.chars().count() <= MAX_NOTIFICATION_CHARS {
        return text.to_string();
    }
    let mut clipped: String = text.chars().take(MAX_NOTIFICATION_CHARS).collect();
    clipped.push('…');
    clipped
}

/// Show a native notification when the settings allow `kind`.
fn notify(app: &AppHandle, kind: &str, title: &str, body: &str) -> Result<bool, String> {
    let shell = state(app);
    let focused = shell.focused.load(Ordering::Relaxed)
        && app
            .get_webview_window(MAIN)
            .is_some_and(|window| window.is_visible().unwrap_or(true));
    if !shell.prefs().notifications.allows(kind, focused) {
        return Ok(false);
    }
    app.notification()
        .builder()
        .title(clip(title))
        .body(clip(body))
        .show()
        .map(|_| true)
        .map_err(|error| format!("the notification was not shown: {error}"))
}

fn builtin_endpoints(app: &AppHandle) -> Vec<String> {
    app.config()
        .plugins
        .0
        .get("updater")
        .and_then(|updater| updater.get("endpoints"))
        .and_then(Value::as_array)
        .map(|endpoints| {
            endpoints
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// The updater for the chosen channel. Whatever the manifest address, an
/// artifact installs only with a signature of the built-in public key.
pub fn updater(app: &AppHandle) -> Result<Updater, String> {
    let updates = state(app).prefs().updates;
    let invalid =
        |error: &dyn std::fmt::Display| format!("updater configuration is invalid: {error}");
    if updates.uses_builtin_endpoints() {
        return app.updater().map_err(|error| invalid(&error));
    }
    let endpoints = updates
        .endpoints(&builtin_endpoints(app))
        .iter()
        .map(|endpoint| {
            endpoint
                .parse::<tauri::Url>()
                .map_err(|error| invalid(&format!("{endpoint}: {error}")))
        })
        .collect::<Result<Vec<_>, _>>()?;
    app.updater_builder()
        .endpoints(endpoints)
        .map_err(|error| invalid(&error))?
        .build()
        .map_err(|error| invalid(&error))
}

/// Check once; tell the windows and, the first time a version is seen (or
/// always when a person asked), notify.
async fn check_and_announce(app: &AppHandle, manual: bool) {
    let checked = match updater(app) {
        Ok(updater) => updater
            .check()
            .await
            .map_err(|error| format!("signed update check failed: {error}")),
        Err(error) => Err(error),
    };
    let update = match checked {
        Ok(update) => update
            .as_ref()
            .map(DesktopUpdateView::try_from_update)
            .transpose(),
        Err(error) => Err(error),
    };
    match update {
        Ok(Some(update)) => {
            let first = {
                let shell = state(app);
                let mut announced = lock(&shell.announced_update);
                let first = announced.as_deref() != Some(update.version.as_str());
                *announced = Some(update.version.clone());
                first
            };
            emit(
                app,
                None,
                json!({ "kind": "update_available", "update": update }),
            );
            if manual || first {
                let kind = if manual { "manual" } else { "update_available" };
                let _ = notify(
                    app,
                    kind,
                    "Starlings update available",
                    &format!(
                        "Version {} is ready to review and install in Settings.",
                        update.version
                    ),
                );
            }
        }
        Ok(None) => {
            emit(
                app,
                None,
                json!({ "kind": "update_none", "manual": manual }),
            );
            if manual {
                let _ = notify(app, "manual", "Starlings is up to date", "");
            }
        }
        Err(error) => {
            if manual {
                let _ = notify(app, "manual", "Update check failed", &error);
            }
            emit(
                app,
                None,
                json!({ "kind": "update_error", "error": error, "manual": manual }),
            );
        }
    }
}

fn start_update_checks(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        // Let the window come up first.
        tokio::time::sleep(std::time::Duration::from_secs(20)).await;
        loop {
            let updates = state(&app).prefs().updates;
            if updates.auto_check {
                check_and_announce(&app, false).await;
                tokio::time::sleep(updates.interval()).await;
            } else {
                tokio::time::sleep(std::time::Duration::from_secs(600)).await;
            }
        }
    });
}

/// The global-shortcut plugin; its only registered key opens quick entry.
pub fn shortcut_plugin() -> tauri::plugin::TauriPlugin<Wry> {
    tauri_plugin_global_shortcut::Builder::new()
        .with_handler(|app, _shortcut, event| {
            if event.state() == ShortcutState::Pressed {
                if let Err(error) = open_quick_entry(app) {
                    tracing::warn!("{error}");
                }
            }
        })
        .build()
}

/// Apply the preferences at start.
pub fn setup(app: &AppHandle) {
    let prefs = state(app).prefs();
    if prefs.tray.enabled {
        apply_tray(app, true);
        if prefs.tray.start_minimized {
            if let Some(window) = app.get_webview_window(MAIN) {
                let _ = window.hide();
            }
        }
    }
    apply_hotkey(app, &prefs);
    apply_hud(app, prefs.hud.enabled);
    start_update_checks(app);
}

/// Close and minimise to the tray, focus tracking, and quitting with the
/// main window.
pub fn on_window_event(window: &Window, event: &WindowEvent) {
    if window.label() != MAIN {
        return;
    }
    let app = window.app_handle();
    let shell = state(app);
    let tray = shell.prefs().tray;
    match event {
        WindowEvent::CloseRequested { api, .. } => {
            if tray.enabled && tray.close_to_tray {
                api.prevent_close();
                let _ = window.hide();
            } else {
                // The quick-entry and status windows do not keep the app alive.
                app.exit(0);
            }
        }
        WindowEvent::Resized(_) => {
            if tray.enabled && tray.minimize_to_tray && window.is_minimized().unwrap_or(false) {
                let _ = window.hide();
            }
        }
        WindowEvent::Focused(focused) => shell.focused.store(*focused, Ordering::Relaxed),
        _ => {}
    }
}

#[tauri::command]
pub fn desktop_prefs_get(shell: State<'_, ShellState>) -> Value {
    shell.view()
}

#[tauri::command]
pub async fn desktop_prefs_set(
    app: AppHandle,
    shell: State<'_, ShellState>,
    prefs: DesktopPrefs,
) -> Result<Value, String> {
    prefs.save(&shell.path)?;
    *lock(&shell.prefs) = prefs.clone();
    apply_tray(&app, prefs.tray.enabled);
    apply_hotkey(&app, &prefs);
    apply_hud(&app, prefs.hud.enabled);
    let view = shell.view();
    emit(&app, None, json!({ "kind": "prefs", "view": view }));
    Ok(view)
}

/// Show a notification of `kind` (`turn_finished`, `approval_needed`,
/// `question_asked`, `job_finished`, `update_available`, or anything else
/// for a message outside those settings). Returns whether it was shown.
#[tauri::command]
pub fn desktop_notify(
    app: AppHandle,
    kind: Option<String>,
    title: String,
    body: Option<String>,
) -> Result<bool, String> {
    notify(
        &app,
        kind.as_deref().unwrap_or("manual"),
        &title,
        body.as_deref().unwrap_or_default(),
    )
}

#[tauri::command]
pub fn desktop_subscribe(
    window: WebviewWindow,
    shell: State<'_, ShellState>,
    on_event: Channel<Value>,
) -> Value {
    lock(&shell.subscribers).insert(window.label().to_string(), on_event);
    json!({ "window": window.label(), "status": lock(&shell.status).clone() })
}

/// The chat window reports whether a turn runs; the status window and the
/// tray tooltip show it.
#[tauri::command]
pub fn desktop_status_set(app: AppHandle, shell: State<'_, ShellState>, status: Value) {
    if status.to_string().len() > 4096 {
        return;
    }
    let running = status.get("running").and_then(Value::as_bool) == Some(true);
    *lock(&shell.status) = status.clone();
    if let Some(tray) = app.tray_by_id(TRAY) {
        let _ = tray.set_tooltip(Some(if running {
            "Starlings: working"
        } else {
            "Starlings"
        }));
    }
    emit(&app, None, json!({ "kind": "status", "status": status }));
}

#[tauri::command]
pub async fn desktop_quick_entry(app: AppHandle) -> Result<(), String> {
    open_quick_entry(&app)
}

/// Bring the main window forward, on `thread` when one is given.
#[tauri::command]
pub fn desktop_show_main(app: AppHandle, thread: Option<String>) {
    show_main(&app);
    if let Some(thread) = thread {
        emit(
            &app,
            Some(MAIN),
            json!({ "kind": "open_thread", "thread": thread }),
        );
    }
}

/// Hide the calling window (the quick-entry window on Escape).
#[tauri::command]
pub fn desktop_hide_window(window: WebviewWindow) {
    if window.label() != MAIN {
        let _ = window.hide();
    }
}

/// Replace the tray menu's text (ids `tray.show`, `tray.new_conversation`,
/// `tray.quick_entry`, `tray.check_for_updates`, `tray.quit`), for the
/// interface language.
#[tauri::command]
pub fn desktop_tray_labels(app: AppHandle, labels: HashMap<String, String>) -> Result<(), String> {
    let Some(tray) = app.tray_by_id(TRAY) else {
        return Ok(());
    };
    let menu = tray_menu(&app, &labels).map_err(|error| error.to_string())?;
    tray.set_menu(Some(menu)).map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn desktop_check_update_now(app: AppHandle) -> Result<(), String> {
    check_and_announce(&app, true).await;
    Ok(())
}

async fn forward_lines<R: tokio::io::AsyncRead + Unpin>(
    reader: R,
    stream: &'static str,
    output: Channel<Value>,
) -> Option<String> {
    let mut reader = BufReader::new(reader);
    let mut cwd = None;
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line).await {
            Ok(0) | Err(_) => return cwd,
            Ok(_) => {}
        }
        let text = String::from_utf8_lossy(&line);
        let text = text.trim_end_matches(['\n', '\r']);
        if let Some(directory) = text.strip_prefix(CWD_MARKER) {
            cwd = Some(directory.to_string());
            continue;
        }
        let _ = output.send(json!({ "stream": stream, "line": text }));
    }
}

/// Run one command line of the terminal pane in the person's shell and
/// stream its output. This is the person's own shell on their own machine,
/// not an agent tool: only the main window may call it, and only while
/// `[terminal] enabled` is set.
#[tauri::command]
pub async fn terminal_run(
    window: WebviewWindow,
    shell: State<'_, ShellState>,
    id: String,
    command: String,
    cwd: Option<String>,
    on_output: Channel<Value>,
) -> Result<Value, String> {
    if window.label() != MAIN {
        return Err("the terminal belongs to the main window".into());
    }
    let terminal = shell.prefs().terminal;
    if !terminal.enabled {
        return Err("the terminal pane is turned off ([terminal] enabled in desktop.toml)".into());
    }
    if command.trim().is_empty() {
        return Err("no command".into());
    }
    let (program, args) = prefs::shell_invocation(terminal.shell.as_deref(), &command);
    let mut process = tokio::process::Command::new(&program);
    process
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    process.process_group(0);
    let directory = cwd
        .filter(|cwd| !cwd.trim().is_empty())
        .map(PathBuf::from)
        .or_else(dirs_home);
    if let Some(directory) = &directory {
        process.current_dir(directory);
    }
    let mut child = process
        .spawn()
        .map_err(|error| format!("cannot start {program}: {error}"))?;
    let pid = child.id();
    let stdout = child.stdout.take().ok_or("no output stream")?;
    let stderr = child.stderr.take().ok_or("no error stream")?;
    let out = tokio::spawn(forward_lines(stdout, "stdout", on_output.clone()));
    let err = tokio::spawn(forward_lines(stderr, "stderr", on_output));
    let (kill, mut killed) = tokio::sync::oneshot::channel();
    lock(&shell.terminals).insert(id.clone(), kill);
    let status = tokio::select! {
        status = child.wait() => status,
        _ = &mut killed => {
            #[cfg(unix)]
            if let Some(pid) = pid {
                // The whole process group: the shell and what it started.
                let _ = tokio::process::Command::new("kill")
                    .args(["-TERM", &format!("-{pid}")])
                    .status()
                    .await;
            }
            let _ = pid;
            let _ = child.start_kill();
            child.wait().await
        }
    };
    lock(&shell.terminals).remove(&id);
    let new_cwd = out.await.ok().flatten();
    let _ = err.await;
    let status = status.map_err(|error| error.to_string())?;
    Ok(json!({
        "code": status.code(),
        "cwd": new_cwd.or_else(|| directory.map(|directory| directory.display().to_string())),
    }))
}

fn dirs_home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
}

/// Stop the terminal pane's running command.
#[tauri::command]
pub fn terminal_kill(shell: State<'_, ShellState>, id: String) -> bool {
    lock(&shell.terminals)
        .remove(&id)
        .is_some_and(|kill| kill.send(()).is_ok())
}

/// The text of an HTML or SVG file for the preview pane, which shows it in
/// a sandboxed frame.
#[tauri::command]
pub fn preview_file(shell: State<'_, ShellState>, path: String) -> Result<Value, String> {
    if !shell.prefs().preview.enabled {
        return Err("the preview pane is turned off ([preview] enabled in desktop.toml)".into());
    }
    let path = PathBuf::from(path.trim());
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !matches!(extension.as_str(), "html" | "htm" | "svg") {
        return Err("the preview shows .html, .htm and .svg files".into());
    }
    let metadata =
        std::fs::metadata(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    if metadata.len() > MAX_PREVIEW_BYTES {
        return Err(format!("{} is larger than 8 MiB", path.display()));
    }
    let content =
        std::fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(json!({ "path": path.display().to_string(), "kind": extension, "content": content }))
}
