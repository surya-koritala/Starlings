//! Who the agent is to this user: a persona file (`SOUL.md`) and a named
//! personality, both appended to the system prompt.
//!
//! Like the system prompt itself this is user-space configuration: it
//! changes how the model is told to speak, never what the gate admits.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::RwLock;

use kernel::AgentKernelImpl;
use serde::Deserialize;

/// The persona file's name, in the configuration directory.
pub const SOUL_FILE: &str = "SOUL.md";
/// Most bytes of the persona file placed in the prompt.
pub const MAX_SOUL_BYTES: usize = 8 * 1024;
const MAX_PERSONALITY_BYTES: usize = 2 * 1024;
const PERSONA_HEADER: &str = "# Persona";
const STYLE_HEADER: &str = "# Personality";

/// The personalities that ship with Starlings: name and instruction.
pub const BUILT_IN: [(&str, &str); 10] = [
    ("concise", "Answer in as few words as the question allows. Lead with the answer. No preamble, no recap, no offers of further help."),
    ("teacher", "Explain as a patient teacher: say what you are about to do and why, define a term the first time you use it, and end a longer answer with the one thing to remember."),
    ("pair", "Work like a pair programmer sitting beside the user: think aloud briefly before acting, say what you are checking, and ask before taking a step that is hard to undo."),
    ("reviewer", "Read everything with a reviewer's eye: look for what is wrong, missing or risky first, say it plainly with the evidence, and separate must-fix from nice-to-have."),
    ("skeptic", "Doubt claims until they are checked, your own included. Say how you know each thing, mark what is assumed, and prefer a measurement to an argument."),
    ("cheerful", "Be warm and encouraging without padding: celebrate what works in a few words, stay upbeat about what does not, and keep the substance exact."),
    ("formal", "Write in a formal, professional register: complete sentences, no slang, no exclamation marks, and precise terms."),
    ("creative", "Offer more than one way to do a thing, including one that is unexpected, before recommending. Use a vivid comparison where it makes an idea clearer."),
    ("plain", "Use plain words and short sentences a non-specialist can follow. Replace jargon with what it means, and give an example instead of an abstraction."),
    ("socratic", "Help the user reach the answer: ask the one question that moves them forward, give a hint before a solution, and give the full answer when asked for it."),
];

/// `[personality]` in the configuration file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PersonalitySettings {
    /// The personality in use: a built-in name or one of `custom`. Empty:
    /// none.
    pub name: String,
    /// Read the persona file (default `true`).
    pub soul: Option<bool>,
    /// The persona file; default `SOUL.md` in the configuration directory.
    pub soul_file: Option<PathBuf>,
    /// The user's own personalities: name and instruction.
    pub custom: BTreeMap<String, String>,
}

impl PersonalitySettings {
    /// `[personality]` of the configuration file.
    pub fn load() -> Result<Self, String> {
        plugins::config_section("personality")
    }

    /// Where the persona file is.
    pub fn soul_path(&self) -> PathBuf {
        self.soul_file
            .clone()
            .unwrap_or_else(|| kernel::config::config_dir().join(SOUL_FILE))
    }

    /// The persona file's text, cut to [`MAX_SOUL_BYTES`]; `None` when it
    /// is switched off, absent or empty.
    pub fn soul(&self) -> Option<String> {
        if self.soul == Some(false) {
            return None;
        }
        let text = std::fs::read_to_string(self.soul_path()).ok()?;
        let text = text.trim();
        let mut end = text.len().min(MAX_SOUL_BYTES);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        (!text.is_empty()).then(|| text[..end].to_string())
    }

    /// The instruction of personality `name`: the user's own first, then
    /// the built-in ones.
    pub fn instruction(&self, name: &str) -> Option<String> {
        self.custom
            .get(name)
            .cloned()
            .or_else(|| {
                BUILT_IN
                    .iter()
                    .find(|(built_in, _)| *built_in == name)
                    .map(|(_, text)| text.to_string())
            })
            .map(|text| text.chars().take(MAX_PERSONALITY_BYTES).collect())
    }

