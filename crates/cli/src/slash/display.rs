//! Commands that change how the chat shows things: the skin, the status
//! line, timestamps, how much of the tools' work is shown, the mascot and
//! the command palette.

use starlings_tui::chat::{Busy, Choice, Theme, Verbosity, SKINS};

use super::settings::ChatSettings;
use super::{catalog, client, save_flag, text, toggle, ClientEffect};
use crate::commands::{Chat, Outcome};

/// The mascots: name, face at rest, face at work.
pub const PETS: &[(&str, &str, &str)] = &[
    ("cat", "ᓚᘏᗢ", "ᓚᘏᗢ…"),
    ("owl", "(o,o)", "(O,O)"),
    ("crab", "(\\/)!_!(\\/)", "(\\/)o_o(\\/)"),
    ("starling", "<')", "<'>"),
    ("robot", "[o_o]", "[^_^]"),
    ("ghost", ".-.", "'o'"),
];

/// `/model` with nothing after it: the provider's models to pick from.
pub async fn model_picker(chat: &Chat) -> Outcome {
    let listing = match crate::models::list_models(&chat.config).await {
        Ok(listing) => listing,
        Err(error) => return text(format!("{error}\n{}", crate::model_switch::USAGE)),
    };
    let items = model_choices(&listing);
    let mut shown = Vec::new();
    if let Some(error) = &listing.discovery_error {
        shown.push(format!("The model list could not be read: {error}"));
    }
    client(
        shown,
        ClientEffect::Choose {
            title: format!(
                "Models of {} (now {}). Switch with /model MODEL or /model PROVIDER:MODEL (--save keeps it).",
                listing.provider_name, listing.configured_model
            ),
            items,
        },
    )
}

/// One entry per model of `listing`; picking it runs `/model ID`.
pub fn model_choices(listing: &crate::models::ModelListing) -> Vec<Choice> {
    listing
        .models
        .iter()
        .map(|model| {
            let mut detail = model
                .context_window
                .map(|tokens| format!("{}k context", tokens / 1000))
                .unwrap_or_default();
            if model.id == listing.configured_model {
                detail = if detail.is_empty() {
                    "in use".into()
                } else {
                    format!("{detail} · in use")
                };
            }
            Choice {
                label: model.id.clone(),
                detail,
                key: model.id.clone(),
                run: starlings_tui::chat::ChoiceRun::Command(format!("/model {}", model.id)),
            }
        })
        .collect()
}

/// The faces of the mascot named `name`.
pub fn pet_faces(name: &str) -> Option<(String, String)> {
    PETS.iter()
        .find(|(known, _, _)| *known == name)
        .map(|(_, resting, working)| (resting.to_string(), working.to_string()))
}

/// The theme `settings.skin` names: a built-in one, or one of
/// `[chat.skins]` (its tones over the default skin's).
pub fn theme(settings: &ChatSettings) -> Result<Theme, String> {
    if let Some(theme) = Theme::skin(&settings.skin) {
        return Ok(theme);
    }
    let tones = settings.skins.get(&settings.skin).ok_or_else(|| {
        format!(
            "there is no skin `{}`; the skins are {}",
            settings.skin.escape_debug(),
            skin_names(settings).join(", ")
        )
    })?;
    Theme::default().with_tones(
        tones
            .iter()
            .map(|(tone, sgr)| (tone.as_str(), sgr.as_str())),
    )
}

fn skin_names(settings: &ChatSettings) -> Vec<String> {
    SKINS
        .iter()
        .map(|(name, _, _)| name.to_string())
        .chain(settings.skins.keys().cloned())
        .collect()
}

/// `/skin [NAME] [--save]`.
pub fn skin(chat: &mut Chat, words: &[&str]) -> Outcome {
    let (words, save) = save_flag(words);
    let current = chat.session.settings();
    match words.as_slice() {
        [] => {
            let mut shown: Vec<String> = SKINS
                .iter()
                .map(|(name, what, _)| {
                    format!(
                        "  {name:<10} {what}{}",
                        if *name == current.skin {
                            "  (in use)"
                        } else {
                            ""
                        }
                    )
                })
                .collect();
            for name in current.skins.keys() {
                shown.push(format!(
                    "  {name:<10} from [chat.skins]{}",
                    if *name == current.skin {
                        "  (in use)"
                    } else {
                        ""
                    }
                ));
            }
            shown.push("Use: /skin NAME [--save]".into());
            super::lines(shown)
        }
        [name] => {
            let mut next = current;
            next.skin = name.to_string();
            match theme(&next) {
                Ok(_) => {
                    chat.session.lock().settings.skin = name.to_string();
                    text(format!("Skin: {name}.{}", chat.session.keep(save)))
                }
                Err(error) => text(error),
            }
        }
        _ => text("Use: /skin [NAME] [--save]"),
    }
}

