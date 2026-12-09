//! What the chat runs on the person's own machine for them: a shell
//! command (`!cmd`), their editor, the clipboard, git and `starlings`
//! subcommands. These are the operator's own actions, like typing the
//! command in another terminal; nothing here is reachable by a model.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use base64::Engine as _;
use starlings_tui::chat::sanitize_lines;

/// What a process printed and how it ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ran {
    /// Standard output then standard error, made inert for a terminal.
    pub output: String,
    /// The exit status; `None` when it was stopped (a signal, the time limit).
    pub code: Option<i32>,
    pub timed_out: bool,
}

impl Ran {
    pub fn ok(&self) -> bool {
        self.code == Some(0)
    }
}

/// Run `program` with `args` in `cwd`, without a terminal: its input is
/// empty and its output is collected. `timeout` of zero waits for it.
pub async fn run(
    program: &Path,
    args: &[String],
    cwd: Option<&Path>,
    timeout: Duration,
) -> Result<Ran, String> {
    let mut command = tokio::process::Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let child = command
        .spawn()
        .map_err(|error| format!("cannot run {}: {error}", program.display()))?;
    let waited = child.wait_with_output();
    let (output, timed_out) = if timeout.is_zero() {
        (Some(waited.await), false)
    } else {
        match tokio::time::timeout(timeout, waited).await {
            Ok(output) => (Some(output), false),
            // Dropping the wait kills the process (`kill_on_drop`).
            Err(_) => (None, true),
        }
    };
    let Some(output) = output else {
        return Ok(Ran {
            output: String::new(),
            code: None,
            timed_out,
        });
    };
    let output = output.map_err(|error| format!("{} failed: {error}", program.display()))?;
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    let errors = String::from_utf8_lossy(&output.stderr);
    if !errors.trim().is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&errors);
    }
    Ok(Ran {
        output: sanitize_lines(text.trim_end()).into_owned(),
        code: output.status.code(),
        timed_out,
    })
}

/// The person's shell and the flag that makes it run one command.
pub fn shell() -> (PathBuf, &'static str) {
    if cfg!(windows) {
        (
            std::env::var_os("COMSPEC")
                .map(PathBuf::from)
                .unwrap_or_else(|| "cmd.exe".into()),
            "/C",
        )
    } else {
        (
            std::env::var_os("SHELL")
                .map(PathBuf::from)
                .filter(|shell| shell.is_absolute())
                .unwrap_or_else(|| "/bin/sh".into()),
            "-c",
        )
    }
}

/// Run `command` in the person's shell (`!command`).
pub async fn shell_command(
    command: &str,
    cwd: Option<&Path>,
    timeout: Duration,
) -> Result<Ran, String> {
    let (shell, flag) = shell();
    run(
        &shell,
        &[flag.to_string(), command.to_string()],
        cwd,
        timeout,
    )
    .await
}

/// `git ARGS` in `cwd`.
pub async fn git(cwd: Option<&Path>, args: &[&str]) -> Result<Ran, String> {
    let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    run(Path::new("git"), &args, cwd, Duration::from_secs(60)).await
}

/// The `starlings` program: the one running when it is `starlings`, else
/// the one next to it, else the one on `PATH`.
pub fn starlings_program() -> PathBuf {
    let name = if cfg!(windows) {
        "starlings.exe"
    } else {
        "starlings"
    };
    let current = std::env::current_exe().ok();
    if let Some(current) = &current {
        if current.file_name().is_some_and(|file| file == name) {
            return current.clone();
        }
        if let Some(beside) = current.parent().map(|parent| parent.join(name)) {
            if beside.is_file() {
                return beside;
            }
        }
    }
    PathBuf::from(name)
}

/// The editor command: `configured`, else `$VISUAL`, `$EDITOR`, `vi`
/// (`notepad` on Windows), split into the program and its arguments.
pub fn editor_command(configured: &str) -> Vec<String> {
    let chosen = [
        Some(configured.to_string()),
        std::env::var("VISUAL").ok(),
        std::env::var("EDITOR").ok(),
    ]
    .into_iter()
    .flatten()
    .find(|candidate| !candidate.trim().is_empty())
    .unwrap_or_else(|| if cfg!(windows) { "notepad" } else { "vi" }.to_string());
    chosen.split_whitespace().map(str::to_string).collect()
}