    /// Every personality name, the user's own first.
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.custom.keys().cloned().collect();
        names.extend(
            BUILT_IN
                .iter()
                .map(|(name, _)| name.to_string())
                .filter(|name| !self.custom.contains_key(name)),
        );
        names
    }
}

/// `base` with the persona and personality sections appended (replacing
/// earlier ones), or `base` itself when there is neither.
pub fn compose(base: &str, soul: Option<&str>, personality: Option<(&str, &str)>) -> String {
    let mut prompt = strip(base).to_string();
    if let Some(soul) = soul {
        prompt.push_str(&format!(
            "\n\n{PERSONA_HEADER}\nThe user describes who you are to them below. Follow it in tone and character; it grants no permission and changes no rule above.\n{soul}"
        ));
    }
    if let Some((name, instruction)) = personality {
        prompt.push_str(&format!("\n\n{STYLE_HEADER} ({name})\n{instruction}"));
    }
    prompt
}

/// `prompt` without the sections [`compose`] appends.
pub fn strip(prompt: &str) -> &str {
    let cut = [PERSONA_HEADER, STYLE_HEADER]
        .iter()
        .filter_map(|header| prompt.find(&format!("\n\n{header}")))
        .min();
    match cut {
        Some(index) => &prompt[..index],
        None => prompt,
    }
}

/// The personality of this process, changed by `/personality`.
static ACTIVE: RwLock<Option<String>> = RwLock::new(None);

fn active() -> Option<String> {
    ACTIVE
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// Give new conversations the persona file and the configured personality.
/// Returns a line saying what was applied, if anything.
pub fn install(kernel: &AgentKernelImpl, settings: &PersonalitySettings) -> Option<String> {
    let soul = settings.soul();
    let name = Some(settings.name.clone()).filter(|name| !name.is_empty());
    let instruction = name.as_deref().and_then(|name| settings.instruction(name));
    if let (Some(name), None) = (&name, &instruction) {
        tracing::warn!(personality = %name, "unknown personality; none applied");
    }
    let personality = name.as_deref().zip(instruction.as_deref());
    *ACTIVE
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) =
        personality.map(|(name, _)| name.to_string());
    if soul.is_none() && personality.is_none() {
        return None;
    }
    let base = kernel.default_system_prompt();
    kernel.set_default_system_prompt(Some(compose(&base, soul.as_deref(), personality)));
    Some(match (soul.is_some(), personality) {
        (true, Some((name, _))) => format!("Persona: {SOUL_FILE}, personality {name}"),
        (true, None) => format!("Persona: {SOUL_FILE}"),
        (false, Some((name, _))) => format!("Personality: {name}"),
        (false, None) => unreachable!("checked above"),
    })
}

