//! `starlings vault`: the encrypted vault for saved logins and keys.

use std::io::{BufRead, Write};

use kernel::config::Config;
use kernel::vault::Vault;

const USAGE: &str = "\
starlings vault init                Make the encrypted vault (asks for a passphrase)
starlings vault list                Names of the secrets in it
starlings vault set NAME            Store a secret (read from the terminal, not shown)
starlings vault remove NAME         Remove one
starlings vault status              Whether there is a vault and where

The passphrase comes from the variable [vault] passphrase_env names, else
STARLINGS_VAULT_PASSPHRASE, else the terminal. With [vault] passphrase_env set,
agents unlock it at start; in a chat, /vault unlock does.";

/// The passphrase for `config`'s vault from the environment, if given.
pub fn passphrase_from_env(config: &Config) -> Option<String> {
    config
        .vault
        .passphrase_env
        .as_deref()
        .into_iter()
        .chain(["STARLINGS_VAULT_PASSPHRASE"])
        .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
}

/// Read one line from the terminal without echoing it.
fn read_hidden(prompt: &str) -> Result<String, String> {
    eprint!("{prompt}");
    let _ = std::io::stderr().flush();
    #[cfg(unix)]
    let restore = unsafe {
        // SAFETY: plain termios calls on standard input.
        let mut settings: libc::termios = std::mem::zeroed();
        (libc::tcgetattr(0, &mut settings) == 0).then(|| {
            let saved = settings;
            settings.c_lflag &= !libc::ECHO;
            libc::tcsetattr(0, libc::TCSANOW, &settings);
            saved
        })
    };
    let mut line = String::new();
    let read = std::io::stdin().lock().read_line(&mut line);
    #[cfg(unix)]
    if let Some(saved) = restore {
        // SAFETY: restores the settings read above.
        unsafe { libc::tcsetattr(0, libc::TCSANOW, &saved) };
    }
    eprintln!();
    read.map_err(|error| error.to_string())?;
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}

fn passphrase(config: &Config, confirm: bool) -> Result<String, String> {
    if let Some(passphrase) = passphrase_from_env(config) {
        return Ok(passphrase);
    }
    let first = read_hidden("Vault passphrase: ")?;
    if confirm && read_hidden("Again: ")? != first {
        return Err("the passphrases differ".into());
    }
    Ok(first)
}

fn command(args: &[String]) -> Result<String, String> {
    let config = Config::try_load().map_err(|error| error.to_string())?;
    let data_dir = &config.data_dir;
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["init"] => {
            Vault::create(data_dir, &passphrase(&config, true)?)?;
            Ok(format!("Vault made: {}", Vault::path(data_dir).display()))
        }
        ["status"] => Ok(if Vault::exists(data_dir) {
            format!("Vault: {}", Vault::path(data_dir).display())
        } else {
            "No vault yet: `starlings vault init` makes one.".into()
        }),
        ["list"] => {
            let vault = Vault::unlock(data_dir, &passphrase(&config, false)?)?;
            let names = vault.names();
            Ok(if names.is_empty() {
                "The vault is empty.".into()
            } else {
                names.join("\n")
            })
        }
        ["set", name] => {
            let vault = Vault::unlock(data_dir, &passphrase(&config, false)?)?;
            let value = read_hidden(&format!("Secret for {name}: "))?;
            if value.is_empty() {
                return Err("nothing stored: the secret is empty".into());
            }
            vault.set(name, &value)?;
            Ok(format!("Stored {name}."))
        }
        ["remove", name] => {
            let vault = Vault::unlock(data_dir, &passphrase(&config, false)?)?;
            Ok(if vault.remove(name)? {
                format!("Removed {name}.")
            } else {
                format!("No secret is named {name}.")
            })
        }
        _ => Err(USAGE.into()),
    }
}

/// Run `starlings vault ARGS`; returns the exit status.
pub fn run(args: &[String]) -> i32 {
    if args.is_empty()
        || args
            .iter()
            .any(|arg| matches!(arg.as_str(), "-h" | "--help" | "help"))
    {
        println!("{USAGE}");
        return 0;
    }
    match command(args) {
        Ok(text) => {
            println!("{text}");
            0
        }
        Err(error) => {
            eprintln!("starlings vault: {error}");
            1
        }
    }
}
