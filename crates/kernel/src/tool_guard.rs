//! Tool behaviour guards: the repeat detector of the agent loop, read
//! de-duplication, and the file guards (`[tools]` in `config.toml`).
//!
//! Linux analogue: the soft-lockup watchdog (a task that spins without
//! progress is reported, and optionally stopped) and the page cache's
//! change detection (`i_version`): a writer that holds a stale view of a
//! file is told to read it again instead of overwriting someone else's
//! change. None of this is a security boundary; every call these guards see
//! has already passed the syscall gate.

pub mod files;
pub mod fuzzy;

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::connector::StandardMessage;
use crate::resources::opaque_identity;

pub use files::FileGuard;

fn default_true() -> bool {
    true
}

/// `[tools]`: how the agent loop and the file tools behave.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ToolBehaviourSettings {
    /// `[tools.loop_guard]`: the repeat detector.
    pub loop_guard: LoopGuardSettings,
    /// `[tools.files]`: read de-duplication, the stale-write guard, fuzzy
    /// matching and the checks run after a write.
    pub files: FileGuardSettings,
}

impl ToolBehaviourSettings {
    /// Whether nothing is set (the table is then left out when saving).
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

/// `[tools.loop_guard]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LoopGuardSettings {
    /// Watch for a model repeating the same call with the same result.
    pub enabled: bool,
    /// Identical repeats after which the result carries a warning. `0`
    /// never warns.
    pub warn_after: u32,
    /// Identical repeats after which the turn ends. `0` never ends a turn.
    pub stop_after: u32,
    /// How many of the turn's latest calls are compared.
    pub window: u32,
}

impl Default for LoopGuardSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            warn_after: 3,
            stop_after: 0,
            window: 20,
        }
    }
}

/// `[tools.files]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FileGuardSettings {
    /// Answer a repeated, unchanged `read_file` with a short note while the
    /// earlier result is still in the model's context.
    pub read_dedup: bool,
    /// Refuse a write to a file that changed on disk since the agent last
    /// read it.
    pub stale_write_guard: bool,
    /// Let `edit_file` and `apply_patch` match text that differs only in
    /// trailing whitespace, indentation or typographic quotes and dashes.
    pub fuzzy_match: bool,
    /// Check JSON and TOML files after a write.
    pub lint_builtin: bool,
    /// `[tools.files.lint]`: a command per file extension, run after a write
    /// as a sandboxed `run_command` of the same agent. `{path}` is the
    /// written file.
    pub lint: BTreeMap<String, Vec<String>>,
}

impl Default for FileGuardSettings {
    fn default() -> Self {
        Self {
            read_dedup: default_true(),
            stale_write_guard: true,
            fuzzy_match: true,
            lint_builtin: true,
            lint: BTreeMap::new(),
        }
    }
}

/// The settings and the per-agent file state shared by the broker (file
/// guards) and the executors (loop guard, read de-duplication).
#[derive(Default)]
pub struct ToolGuard {
    settings: std::sync::RwLock<Arc<ToolBehaviourSettings>>,
    /// Per-agent file state.
    pub files: FileGuard,
}

impl ToolGuard {
    /// Install the operator's settings.
    pub fn configure(&self, settings: ToolBehaviourSettings) {
        *self
            .settings
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::new(settings);
    }

