//! Desktop preferences: `desktop.toml` beside the configuration file, so
//! each profile has its own. Every behaviour of the desktop shell (tray,
//! notifications, shortcuts, status window, updates, terminal and preview
//! panes) has a key here; see `docs/DESKTOP_APP.md`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// `desktop.toml` beside the configuration file.
pub fn path() -> PathBuf {
    kernel::config::config_file_path().with_file_name("desktop.toml")
}

/// The signed update manifest of preview builds; tried before the stable
/// manifest on the preview channel.
pub const PREVIEW_UPDATE_ENDPOINT: &str =
    "https://github.com/surya-koritala/starlings/releases/download/preview/latest.json";

fn yes() -> bool {
    true
}

/// `[tray]`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TrayPrefs {
    /// Show the tray icon and its menu.
    pub enabled: bool,
    /// Closing the main window hides it instead of quitting.
    pub close_to_tray: bool,
    /// Minimising the main window hides it.
    pub minimize_to_tray: bool,
    /// Start with the main window hidden.
    pub start_minimized: bool,
}

impl Default for TrayPrefs {
    fn default() -> Self {
        Self {
            enabled: true,
            close_to_tray: false,
            minimize_to_tray: false,
            start_minimized: false,
        }
    }
}

/// `[notifications]`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NotificationPrefs {
    pub enabled: bool,
    /// Only while the main window is not focused.
    pub only_unfocused: bool,
    pub turn_finished: bool,
    pub approval_needed: bool,
    pub question_asked: bool,
    pub job_finished: bool,
    pub update_available: bool,
}

impl Default for NotificationPrefs {
    fn default() -> Self {
        Self {
            enabled: true,
            only_unfocused: true,
            turn_finished: true,
            approval_needed: true,
            question_asked: true,
            job_finished: true,
            update_available: true,
        }
    }
}

impl NotificationPrefs {
    /// Whether an event of `kind` is shown, given the window's focus.
    pub fn allows(&self, kind: &str, focused: bool) -> bool {
        if !self.enabled || (self.only_unfocused && focused) {
            return false;
        }
        match kind {
            "turn_finished" => self.turn_finished,
            "approval_needed" => self.approval_needed,
            "question_asked" => self.question_asked,
            "job_finished" => self.job_finished,
            "update_available" => self.update_available,
            // A message the person asked for directly.
            _ => true,
        }
    }
}

/// `[shortcuts]`: accelerators such as `CmdOrCtrl+Shift+Space`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ShortcutPrefs {
    /// The system-wide key that opens the quick-entry window.
    pub quick_entry: String,
    pub quick_entry_enabled: bool,
    pub command_palette: String,
    pub new_conversation: String,
}

impl Default for ShortcutPrefs {
    fn default() -> Self {
        Self {
            quick_entry: "CmdOrCtrl+Shift+Space".into(),
            quick_entry_enabled: true,
            command_palette: "CmdOrCtrl+K".into(),
            new_conversation: "CmdOrCtrl+N".into(),
        }
    }
}

/// `[hud]`: the small always-on-top status window.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HudPrefs {
    pub enabled: bool,
}

/// Which signed releases the app follows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    #[default]
    Stable,
    Preview,
}

/// `[updates]`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UpdatePrefs {
    pub channel: UpdateChannel,
    /// Check at start and then every `interval_hours`.
    pub auto_check: bool,
    pub interval_hours: u32,
    /// Another HTTPS manifest address, tried first. The manifest's
    /// artifacts must still carry the signature of the built-in key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
}

impl Default for UpdatePrefs {
    fn default() -> Self {
        Self {
            channel: UpdateChannel::Stable,
            auto_check: true,
            interval_hours: 24,
            endpoint: None,
        }
    }
}

impl UpdatePrefs {
    /// The manifest addresses to try, in order, given the built-in (stable)
    /// ones. The updater takes the first that answers.
    pub fn endpoints(&self, stable: &[String]) -> Vec<String> {
        let mut endpoints = Vec::new();
        if let Some(custom) = self.endpoint.as_deref().map(str::trim) {
            if !custom.is_empty() {
                endpoints.push(custom.to_string());
            }
        }
        if self.channel == UpdateChannel::Preview {
            endpoints.push(PREVIEW_UPDATE_ENDPOINT.to_string());
        }
        for endpoint in stable {
            if !endpoints.contains(endpoint) {
                endpoints.push(endpoint.clone());
            }
        }
        endpoints
    }

