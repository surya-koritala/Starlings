//! `starlings skin` and `starlings pets`: the chat's colours and mascot,
//! kept in the `[chat]` table of the configuration file.

use std::path::Path;

use kernel::config::{config_file_path, Config};
use starlings_tui::chat::SKINS;

use crate::slash::display::{pet_faces, theme, PETS};
use crate::slash::settings::{save, ChatSettings};

const SKIN_USAGE: &str = "\
Usage:
  starlings skin [list]               The skins; the one in use is marked
  starlings skin use <NAME>           Use NAME from now on ([chat] skin)
  starlings skin set <NAME> <TONE> <SGR>
                                      Make or change a skin of your own: one tone's
                                      colour as SGR parameters, such as 1;38;5;80
                                      ([chat.skins.NAME])";

const PETS_USAGE: &str = "\
Usage:
  starlings pets [list]               The mascots; the one in use is marked
  starlings pets use <NAME>           Show NAME in the status line ([chat] pet)
  starlings pets off                  No mascot";

fn load(path: &Path) -> Result<ChatSettings, String> {
    let config = Config::try_load_from(path).map_err(|error| error.to_string())?;
    match ChatSettings::from_config(&config) {
        (settings, None) => Ok(settings),
        (_, Some(problem)) => Err(problem),
    }
}

fn marked(name: &str, current: &str) -> &'static str {
    if name == current {
        "  (in use)"
    } else {
        ""
    }
}

/// The lines of `starlings skin ARGS` for the configuration file at `path`.
pub fn skin(path: &Path, args: &[&str]) -> Result<Vec<String>, String> {
    let mut settings = load(path)?;
    match args {
        [] | ["list"] => {
            let mut lines: Vec<String> = SKINS
                .iter()
                .map(|(name, what, _)| {
                    format!("  {name:<10} {what}{}", marked(name, &settings.skin))
                })
                .collect();
            lines.extend(settings.skins.keys().map(|name| {
                format!(
                    "  {name:<10} your own ([chat.skins]){}",
                    marked(name, &settings.skin)
                )
            }));
            Ok(lines)
        }
        ["use", name] => {
            settings.skin = name.to_string();
            theme(&settings)?;
            save(path, &settings)?;
            Ok(vec![format!("Skin: {name}, in {}", path.display())])
        }
        ["set", name, tone, sgr] => {
            settings
                .skins
                .entry(name.to_string())
                .or_default()
                .insert(tone.to_string(), sgr.to_string());
            let mut check = settings.clone();
            check.skin = name.to_string();
            theme(&check)?;
            save(path, &settings)?;
            Ok(vec![format!(
                "Skin {name}: {tone} = {sgr}. `starlings skin use {name}` puts it on."
            )])
        }
        _ => Err(SKIN_USAGE.into()),
    }
}

/// The lines of `starlings pets ARGS` for the configuration file at `path`.
pub fn pets(path: &Path, args: &[&str]) -> Result<Vec<String>, String> {
    let mut settings = load(path)?;
    match args {
        [] | ["list"] => Ok(PETS
            .iter()
            .map(|(name, resting, working)| {
                format!(
                    "  {name:<10} {resting}   {working}{}",
                    marked(name, &settings.pet)
                )
            })
            .collect()),
        ["use", name] if pet_faces(name).is_some() => {
            settings.pet = name.to_string();
            save(path, &settings)?;
            Ok(vec![format!("A {name} moved into the status line.")])
        }
        ["use", name] => Err(format!(
            "there is no mascot `{}`; `starlings pets` lists them",
            name.escape_debug()
        )),
        ["off"] => {
            settings.pet.clear();
            save(path, &settings)?;
            Ok(vec!["The mascot left the status line.".into()])
        }
        _ => Err(PETS_USAGE.into()),
    }
}

/// Run `starlings skin|pets ARGS`; returns the exit code.
pub fn run(command: &str, args: &[String]) -> i32 {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if matches!(args.first(), Some(&("-h" | "--help" | "help"))) {
        println!(
            "{}",
            if command == "skin" {
                SKIN_USAGE
            } else {
                PETS_USAGE
            }
        );
        return 0;
    }
    let path = config_file_path();
    let result = if command == "skin" {
        skin(&path, &args)
    } else {
        pets(&path, &args)
    };
    match result {
        Ok(lines) => {
            lines.iter().for_each(|line| println!("{line}"));
            0
        }
        Err(error) => {
            eprintln!("starlings {command}: {error}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file() -> (tempfile::TempDir, std::path::PathBuf) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        std::fs::write(
            &path,
            "llm_provider = \"anthropic\"\ndefault_model = \"m\"\ndata_dir = \"/tmp/d\"\n[api_keys]\n",
        )
        .unwrap();
        (directory, path)
    }

    #[test]
    fn a_skin_is_listed_made_and_put_on() {
        let (_directory, path) = file();
        assert!(skin(&path, &[]).unwrap()[0].contains("(in use)"));
        assert!(skin(&path, &["use", "nope"])
            .unwrap_err()
            .contains("no skin"));
        skin(&path, &["set", "mine", "accent", "1;38;5;80"]).unwrap();
        assert!(skin(&path, &["set", "mine", "accent", "red"]).is_err());
        skin(&path, &["use", "mine"]).unwrap();
        let config = Config::try_load_from(&path).unwrap();
        let (settings, _) = ChatSettings::from_config(&config);
        assert_eq!(settings.skin, "mine");
        assert_eq!(settings.skins["mine"]["accent"], "1;38;5;80");
        assert!(skin(&path, &["list"])
            .unwrap()
            .iter()
            .any(|line| line.contains("mine") && line.contains("(in use)")));
    }

    #[test]
    fn a_mascot_is_chosen_and_sent_away() {
        let (_directory, path) = file();
        assert_eq!(pets(&path, &[]).unwrap().len(), PETS.len());
        pets(&path, &["use", "owl"]).unwrap();
        let config = Config::try_load_from(&path).unwrap();
        assert_eq!(ChatSettings::from_config(&config).0.pet, "owl");
        assert!(pets(&path, &["use", "dragon"]).is_err());
        pets(&path, &["off"]).unwrap();
        let config = Config::try_load_from(&path).unwrap();
        assert_eq!(ChatSettings::from_config(&config).0.pet, "");
    }
}