    /// The settings in force.
    pub fn settings(&self) -> Arc<ToolBehaviourSettings> {
        self.settings
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

fn canonical(value: &serde_json::Value, out: &mut String) {
    match value {
        serde_json::Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for key in keys {
                out.push_str(&serde_json::Value::String(key.clone()).to_string());
                out.push(':');
                canonical(&map[key], out);
                out.push(',');
            }
            out.push('}');
        }
        serde_json::Value::Array(items) => {
            out.push('[');
            for item in items {
                canonical(item, out);
                out.push(',');
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}

/// The identity of a call: its tool and its arguments with object keys in
/// one order, so two spellings of the same call compare equal.
pub fn call_key(name: &str, arguments: &serde_json::Value) -> String {
    let mut text = format!("{name}\0");
    canonical(arguments, &mut text);
    opaque_identity(text.as_bytes())
}

/// What the loop guard makes of a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopVerdict {
    /// Nothing to say.
    Clear,
    /// The call and its result were seen this many times: warn the model.
    Warn(usize),
    /// Seen this many times, and the operator asked for a stop.
    Stop(usize),
}

/// Detects a model that makes the same call and gets the same result again
/// and again within one turn, directly or while alternating with others.
#[derive(Debug, Clone, Default)]
pub struct LoopGuard {
    settings: LoopGuardSettings,
    recent: VecDeque<(String, String)>,
}

impl LoopGuard {
    /// A guard with these settings.
    pub fn new(settings: LoopGuardSettings) -> Self {
        Self {
            settings,
            recent: VecDeque::new(),
        }
    }

    /// Forget the calls of the turn that ended.
    pub fn reset(&mut self) {
        self.recent.clear();
    }

    /// Record one answered call (`key` from [`call_key`]) and judge it.
    pub fn observe(&mut self, key: &str, result: &str) -> LoopVerdict {
        if !self.settings.enabled {
            return LoopVerdict::Clear;
        }
        let entry = (key.to_string(), opaque_identity(result.as_bytes()));
        let window = self
            .settings
            .window
            .max(self.settings.warn_after)
            .max(self.settings.stop_after)
            .max(1) as usize;
        self.recent.push_back(entry);
        while self.recent.len() > window {
            self.recent.pop_front();
        }
        let latest = self.recent.back().expect("just pushed");
        let repeats = self.recent.iter().filter(|seen| *seen == latest).count();
        let reached = |limit: u32| limit > 0 && repeats >= limit as usize;
        if reached(self.settings.stop_after) {
            LoopVerdict::Stop(repeats)
        } else if reached(self.settings.warn_after) {
            LoopVerdict::Warn(repeats)
        } else {
            LoopVerdict::Clear
        }
    }
}

/// The note appended to a repeated call's result.
pub fn loop_warning(tool: &str, repeats: usize) -> String {
    format!(
        "\n\n[loop guard] You have made this exact `{tool}` call {repeats} times in this turn and got the same result each time. Repeating it will not change the result: use what you have, try a different approach, or give your answer."
    )
}

/// The reason a turn ended at the loop guard's stop threshold.
pub fn loop_stop_text(tool: &str, repeats: usize) -> String {
    format!(
        "Stopped: the same `{tool}` call was made {repeats} times in this turn with the same result (the `[tools.loop_guard] stop_after` limit)."
    )
}

struct SeenRead {
    call_id: String,
    result: String,
    message: String,
}

/// Remembers the file reads whose full result is in the conversation, so a
/// repeated read of an unchanged file is answered with a short note. A read
/// is only shortened while the message that holds the earlier result is
/// still in the context, unchanged.
#[derive(Default)]
pub struct ReadMemo {
    seen: HashMap<String, SeenRead>,
}

impl ReadMemo {
    /// The note that replaces `result` when the same read (`key`) returned
    /// the same content earlier and that result is still in `messages`.
    pub fn unchanged(
        &self,
        key: &str,
        result: &str,
        messages: &[StandardMessage],
    ) -> Option<String> {
        let seen = self.seen.get(key)?;
        if seen.result != opaque_identity(result.as_bytes()) {
            return None;
        }
        messages
            .iter()
            .any(|message| {
                message.tool_call_id.as_deref() == Some(seen.call_id.as_str())
                    && opaque_identity(message.content.as_bytes()) == seen.message
            })
            .then(|| {
                serde_json::json!({
                    "unchanged": true,
                    "note": "This file has not changed since your last read with the same arguments; that result is still in the conversation above. Use it instead of reading again.",
                })
                .to_string()
            })
    }

    /// Record that the read `key` returned `result`, kept in the
    /// conversation as `message` under `call_id`.
    pub fn remember(&mut self, key: String, call_id: &str, result: &str, message: &str) {
        self.seen.insert(
            key,
            SeenRead {
                call_id: call_id.to_string(),
                result: opaque_identity(result.as_bytes()),
                message: opaque_identity(message.as_bytes()),
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn settings_default_to_on_and_round_trip() {
        let settings: ToolBehaviourSettings = toml::from_str("").unwrap();
        assert!(settings.is_default());
        assert!(settings.loop_guard.enabled && settings.loop_guard.stop_after == 0);
        assert!(settings.files.read_dedup && settings.files.fuzzy_match);
        let settings: ToolBehaviourSettings = toml::from_str(
            "[loop_guard]\nwarn_after = 2\nstop_after = 4\n[files]\nread_dedup = false\n[files.lint]\npy = [\"python3\", \"-m\", \"py_compile\", \"{path}\"]\n",
        )
        .unwrap();
        assert_eq!(settings.loop_guard.stop_after, 4);
        assert!(!settings.files.read_dedup);
        assert_eq!(settings.files.lint["py"].len(), 4);
        assert!(toml::from_str::<ToolBehaviourSettings>("[files]\nnope = 1\n").is_err());
    }

    #[test]
    fn the_call_key_ignores_argument_order() {
        let a = call_key("read_file", &json!({"path": "a", "offset": 1}));
        let b = call_key(
            "read_file",
            &serde_json::from_str(r#"{"offset": 1, "path": "a"}"#).unwrap(),
        );
        assert_eq!(a, b);
        assert_ne!(a, call_key("read_file", &json!({"path": "b", "offset": 1})));
        assert_ne!(a, call_key("grep", &json!({"path": "a", "offset": 1})));
    }

    #[test]
    fn identical_repeats_warn_then_stop() {
        let mut guard = LoopGuard::new(LoopGuardSettings {
            stop_after: 4,
            ..LoopGuardSettings::default()
        });
        let key = call_key("grep", &json!({"pattern": "x"}));
        assert_eq!(guard.observe(&key, "none"), LoopVerdict::Clear);
        assert_eq!(guard.observe(&key, "none"), LoopVerdict::Clear);
        assert_eq!(guard.observe(&key, "none"), LoopVerdict::Warn(3));
        assert_eq!(guard.observe(&key, "none"), LoopVerdict::Stop(4));
        guard.reset();
        assert_eq!(guard.observe(&key, "none"), LoopVerdict::Clear);
    }

    #[test]
    fn a_changing_result_is_progress_and_alternation_is_not() {
        let mut guard = LoopGuard::new(LoopGuardSettings::default());
        let key = call_key("run_command", &json!({"command": "make"}));
        for round in 0..6 {
            assert_eq!(
                guard.observe(&key, &format!("error {round}")),
                LoopVerdict::Clear
            );
        }
        let other = call_key("read_file", &json!({"path": "a"}));
        let mut verdicts = Vec::new();
        for _ in 0..3 {
            verdicts.push(guard.observe(&key, "same"));
            verdicts.push(guard.observe(&other, "text"));
        }
        assert_eq!(verdicts[4], LoopVerdict::Warn(3));
        assert_eq!(verdicts[5], LoopVerdict::Warn(3));
    }

    #[test]
    fn the_window_bounds_what_is_compared_and_off_is_off() {
        let mut guard = LoopGuard::new(LoopGuardSettings {
            window: 3,
            ..LoopGuardSettings::default()
        });
        let key = call_key("a", &json!({}));
        guard.observe(&key, "r");
        guard.observe(&key, "r");
        for other in 0..3 {
            guard.observe(&call_key("b", &json!({"n": other})), "r");
        }
        assert_eq!(guard.observe(&key, "r"), LoopVerdict::Clear);

        let mut off = LoopGuard::new(LoopGuardSettings {
            enabled: false,
            ..LoopGuardSettings::default()
        });
        for _ in 0..10 {
            assert_eq!(off.observe(&key, "r"), LoopVerdict::Clear);
        }
    }

    #[test]
    fn a_read_is_shortened_only_while_its_earlier_result_is_in_context() {
        let mut memo = ReadMemo::default();
        let key = call_key("read_file", &json!({"path": "a.txt"}));
        let earlier = StandardMessage::tool_result("call-1", "{\"content\":\"one\"}");
        assert!(memo
            .unchanged(
                &key,
                "{\"content\":\"one\"}",
                std::slice::from_ref(&earlier)
            )
            .is_none());
        memo.remember(
            key.clone(),
            "call-1",
            "{\"content\":\"one\"}",
            &earlier.content,
        );

        let note = memo
            .unchanged(
                &key,
                "{\"content\":\"one\"}",
                std::slice::from_ref(&earlier),
            )
            .unwrap();
        assert!(note.contains("\"unchanged\":true"));
        // The file changed.
        assert!(memo
            .unchanged(
                &key,
                "{\"content\":\"two\"}",
                std::slice::from_ref(&earlier)
            )
            .is_none());
        // The earlier result was paged out or shortened.
        assert!(memo.unchanged(&key, "{\"content\":\"one\"}", &[]).is_none());
        let shortened = StandardMessage::tool_result("call-1", "[shortened]");
        assert!(memo
            .unchanged(&key, "{\"content\":\"one\"}", &[shortened])
            .is_none());
    }
}