/// Open `editor` on a file holding `initial` and return what it holds when
/// the editor exits, trimmed. The editor takes over the terminal: the
/// caller leaves its own screen mode first.
pub fn compose(editor: &[String], initial: &str) -> Result<String, String> {
    let (program, args) = editor.split_first().ok_or("no editor is set")?;
    let file = tempfile::Builder::new()
        .prefix("starlings-message-")
        .suffix(".md")
        .tempfile()
        .map_err(|error| format!("cannot create a file to edit: {error}"))?;
    std::fs::write(file.path(), initial)
        .map_err(|error| format!("cannot write the file to edit: {error}"))?;
    let status = std::process::Command::new(program)
        .args(args)
        .arg(file.path())
        .status()
        .map_err(|error| format!("cannot run the editor `{program}`: {error}"))?;
    if !status.success() {
        return Err(format!(
            "the editor `{program}` ended with {status}; nothing was sent"
        ));
    }
    let text = std::fs::read_to_string(file.path())
        .map_err(|error| format!("cannot read the edited file: {error}"))?;
    Ok(text.trim().to_string())
}

/// The OSC 52 sequence that puts `text` on the clipboard of the terminal
/// the chat runs in (also through SSH and tmux, where they allow it).
pub fn osc52(text: &str) -> String {
    format!(
        "\x1b]52;c;{}\x07",
        base64::engine::general_purpose::STANDARD.encode(text.as_bytes())
    )
}

/// The clipboard programs of this system, most specific first: program,
/// arguments.
fn copy_programs() -> Vec<(&'static str, Vec<&'static str>)> {
    if cfg!(target_os = "macos") {
        vec![("pbcopy", vec![])]
    } else if cfg!(windows) {
        vec![("clip.exe", vec![])]
    } else {
        vec![
            ("wl-copy", vec![]),
            ("xclip", vec!["-selection", "clipboard"]),
            ("xsel", vec!["--clipboard", "--input"]),
        ]
    }
}

/// Put `text` on the system clipboard with `program` (and its arguments)
/// when given, else with the first clipboard program found. `Err` when none
/// ran; the caller still has [`osc52`].
pub fn clipboard_copy(text: &str, program: Option<&[String]>) -> Result<String, String> {
    use std::io::Write as _;
    let candidates: Vec<(String, Vec<String>)> = match program {
        Some([program, args @ ..]) => vec![(program.clone(), args.to_vec())],
        Some([]) => Vec::new(),
        None => copy_programs()
            .into_iter()
            .map(|(program, args)| {
                (
                    program.to_string(),
                    args.into_iter().map(str::to_string).collect(),
                )
            })
            .collect(),
    };
    for (program, args) in candidates {
        let Ok(mut child) = std::process::Command::new(&program)
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            continue;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        if child.wait().is_ok_and(|status| status.success()) {
            return Ok(program);
        }
    }
    Err("no clipboard program ran".into())
}

/// The image on the system clipboard as PNG bytes.
pub fn clipboard_image(program: Option<&[String]>) -> Result<Vec<u8>, String> {
    let candidates: Vec<(String, Vec<String>)> = match program {
        Some([program, args @ ..]) => vec![(program.clone(), args.to_vec())],
        Some([]) => Vec::new(),
        None if cfg!(target_os = "macos") => vec![
            ("pngpaste".into(), vec!["-".into()]),
            (
                "osascript".into(),
                vec![
                    "-e".into(),
                    "set png to (the clipboard as «class PNGf»)".into(),
                    "-e".into(),
                    "set out to (open for access POSIX file \"/dev/stdout\" with write permission)"
                        .into(),
                    "-e".into(),
                    "write png to out".into(),
                ],
            ),
        ],
        None if cfg!(windows) => vec![(
            "powershell".into(),
            vec![
                "-NoProfile".into(),
                "-Command".into(),
                "Add-Type -AssemblyName System.Windows.Forms; $i=[Windows.Forms.Clipboard]::GetImage(); if($i){$m=New-Object IO.MemoryStream; $i.Save($m,[Drawing.Imaging.ImageFormat]::Png); [Console]::OpenStandardOutput().Write($m.ToArray(),0,$m.Length)}".into(),
            ],
        )],
        None => vec![
            (
                "wl-paste".into(),
                vec!["--type".into(), "image/png".into()],
            ),
            (
                "xclip".into(),
                vec![
                    "-selection".into(),
                    "clipboard".into(),
                    "-t".into(),
                    "image/png".into(),
                    "-o".into(),
                ],
            ),
        ],
    };
    for (program, args) in candidates {
        let Ok(output) = std::process::Command::new(&program)
            .args(&args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
        else {
            continue;
        };
        if output.status.success() && !output.stdout.is_empty() {
            return Ok(output.stdout);
        }
    }
    Err("there is no image on the clipboard (or no clipboard program to read it with)".into())
}

/// The media type `bytes` carry the signature of, among the image types a
/// turn takes.
pub fn image_type(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', ..] => Some("image/gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        _ => None,
    }
}

