//! `[chat]`: how the interactive clients behave. Every key has a default,
//! a slash command that changes it for the session, and `--save` on that
//! command (or `/config set chat.KEY VALUE`) to keep it.

use std::collections::BTreeMap;
use std::path::Path;

use kernel::config::Config;
use serde::{Deserialize, Serialize};
use starlings_tui::chat::{Busy, ReasoningView, Verbosity};

/// The `[chat]` table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ChatSettings {
    /// The editor `/prompt` and Ctrl+G open; empty uses `$VISUAL`, then
    /// `$EDITOR`, then `vi`.
    pub editor: String,
    /// A built-in skin or one of `[chat.skins]`.
    pub skin: String,
    pub timestamps: bool,
    pub statusbar: bool,
    /// Show the battery's charge in the status line.
    pub battery: bool,
    /// `off`, `new`, `all` or `verbose`.
    pub verbose: String,
    /// `hide`, `summary` or `full`.
    pub reasoning: String,
    /// Ring the terminal bell when a turn ends or waits for an answer.
    pub bell: bool,
    /// Send a desktop notification (OSC 9) at the same moments.
    pub notify: bool,
    /// Report the mouse wheel to the chat (the terminal's own selection
    /// then needs Shift).
    pub mouse: bool,
    /// `auto`, `iterm`, `kitty` or `off`.
    pub inline_images: String,
    /// `queue`, `steer` or `interrupt`.
    pub busy: String,
    /// `!command` runs a shell command.
    pub shell: bool,
    /// Stop a `!command` after this many seconds; 0 never does.
    pub shell_timeout_secs: u64,
    /// Show the agent's running background commands above the input.
    pub process_dock: bool,
    /// The key that records a spoken message in the full-screen chat
    /// (`ctrl+CHAR`, `alt+CHAR` or `f1`..`f12`); empty turns it off.
    pub push_to_talk: String,
    /// `@path` and `@url` add the file's or page's text to a message.
    pub references: bool,
    /// The most text one reference adds.
    pub reference_max_bytes: usize,
    /// Turns a goal may take by itself; 0 is no limit.
    pub goal_max_turns: u32,
    /// Delete conversations untouched for this many days at start; 0 keeps
    /// them all.
    pub autoprune_days: u32,
    /// The status line's mascot; empty for none.
    pub pet: String,
    /// The personality new conversations start with; empty for none.
    pub personality: String,
    /// `/NAME` runs the text: a prompt, or `!command`.
    pub quick_commands: BTreeMap<String, String>,
    /// `/personality NAME`: instructions added to the system prompt.
    pub personalities: BTreeMap<String, String>,
    /// `/NAME` turns these skills on together.
    pub bundles: BTreeMap<String, Vec<String>>,
    /// Skins of your own: tone name to SGR parameters, over the default.
    pub skins: BTreeMap<String, BTreeMap<String, String>>,
}

impl Default for ChatSettings {
    fn default() -> Self {
        Self {
            editor: String::new(),
            skin: "default".into(),
            timestamps: false,
            statusbar: true,
            battery: false,
            verbose: "all".into(),
            reasoning: "summary".into(),
            bell: false,
            notify: false,
            mouse: false,
            inline_images: "auto".into(),
            busy: "steer".into(),
            shell: true,
            shell_timeout_secs: 0,
            process_dock: true,
            push_to_talk: "ctrl+t".into(),
            references: true,
            reference_max_bytes: 1 << 20,
            goal_max_turns: 0,
            autoprune_days: 0,
            pet: String::new(),
            personality: String::new(),
            quick_commands: BTreeMap::new(),
            personalities: BTreeMap::new(),
            bundles: BTreeMap::new(),
            skins: BTreeMap::new(),
        }
    }
}

impl ChatSettings {
    /// The `[chat]` table of `config`. A table that does not load (an
    /// unknown key, a wrong type) gives the defaults and says why.
    pub fn from_config(config: &Config) -> (Self, Option<String>) {
        if config.chat.is_empty() {
            return (Self::default(), None);
        }
        match config.chat.clone().try_into::<Self>() {
            Ok(settings) => match settings.check() {
                Ok(()) => (settings, None),
                Err(error) => (Self::default(), Some(format!("[chat] is ignored: {error}"))),
            },
            Err(error) => (
                Self::default(),
                Some(format!("[chat] is ignored: {}", error.message())),
            ),
        }
    }