/// `/statusbar [on|off|battery on|off] [--save]`.
pub fn statusbar(chat: &mut Chat, words: &[&str]) -> Outcome {
    let (words, save) = save_flag(words);
    let mut state = chat.session.lock();
    let said = match words.as_slice() {
        ["battery", rest @ ..] if rest.len() <= 1 => {
            let Some(on) = toggle(rest.first().copied(), state.settings.battery) else {
                return text("Use: /statusbar battery [on|off]");
            };
            state.settings.battery = on;
            if on && super::host::battery().is_none() {
                "Battery on, but this machine reports no battery.".to_string()
            } else {
                format!(
                    "Battery in the status line: {}.",
                    if on { "on" } else { "off" }
                )
            }
        }
        rest if rest.len() <= 1 => {
            let Some(on) = toggle(rest.first().copied(), state.settings.statusbar) else {
                return text("Use: /statusbar [on|off|battery on|off] [--save]");
            };
            state.settings.statusbar = on;
            format!("Status line: {}.", if on { "on" } else { "off" })
        }
        _ => return text("Use: /statusbar [on|off|battery on|off] [--save]"),
    };
    drop(state);
    text(format!("{said}{}", chat.session.keep(save)))
}

/// `/timestamps [on|off|status] [--save]`.
pub fn timestamps(chat: &mut Chat, words: &[&str]) -> Outcome {
    let (words, save) = save_flag(words);
    let current = chat.session.lock().settings.timestamps;
    let on = match words.as_slice() {
        ["status"] => {
            return text(format!(
                "Timestamps: {}.",
                if current { "on" } else { "off" }
            ))
        }
        rest if rest.len() <= 1 => match toggle(rest.first().copied(), current) {
            Some(on) => on,
            None => return text("Use: /timestamps [on|off|status] [--save]"),
        },
        _ => return text("Use: /timestamps [on|off|status] [--save]"),
    };
    chat.session.lock().settings.timestamps = on;
    text(format!(
        "Timestamps: {}.{}",
        if on { "on" } else { "off" },
        chat.session.keep(save)
    ))
}