    /// Whether the built-in updater configuration is used as it is.
    pub fn uses_builtin_endpoints(&self) -> bool {
        self.channel == UpdateChannel::Stable
            && self
                .endpoint
                .as_deref()
                .is_none_or(|endpoint| endpoint.trim().is_empty())
    }

    /// Time between automatic checks; at least an hour.
    pub fn interval(&self) -> std::time::Duration {
        std::time::Duration::from_secs(u64::from(self.interval_hours.max(1)) * 3600)
    }
}

/// `[terminal]`: the terminal pane, a shell the person at the desktop runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TerminalPrefs {
    pub enabled: bool,
    /// The shell program; `$SHELL` (or `cmd` on Windows) when unset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
}

impl Default for TerminalPrefs {
    fn default() -> Self {
        Self {
            enabled: true,
            shell: None,
        }
    }
}

/// `[preview]`: the browser preview pane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PreviewPrefs {
    #[serde(default = "yes")]
    pub enabled: bool,
}

impl Default for PreviewPrefs {
    fn default() -> Self {
        Self { enabled: true }
    }
}

/// The whole file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DesktopPrefs {
    pub tray: TrayPrefs,
    pub notifications: NotificationPrefs,
    pub shortcuts: ShortcutPrefs,
    pub hud: HudPrefs,
    pub updates: UpdatePrefs,
    pub terminal: TerminalPrefs,
    pub preview: PreviewPrefs,
}

impl DesktopPrefs {
    /// Read `path`; a missing file is the defaults.
    pub fn load(path: &Path) -> Result<Self, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                let prefs: Self = toml::from_str(&text)
                    .map_err(|error| format!("{}: {error}", path.display()))?;
                prefs.validate()?;
                Ok(prefs)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(format!("{}: {error}", path.display())),
        }
    }

    /// Write `path`, readable by its owner only.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        self.validate()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let text = toml::to_string_pretty(self).map_err(|error| error.to_string())?;
        kernel::config::write_owner_only_atomic(path, text.as_bytes())
            .map_err(|error| format!("{}: {error}", path.display()))
    }

    pub fn validate(&self) -> Result<(), String> {
        if let Some(endpoint) = self.updates.endpoint.as_deref().map(str::trim) {
            if !endpoint.is_empty() && !endpoint.starts_with("https://") {
                return Err("updates.endpoint must be an https:// address".into());
            }
        }
        for (name, accelerator) in [
            ("shortcuts.quick_entry", &self.shortcuts.quick_entry),
            ("shortcuts.command_palette", &self.shortcuts.command_palette),
            (
                "shortcuts.new_conversation",
                &self.shortcuts.new_conversation,
            ),
        ] {
            if accelerator.len() > 64 || accelerator.chars().any(char::is_control) {
                return Err(format!("{name} is not a key combination"));
            }
        }
        Ok(())
    }
}

/// What a tray menu item does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    Show,
    NewConversation,
    QuickEntry,
    CheckForUpdates,
    Quit,
}

impl TrayAction {
    pub const ALL: [TrayAction; 5] = [
        TrayAction::Show,
        TrayAction::NewConversation,
        TrayAction::QuickEntry,
        TrayAction::CheckForUpdates,
        TrayAction::Quit,
    ];

    /// The menu item's id.
    pub fn id(self) -> &'static str {
        match self {
            TrayAction::Show => "tray.show",
            TrayAction::NewConversation => "tray.new_conversation",
            TrayAction::QuickEntry => "tray.quick_entry",
            TrayAction::CheckForUpdates => "tray.check_for_updates",
            TrayAction::Quit => "tray.quit",
        }
    }

    /// The menu item's text.
    pub fn label(self) -> &'static str {
        match self {
            TrayAction::Show => "Show Starlings",
            TrayAction::NewConversation => "New conversation",
            TrayAction::QuickEntry => "Quick entry",
            TrayAction::CheckForUpdates => "Check for updates",
            TrayAction::Quit => "Quit",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|action| action.id() == id)
    }
}

/// The marker the terminal pane's commands end with, so the pane follows
/// `cd`.
pub const CWD_MARKER: &str = "__STARLINGS_CWD__";