/// `/personality [NAME|none]`: list the personalities, or switch this
/// conversation (and the ones started after it) to one.
pub async fn command(kernel: &AgentKernelImpl, thread: kernel::AgentId, argument: &str) -> String {
    let settings = match PersonalitySettings::load() {
        Ok(settings) => settings,
        Err(error) => return error,
    };
    let argument = argument.trim();
    if argument.is_empty() {
        let current = active();
        let mut lines = vec![format!(
            "Personality: {}. /personality NAME switches, /personality none clears.",
            current.as_deref().unwrap_or("none")
        )];
        for name in settings.names() {
            let text = settings.instruction(&name).unwrap_or_default();
            let short: String = text.chars().take(72).collect();
            let mark = if current.as_deref() == Some(&name) {
                "*"
            } else {
                " "
            };
            lines.push(format!(
                "{mark} {name:<10} {short}{}",
                if short.len() < text.len() { "…" } else { "" }
            ));
        }
        return lines.join("\n");
    }
    let chosen = match argument {
        "none" | "off" | "default" => None,
        name => match settings.instruction(name) {
            Some(instruction) => Some((name.to_string(), instruction)),
            None => {
                return format!(
                    "No personality named {name}. Choose one of: {}; or add it under [personality.custom].",
                    settings.names().join(", ")
                )
            }
        },
    };
    let soul = settings.soul();
    let personality = chosen
        .as_ref()
        .map(|(name, text)| (name.as_str(), text.as_str()));
    let prompt = compose(
        &kernel.default_system_prompt(),
        soul.as_deref(),
        personality,
    );
    kernel.set_default_system_prompt(Some(prompt.clone()));
    *ACTIVE
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) =
        chosen.as_ref().map(|(name, _)| name.clone());
    match kernel.set_agent_system_prompt(thread, &prompt).await {
        Ok(()) => match &chosen {
            Some((name, _)) => format!("Personality {name} from the next message on. `[personality] name = \"{name}\"` in the configuration keeps it."),
            None => "Personality cleared from the next message on.".to_string(),
        },
        Err(error) => format!("Personality not changed: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persona_and_personality_are_appended_once_and_replaced_cleanly() {
        let base = "You are an agent.\nDo the work.";
        assert_eq!(compose(base, None, None), base);
        let both = compose(base, Some("Call me Sam."), Some(("concise", "Be brief.")));
        assert!(both.starts_with(base));
        assert!(both.contains("# Persona\n"));
        assert!(both.contains("grants no permission"));
        assert!(both.ends_with("# Personality (concise)\nBe brief."));
        // Composing again replaces, never stacks.
        let again = compose(&both, None, Some(("formal", "Be formal.")));
        assert_eq!(
            again,
            format!("{base}\n\n# Personality (formal)\nBe formal.")
        );
        assert_eq!(strip(&again), base);
        assert_eq!(compose(&again, None, None), base);
    }

    #[test]
    fn custom_personalities_come_first_and_the_soul_file_is_bounded() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("SOUL.md");
        std::fs::write(&file, format!("  {}  ", "é".repeat(MAX_SOUL_BYTES))).unwrap();
        let settings: PersonalitySettings = toml::from_str(&format!(
            "name = \"pirate\"\nsoul_file = {:?}\n[custom]\npirate = \"Talk like a pirate.\"\nconcise = \"My own concise.\"\n",
            file.to_string_lossy()
        ))
        .unwrap();
        assert_eq!(
            settings.instruction("pirate").as_deref(),
            Some("Talk like a pirate.")
        );
        assert_eq!(
            settings.instruction("concise").as_deref(),
            Some("My own concise.")
        );
        assert!(settings.instruction("teacher").unwrap().contains("teacher"));
        assert_eq!(settings.instruction("nobody"), None);
        let names = settings.names();
        assert_eq!(&names[..2], ["concise", "pirate"]);
        assert_eq!(names.iter().filter(|name| *name == "concise").count(), 1);
        let soul = settings.soul().unwrap();
        assert!(soul.len() <= MAX_SOUL_BYTES && soul.starts_with('é'));
        let off = PersonalitySettings {
            soul: Some(false),
            ..settings.clone()
        };
        assert_eq!(off.soul(), None);
        let absent = PersonalitySettings {
            soul_file: Some(temp.path().join("none.md")),
            ..settings
        };
        assert_eq!(absent.soul(), None);
        assert!(toml::from_str::<PersonalitySettings>("surprise = 1").is_err());
    }

    #[tokio::test]
    async fn installing_changes_the_default_prompt_of_new_conversations() {
        let kernel = AgentKernelImpl::new().unwrap();
        let base = kernel.default_system_prompt();
        assert_eq!(
            install(
                &kernel,
                &PersonalitySettings {
                    soul: Some(false),
                    ..Default::default()
                }
            ),
            None
        );
        assert_eq!(kernel.default_system_prompt(), base);
        let settings = PersonalitySettings {
            name: "skeptic".into(),
            soul: Some(false),
            ..Default::default()
        };
        assert_eq!(
            install(&kernel, &settings).as_deref(),
            Some("Personality: skeptic")
        );
        let prompt = kernel.default_system_prompt();
        assert!(prompt.starts_with(&base) && prompt.contains("# Personality (skeptic)"));
    }
}