/// One of `names` chosen by `words`: the word itself, or the one after
/// `current` when there is none.
fn pick(words: &[&str], names: &[&'static str], current: &str) -> Option<&'static str> {
    match words {
        [] => {
            let at = names.iter().position(|name| *name == current).unwrap_or(0);
            Some(names[(at + 1) % names.len()])
        }
        [word] => names.iter().copied().find(|name| name == word),
        _ => None,
    }
}

/// `/verbose [off|new|all|verbose] [--save]`: with no word, the next level.
pub fn verbose(chat: &mut Chat, words: &[&str]) -> Outcome {
    let (words, save) = save_flag(words);
    let words: Vec<&str> = words
        .into_iter()
        .map(|word| if word == "focus" { "new" } else { word })
        .collect();
    let current = chat.session.lock().settings.verbose.clone();
    let Some(level) = pick(&words, Verbosity::NAMES, &current) else {
        return text("Use: /verbose [off|new|all|verbose] [--save]");
    };
    chat.session.lock().settings.verbose = level.to_string();
    text(format!(
        "Tool display: {level} ({}).{}",
        match level {
            "off" => "tool calls are not shown; a refused or failed one still is",
            "new" => "a call is shown when the tool changes",
            "all" => "every call with the start of its result",
            _ => "every call with its whole arguments and more of its result",
        },
        chat.session.keep(save)
    ))
}

/// `/busy [queue|steer|interrupt|status] [--save]`.
pub fn busy(chat: &mut Chat, words: &[&str]) -> Outcome {
    let (words, save) = save_flag(words);
    let current = chat.session.lock().settings.busy.clone();
    let explain = |mode: &str| match mode {
        "queue" => "a message typed while the agent works waits for the turn to end",
        "interrupt" => "a message typed while the agent works stops the turn and goes next",
        _ => "a message typed while the agent works joins the running turn",
    };
    match words.as_slice() {
        [] | ["status"] => text(format!("Busy mode: {current} ({}).", explain(&current))),
        [mode] if Busy::parse(mode).is_some() => {
            chat.session.lock().settings.busy = mode.to_string();
            text(format!(
                "Busy mode: {mode} ({}).{}",
                explain(mode),
                chat.session.keep(save)
            ))
        }
        _ => text("Use: /busy [queue|steer|interrupt|status] [--save]"),
    }
}

/// `/pet [NAME|off|list] [--save]`.
pub fn pet(chat: &mut Chat, words: &[&str]) -> Outcome {
    let (words, save) = save_flag(words);
    let current = chat.session.lock().settings.pet.clone();
    let chosen = match words.as_slice() {
        ["list"] => {
            return super::lines(
                PETS.iter()
                    .map(|(name, resting, working)| format!("  {name:<10} {resting}   {working}"))
                    .collect(),
            )
        }
        [] | ["toggle"] if current.is_empty() => PETS[0].0.to_string(),
        [] | ["toggle"] | ["off"] => String::new(),
        [name] if pet_faces(name).is_some() => name.to_string(),
        _ => return text("Use: /pet [NAME|off|list] [--save]; /pet list shows them"),
    };
    chat.session.lock().settings.pet = chosen.clone();
    text(format!(
        "{}{}",
        if chosen.is_empty() {
            "The mascot left the status line.".to_string()
        } else {
            format!("A {chosen} moved into the status line.")
        },
        chat.session.keep(save)
    ))
}

/// `/palette`: every command, to pick one. A command that takes an argument
/// is put in the input; one that takes none runs.
pub fn palette() -> Outcome {
    let items = catalog()
        .iter()
        .filter(|(usage, _)| usage.starts_with('/') && !usage.starts_with("/palette"))
        .map(|(usage, description)| {
            let name = usage.split_whitespace().next().unwrap_or(usage);
            let takes_argument = usage.len() > name.len();
            Choice {
                label: usage.to_string(),
                detail: description.to_string(),
                key: name.trim_start_matches('/').to_string(),
                run: if takes_argument {
                    starlings_tui::chat::ChoiceRun::Draft(format!("{name} "))
                } else {
                    starlings_tui::chat::ChoiceRun::Command(name.to_string())
                },
            }
        })
        .collect();
    client(
        Vec::new(),
        ClientEffect::Choose {
            title: "Commands".into(),
            items,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_model_picker_offers_each_model_and_marks_the_one_in_use() {
        use kernel::connector::{ModelInfo, ModelSource, ProviderCapabilities, ToolCallTier};
        let model = |id: &str| {
            let mut info =
                ModelInfo::new(id, ProviderCapabilities::default(), ModelSource::Discovered);
            info.context_window = Some(200_000);
            info
        };
        let listing = crate::models::ModelListing {
            provider: "anthropic".into(),
            provider_name: "Anthropic".into(),
            configured_model: "small".into(),
            tool_tier: ToolCallTier::Native,
            discovery_error: None,
            models: vec![model("small"), model("large")],
        };
        let choices = model_choices(&listing);
        assert_eq!(choices.len(), 2);
        assert_eq!(choices[0].detail, "200k context · in use");
        assert_eq!(choices[1].detail, "200k context");
        assert_eq!(
            choices[1].run,
            starlings_tui::chat::ChoiceRun::Command("/model large".into())
        );
    }

    #[test]
    fn a_skin_is_built_in_or_from_the_settings_and_never_raw() {
        let mut settings = ChatSettings::default();
        assert!(theme(&settings).is_ok());
        settings.skin = "ocean".into();
        assert!(theme(&settings).is_ok());
        settings.skin = "mine".into();
        assert!(theme(&settings)
            .unwrap_err()
            .contains("there is no skin `mine`"));
        settings.skins.insert(
            "mine".into(),
            [("accent".to_string(), "1;38;5;200".to_string())].into(),
        );
        let mut mine = theme(&settings).unwrap();
        mine.color = true;
        assert_eq!(mine.sgr(starlings_tui::chat::Tone::Accent), "1;38;5;200");
        // A skin can colour text and nothing else.
        settings.skins.insert(
            "mine".into(),
            [("accent".to_string(), "0m\x1b]0;title\x07".to_string())].into(),
        );
        assert!(theme(&settings)
            .unwrap_err()
            .contains("digits and semicolons"));
        settings.skins.insert(
            "mine".into(),
            [("glow".to_string(), "1".to_string())].into(),
        );
        assert!(theme(&settings).unwrap_err().contains("unknown tone"));
    }

    #[test]
    fn the_next_level_follows_the_current_one() {
        assert_eq!(pick(&[], Verbosity::NAMES, "all"), Some("verbose"));
        assert_eq!(pick(&[], Verbosity::NAMES, "verbose"), Some("off"));
        assert_eq!(pick(&["new"], Verbosity::NAMES, "all"), Some("new"));
        assert_eq!(pick(&["loud"], Verbosity::NAMES, "all"), None);
    }

    #[test]
    fn the_palette_lists_every_slash_command_once() {
        let Outcome {
            effect: crate::commands::Effect::Client(ClientEffect::Choose { items, .. }),
            ..
        } = palette()
        else {
            panic!("the palette is a picker");
        };
        assert!(items.iter().any(|item| item.label.starts_with("/goal")));
        assert!(items.iter().all(|item| item.label.starts_with('/')));
    }
}