/// The program and arguments that run `command` in a shell and then print
/// the working directory after [`CWD_MARKER`].
pub fn shell_invocation(shell: Option<&str>, command: &str) -> (String, Vec<String>) {
    if cfg!(windows) {
        let shell = shell.unwrap_or("cmd").to_string();
        (
            shell,
            vec![
                "/D".into(),
                "/C".into(),
                format!("{command} & echo {CWD_MARKER}%CD%"),
            ],
        )
    } else {
        let shell = shell
            .map(str::to_string)
            .or_else(|| {
                std::env::var("SHELL")
                    .ok()
                    .filter(|shell| !shell.is_empty())
            })
            .unwrap_or_else(|| "/bin/sh".into());
        (
            shell,
            vec![
                "-c".into(),
                format!(
                    "{command}\n__starlings_status=$?\nprintf '\\n{CWD_MARKER}%s\\n' \"$PWD\"\nexit $__starlings_status"
                ),
            ],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_file_is_the_defaults_and_a_saved_file_reads_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop.toml");
        let defaults = DesktopPrefs::load(&path).unwrap();
        assert_eq!(defaults, DesktopPrefs::default());
        assert!(defaults.tray.enabled && !defaults.tray.close_to_tray);
        assert!(defaults.notifications.enabled && defaults.updates.auto_check);
        assert!(defaults.terminal.enabled && defaults.preview.enabled && !defaults.hud.enabled);

        let mut prefs = defaults;
        prefs.tray.close_to_tray = true;
        prefs.updates.channel = UpdateChannel::Preview;
        prefs.shortcuts.quick_entry = "Alt+Space".into();
        prefs.save(&path).unwrap();
        assert_eq!(DesktopPrefs::load(&path).unwrap(), prefs);
    }

    #[test]
    fn a_partial_file_keeps_the_other_defaults_and_unknown_keys_are_refused() {
        let prefs: DesktopPrefs =
            toml::from_str("[tray]\nclose_to_tray = true\n[updates]\nchannel = \"preview\"\n")
                .unwrap();
        assert!(prefs.tray.enabled && prefs.tray.close_to_tray);
        assert_eq!(prefs.updates.channel, UpdateChannel::Preview);
        assert_eq!(prefs.updates.interval_hours, 24);
        assert!(toml::from_str::<DesktopPrefs>("[tray]\nclose = true\n").is_err());
    }

    #[test]
    fn the_channel_chooses_the_manifest_addresses() {
        let stable = vec!["https://example.test/latest.json".to_string()];
        let mut updates = UpdatePrefs::default();
        assert!(updates.uses_builtin_endpoints());
        assert_eq!(updates.endpoints(&stable), stable);

        updates.channel = UpdateChannel::Preview;
        assert!(!updates.uses_builtin_endpoints());
        assert_eq!(
            updates.endpoints(&stable),
            vec![PREVIEW_UPDATE_ENDPOINT.to_string(), stable[0].clone()]
        );

        updates.endpoint = Some("https://mirror.test/latest.json".into());
        assert_eq!(
            updates.endpoints(&stable)[0],
            "https://mirror.test/latest.json"
        );
        assert_eq!(updates.endpoints(&stable).len(), 3);
    }

    #[test]
    fn only_https_update_addresses_are_accepted() {
        let mut prefs = DesktopPrefs::default();
        prefs.updates.endpoint = Some("http://mirror.test/latest.json".into());
        assert!(prefs.validate().is_err());
        prefs.updates.endpoint = Some("https://mirror.test/latest.json".into());
        assert!(prefs.validate().is_ok());
        prefs.updates.interval_hours = 0;
        assert_eq!(prefs.updates.interval().as_secs(), 3600);
    }

    #[test]
    fn tray_ids_map_to_their_actions() {
        for action in TrayAction::ALL {
            assert_eq!(TrayAction::from_id(action.id()), Some(action));
            assert!(!action.label().is_empty());
        }
        assert_eq!(TrayAction::from_id("tray.quit"), Some(TrayAction::Quit));
        assert_eq!(TrayAction::from_id("other"), None);
    }

    #[test]
    fn notification_settings_decide_per_event_and_focus() {
        let mut prefs = NotificationPrefs::default();
        assert!(prefs.allows("turn_finished", false));
        assert!(!prefs.allows("turn_finished", true));
        prefs.only_unfocused = false;
        assert!(prefs.allows("turn_finished", true));
        prefs.approval_needed = false;
        assert!(!prefs.allows("approval_needed", false));
        prefs.enabled = false;
        assert!(!prefs.allows("question_asked", false));
    }

    #[cfg(unix)]
    #[test]
    fn a_shell_command_reports_its_directory_and_status() {
        let (program, args) = shell_invocation(Some("/bin/sh"), "cd / && false");
        let output = std::process::Command::new(program)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(text.contains(&format!("{CWD_MARKER}/")), "{text}");
    }
}
