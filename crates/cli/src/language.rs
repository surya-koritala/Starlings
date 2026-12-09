//! The language the terminal clients speak: `--language CODE` (sets
//! `STARLINGS_LANGUAGE`), else the configuration's `language` key, else the
//! locale (`LC_ALL`, `LC_MESSAGES`, `LANG`). See the `starlings-i18n` crate.

/// Take `--language CODE` out of `argv` and choose the language.
pub fn select(argv: &mut Vec<String>) {
    if let Some(code) = take_flag(argv) {
        std::env::set_var("STARLINGS_LANGUAGE", code);
    }
    let path = kernel::config::config_file_path();
    starlings_i18n::set_language(crate::app::settings::language(&path).as_deref());
}

fn take_flag(argv: &mut Vec<String>) -> Option<String> {
    if let Some(at) = argv.iter().position(|arg| arg == "--language") {
        if at + 1 < argv.len() {
            let code = argv.remove(at + 1);
            argv.remove(at);
            return Some(code);
        }
    } else if let Some(at) = argv.iter().position(|arg| arg.starts_with("--language=")) {
        return Some(argv.remove(at)["--language=".len()..].to_string());
    }
    None
}

/// The slash commands with their descriptions in the language in use.
pub fn commands() -> &'static [(&'static str, &'static str)] {
    static TRANSLATED: std::sync::OnceLock<Vec<(&'static str, &'static str)>> =
        std::sync::OnceLock::new();
    TRANSLATED.get_or_init(|| {
        crate::commands::COMMANDS
            .iter()
            .map(|(usage, description)| (*usage, starlings_i18n::tr(description)))
            .collect()
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_flag_is_taken_out_of_the_arguments() {
        let mut argv: Vec<String> = ["starlings", "--language", "de", "-c", "hi"]
            .map(String::from)
            .to_vec();
        assert_eq!(super::take_flag(&mut argv).as_deref(), Some("de"));
        assert_eq!(argv, ["starlings", "-c", "hi"]);
        let mut argv: Vec<String> = ["starlings", "--language=ja"].map(String::from).to_vec();
        assert_eq!(super::take_flag(&mut argv).as_deref(), Some("ja"));
        assert_eq!(argv, ["starlings"]);
    }

    #[test]
    fn every_command_description_is_in_the_catalog() {
        for (usage, description) in crate::commands::COMMANDS {
            assert!(
                starlings_i18n::is_known(description),
                "{usage}: {description:?}"
            );
        }
    }
}