    /// Whether every named choice is one of its values.
    pub fn check(&self) -> Result<(), String> {
        let one_of = |key: &str, value: &str, names: &[&str]| {
            if names.contains(&value) {
                Ok(())
            } else {
                Err(format!(
                    "{key} = \"{value}\" is not one of {}",
                    names.join(", ")
                ))
            }
        };
        one_of("verbose", &self.verbose, Verbosity::NAMES)?;
        one_of("reasoning", &self.reasoning, ReasoningView::NAMES)?;
        one_of("busy", &self.busy, Busy::NAMES)?;
        if !self.push_to_talk.is_empty()
            && starlings_tui::chat::Key::parse(&self.push_to_talk).is_none()
        {
            return Err(format!(
                "push_to_talk = \"{}\" is not a key like ctrl+t, alt+v or f5",
                self.push_to_talk
            ));
        }
        one_of(
            "inline_images",
            &self.inline_images,
            &["auto", "iterm", "kitty", "off"],
        )?;
        for name in self
            .quick_commands
            .keys()
            .chain(self.bundles.keys())
            .chain(self.personalities.keys())
            .chain(self.skins.keys())
        {
            if name.is_empty()
                || !name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            {
                return Err(format!(
                    "`{}` is not a name (letters, digits, - and _)",
                    name.escape_debug()
                ));
            }
        }
        Ok(())
    }

    pub fn verbosity(&self) -> Verbosity {
        Verbosity::parse(&self.verbose).unwrap_or_default()
    }

    pub fn reasoning_view(&self) -> ReasoningView {
        ReasoningView::parse(&self.reasoning).unwrap_or_default()
    }

    pub fn busy_mode(&self) -> Busy {
        Busy::parse(&self.busy).unwrap_or_default()
    }

    /// The `[chat]` table these settings serialise to (defaults left out).
    pub fn table(&self) -> toml::Table {
        let all = toml::Table::try_from(self).unwrap_or_default();
        let defaults = toml::Table::try_from(Self::default()).unwrap_or_default();
        all.into_iter()
            .filter(|(key, value)| defaults.get(key) != Some(value))
            .collect()
    }

    /// Set `key` from the text `value` (`/config set chat.KEY VALUE`): a
    /// TOML value, or bare text for a string key.
    pub fn set(&mut self, key: &str, value: &str) -> Result<(), String> {
        let mut table = toml::Table::try_from(&*self).map_err(|error| error.to_string())?;
        let Some(current) = table.get(key) else {
            return Err(format!(
                "chat.{key} is not a setting; they are {}",
                table.keys().cloned().collect::<Vec<_>>().join(", ")
            ));
        };
        let parsed = format!("value = {value}")
            .parse::<toml::Table>()
            .ok()
            .and_then(|mut parsed| parsed.remove("value"))
            .filter(|parsed| parsed.same_type(current))
            .or_else(|| current.is_str().then(|| toml::Value::String(value.into())))
            .ok_or_else(|| format!("chat.{key} takes a value like {current}"))?;
        table.insert(key.to_string(), parsed);
        let next: Self = table
            .try_into()
            .map_err(|error: toml::de::Error| error.message().to_string())?;
        next.check()?;
        *self = next;
        Ok(())
    }
}