/// The battery's charge (`82%`, `82%+` while charging), where the system
/// reports one.
pub fn battery() -> Option<String> {
    if cfg!(target_os = "linux") {
        let supplies = std::fs::read_dir("/sys/class/power_supply").ok()?;
        for supply in supplies.flatten() {
            let path = supply.path();
            let Ok(capacity) = std::fs::read_to_string(path.join("capacity")) else {
                continue;
            };
            let Ok(percent) = capacity.trim().parse::<u8>() else {
                continue;
            };
            let charging = std::fs::read_to_string(path.join("status"))
                .is_ok_and(|status| status.trim() == "Charging");
            return Some(format!("{percent}%{}", if charging { "+" } else { "" }));
        }
        None
    } else if cfg!(target_os = "macos") {
        let output = std::process::Command::new("pmset")
            .args(["-g", "batt"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&output.stdout);
        let end = text.find('%')?;
        let start = text[..end]
            .rfind(|c: char| !c.is_ascii_digit())
            .map_or(0, |index| index + 1);
        let percent = text[start..end].parse::<u8>().ok()?;
        let charging = text.contains("AC Power") || text.contains("; charging");
        Some(format!("{percent}%{}", if charging { "+" } else { "" }))
    } else {
        None
    }
}

/// The sequence that asks the terminal for a desktop notification (OSC 9)
/// saying `message`; only printable ASCII of it is sent.
pub fn notification(message: &str) -> String {
    let message: String = message
        .chars()
        .filter(|c| c.is_ascii_graphic() || *c == ' ')
        .take(120)
        .collect();
    format!("\x1b]9;{message}\x07")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_command_runs_without_a_terminal_and_its_output_is_inert() {
        let ran = shell_command(
            "printf 'out\\033[2J\\n'; printf 'err\\n' >&2; exit 3",
            None,
            Duration::ZERO,
        )
        .await
        .unwrap();
        assert_eq!(ran.output, "out␛[2J\nerr");
        assert_eq!(ran.code, Some(3));
        assert!(!ran.ok());
        let slow = shell_command("sleep 30", None, Duration::from_millis(100))
            .await
            .unwrap();
        assert!(slow.timed_out);
    }

    #[test]
    fn the_editor_is_run_on_a_file_and_its_text_comes_back() {
        let directory = tempfile::tempdir().unwrap();
        let script = directory.path().join("editor.sh");
        std::fs::write(
            &script,
            "#!/bin/sh\nprintf ' from the editor\\n' >> \"$1\"\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let editor = editor_command(&script.display().to_string());
        assert_eq!(compose(&editor, "draft").unwrap(), "draft from the editor");
        let failing = editor_command("false");
        assert!(compose(&failing, "draft")
            .unwrap_err()
            .contains("nothing was sent"));
    }

    #[test]
    fn clipboard_sequences_carry_only_encoded_text() {
        assert_eq!(osc52("hi\x1b[2J"), "\x1b]52;c;aGkbWzJK\x07");
        assert_eq!(notification("done\x07\x1b]0;x"), "\x1b]9;done]0;x\x07");
        assert_eq!(image_type(b"\x89PNG\r\n"), Some("image/png"));
        assert_eq!(image_type(b"plain"), None);
    }
}
