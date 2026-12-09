//! `--open` / `--guarded`: the security mode of this run (see
//! `docs/SECURITY_MODES.md`).

use kernel::config::SecurityMode;

/// Take `--open` or `--guarded` out of `argv` (they apply to every command)
/// and declare this process a single-user surface whose default is open.
/// Both flags, or an invalid `STARLINGS_SECURITY_MODE`, are an error.
pub fn select(argv: &mut Vec<String>) -> Result<Option<SecurityMode>, String> {
    let end = argv
        .iter()
        .position(|argument| argument == "--")
        .unwrap_or(argv.len());
    let mut flag = None;
    let mut index = 1;
    let mut end = end;
    while index < end {
        let mode = match argv[index].as_str() {
            "--open" => SecurityMode::Open,
            "--guarded" => SecurityMode::Guarded,
            _ => {
                index += 1;
                continue;
            }
        };
        if flag.is_some_and(|chosen| chosen != mode) {
            return Err("--open and --guarded cannot be given together".into());
        }
        flag = Some(mode);
        argv.remove(index);
        end -= 1;
    }
    kernel::config::set_surface_security_mode(SecurityMode::Open, flag)?;
    Ok(flag)
}

/// One line naming the mode in force and where it came from, for `setup`
/// and `doctor`.
pub fn describe(config: &kernel::config::Config) -> String {
    let (mode, source) = config.security_mode_with_source();
    let meaning = match mode {
        SecurityMode::Open => {
            "every tool, no approval prompts, commands on this machine with your permissions"
        }
        SecurityMode::Guarded => "capability profiles, approvals and the process sandbox apply",
    };
    format!("{mode} ({}): {meaning}", source.label())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|argument| argument.to_string()).collect()
    }

    #[test]
    fn the_flags_are_taken_out_and_conflicts_refused() {
        let mut argv = args(&["starlings", "--guarded", "-c", "hi", "--guarded"]);
        assert_eq!(select(&mut argv).unwrap(), Some(SecurityMode::Guarded));
        assert_eq!(argv, args(&["starlings", "-c", "hi"]));
        let mut argv = args(&["starlings", "--open", "--guarded"]);
        assert!(select(&mut argv).is_err());
        let mut argv = args(&["starlings", "--", "--open"]);
        assert_eq!(select(&mut argv).unwrap(), None);
        assert_eq!(argv.len(), 3);
    }
}