/// Write these settings as the `[chat]` table of the configuration at
/// `path`, keeping every other line. A file that does not exist yet is
/// refused: `starlings setup` writes the first one.
pub fn save(path: &Path, settings: &ChatSettings) -> Result<(), String> {
    let existing = std::fs::read_to_string(path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let mut document: toml_edit::DocumentMut = existing
        .parse()
        .map_err(|error| format!("the configuration is not valid TOML: {error}"))?;
    let table = settings.table();
    if table.is_empty() {
        document.remove("chat");
    } else {
        let text = toml::to_string(&table).map_err(|error| error.to_string())?;
        let parsed: toml_edit::DocumentMut = text
            .parse()
            .map_err(|error| format!("the settings do not serialise: {error}"))?;
        document["chat"] = toml_edit::Item::Table(parsed.as_table().clone());
    }
    let text = document.to_string();
    Config::from_toml(&text)
        .map_err(|error| format!("the new configuration does not load: {error}"))?;
    kernel::config::write_owner_only_atomic(path, text.as_bytes())
        .map_err(|error| format!("cannot write {}: {error}", path.display()))
}

/// Write `settings` as the `[approvals]` table of the configuration file at
/// `path`, keeping the rest of the file; the defaults remove the table.
pub fn save_approvals(
    path: &Path,
    settings: &kernel::approvals::ApprovalSettings,
) -> Result<(), String> {
    let existing = std::fs::read_to_string(path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let mut document: toml_edit::DocumentMut = existing
        .parse()
        .map_err(|error| format!("the configuration is not valid TOML: {error}"))?;
    if settings.is_default() {
        document.remove("approvals");
    } else {
        let text = toml::to_string(settings).map_err(|error| error.to_string())?;
        let parsed: toml_edit::DocumentMut = text
            .parse()
            .map_err(|error| format!("the settings do not serialise: {error}"))?;
        document["approvals"] = toml_edit::Item::Table(parsed.as_table().clone());
    }
    let text = document.to_string();
    Config::from_toml(&text)
        .map_err(|error| format!("the new configuration does not load: {error}"))?;
    kernel::config::write_owner_only_atomic(path, text.as_bytes())
        .map_err(|error| format!("cannot write {}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str =
        "llm_provider = \"anthropic\"\ndefault_model = \"m\"\ndata_dir = \"/tmp/x\"\napi_keys = {}\n";

    fn config(chat: &str) -> Config {
        Config::from_toml(&format!("{BASE}{chat}")).unwrap()
    }

    #[test]
    fn the_chat_table_loads_checks_and_round_trips() {
        let loaded = config(
            "[chat]\nskin = \"ocean\"\ntimestamps = true\nverbose = \"new\"\n\
             [chat.quick_commands]\nstandup = \"Summarise what changed today\"\n",
        );
        let (settings, warning) = ChatSettings::from_config(&loaded);
        assert_eq!(warning, None);
        assert_eq!(settings.skin, "ocean");
        assert!(settings.timestamps);
        assert_eq!(settings.verbosity(), Verbosity::New);
        assert_eq!(
            settings.quick_commands["standup"],
            "Summarise what changed today"
        );
        // Only what differs from the defaults is written.
        let table = settings.table();
        assert_eq!(table.len(), 4, "{table:?}");

        let bad = config("[chat]\nverbose = \"loud\"\n");
        let (settings, warning) = ChatSettings::from_config(&bad);
        assert_eq!(settings, ChatSettings::default());
        assert!(warning
            .unwrap()
            .contains("not one of off, new, all, verbose"));
        let unknown = config("[chat]\nnope = 1\n");
        assert!(ChatSettings::from_config(&unknown)
            .1
            .unwrap()
            .contains("nope"));
    }

    #[test]
    fn a_key_is_set_from_text_and_checked() {
        let mut settings = ChatSettings::default();
        settings.set("bell", "true").unwrap();
        settings.set("skin", "sunset").unwrap();
        settings.set("goal_max_turns", "12").unwrap();
        assert!(settings.bell);
        assert_eq!(settings.skin, "sunset");
        assert_eq!(settings.goal_max_turns, 12);
        assert!(settings
            .set("bell", "maybe")
            .unwrap_err()
            .contains("takes a value like"));
        assert!(settings
            .set("busy", "wait")
            .unwrap_err()
            .contains("not one of"));
        assert!(settings
            .set("nope", "1")
            .unwrap_err()
            .contains("is not a setting"));
    }

    #[test]
    fn saving_keeps_the_rest_of_the_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        std::fs::write(&path, format!("# mine\n{BASE}")).unwrap();
        let settings = ChatSettings {
            skin: "mono".into(),
            ..ChatSettings::default()
        };
        save(&path, &settings).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# mine\n"), "{text}");
        let loaded = ChatSettings::from_config(&Config::from_toml(&text).unwrap()).0;
        assert_eq!(loaded, settings);
        // Back to the defaults: the table goes away.
        save(&path, &ChatSettings::default()).unwrap();
        assert!(!std::fs::read_to_string(&path).unwrap().contains("[chat]"));
    }

    #[test]
    fn approvals_are_saved_as_their_own_table_and_load_back() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        std::fs::write(&path, format!("# mine\n{BASE}")).unwrap();
        let mut approvals = kernel::approvals::ApprovalSettings {
            mode: Some(kernel::approvals::ApprovalMode::Smart),
            ..Default::default()
        };
        approvals.always_allow.push(kernel::approvals::AllowRule {
            tool: "run_command".into(),
            argv: vec!["cargo".into(), "test".into(), "*".into()],
            workspace: Some("/work".into()),
            ..Default::default()
        });
        save_approvals(&path, &approvals).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# mine\n"), "{text}");
        assert_eq!(Config::from_toml(&text).unwrap().approvals, approvals);
        save_approvals(&path, &Default::default()).unwrap();
        assert!(!std::fs::read_to_string(&path)
            .unwrap()
            .contains("[approvals]"));
    }
}
