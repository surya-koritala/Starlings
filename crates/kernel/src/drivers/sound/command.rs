//! Operator-configured local commands: argv templates run directly (never
//! through a shell), with a timeout and a private scratch directory.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

/// What a finished command wrote.
#[derive(Debug, Clone, Default)]
pub struct Output {
    /// Standard output.
    pub stdout: Vec<u8>,
    /// Standard error.
    pub stderr: Vec<u8>,
}

/// A directory removed when dropped.
pub struct Scratch(PathBuf);

impl Scratch {
    /// A new private directory under the system's temporary directory.
    pub fn new() -> Result<Self, String> {
        let path = std::env::temp_dir().join(format!("starlings-voice-{}", uuid::Uuid::new_v4()));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder
            .create(&path)
            .map_err(|error| format!("cannot create {}: {error}", path.display()))?;
        Ok(Self(path))
    }

    /// The directory.
    pub fn path(&self) -> &Path {
        &self.0
    }

    /// A path in the directory, as text.
    pub fn file(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Where program `name` is: a path as given, else the first match on `PATH`.
pub fn find_program(name: &str) -> Option<PathBuf> {
    if name.trim().is_empty() {
        return None;
    }
    let direct = Path::new(name);
    if direct.components().count() > 1 {
        return direct.is_file().then(|| direct.to_path_buf());
    }
    let extensions: &[&str] = if cfg!(windows) {
        &["", ".exe", ".cmd", ".bat"]
    } else {
        &[""]
    };
    std::env::split_paths(&std::env::var_os("PATH")?)
        .flat_map(|directory| {
            extensions
                .iter()
                .map(move |extension| directory.join(format!("{name}{extension}")))
        })
        .find(|candidate| candidate.is_file())
}

/// Fill `{name}` placeholders of an argv template. An argument whose
/// placeholder has an empty value is left out, together with the flag
/// before it (`--language {language}` disappears when no language is set).
pub fn expand(template: &[String], values: &[(&str, &str)]) -> Result<Vec<String>, String> {
    let mut argv: Vec<String> = Vec::new();
    let mut flag_before = false;
    for argument in template {
        let mut filled = argument.clone();
        let mut empty = false;
        for (name, value) in values {
            let placeholder = format!("{{{name}}}");
            if filled.contains(&placeholder) {
                empty |= value.is_empty();
                filled = filled.replace(&placeholder, value);
            }
        }
        if empty {
            if flag_before {
                argv.pop();
            }
            flag_before = false;
            continue;
        }
        flag_before = filled == *argument && filled.starts_with('-') && !argv.is_empty();
        argv.push(filled);
    }
    if argv.is_empty() {
        return Err("the command is empty".into());
    }
    Ok(argv)
}

/// Whether `template` names placeholder `name`.
pub fn uses(template: &[String], name: &str) -> bool {
    let placeholder = format!("{{{name}}}");
    template
        .iter()
        .any(|argument| argument.contains(&placeholder))
}

/// Run `argv` with `stdin`, for at most `timeout`. A non-zero exit is an
/// error that names the program and the end of what it wrote.
pub async fn run(
    argv: &[String],
    stdin: Option<&[u8]>,
    timeout: Duration,
) -> Result<Output, String> {
    let program = argv.first().ok_or("the command is empty")?;
    let mut child = tokio::process::Command::new(program)
        .args(&argv[1..])
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| format!("cannot run {program}: {error}"))?;
    if let (Some(input), Some(mut pipe)) = (stdin, child.stdin.take()) {
        let input = input.to_vec();
        tokio::spawn(async move {
            let _ = pipe.write_all(&input).await;
            let _ = pipe.shutdown().await;
        });
    }
    let output = tokio::time::timeout(timeout, child.wait_with_output())
        .await
        .map_err(|_| format!("{program} timed out after {} seconds", timeout.as_secs()))?
        .map_err(|error| format!("{program} failed: {error}"))?;
    if !output.status.success() {
        let text = String::from_utf8_lossy(if output.stderr.is_empty() {
            &output.stdout
        } else {
            &output.stderr
        });
        let tail: String = text
            .trim()
            .chars()
            .rev()
            .take(300)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        return Err(format!("{program} exited with {}: {tail}", output.status));
    }
    Ok(Output {
        stdout: output.stdout,
        stderr: output.stderr,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Write an executable script at `path`. The file is written by a child
    /// process so no thread of the test holds it open for writing when
    /// another starts a program (which would fail with "text file busy").
    #[cfg(unix)]
    pub(crate) fn write_program(path: &Path, text: &str) {
        use std::io::Write as _;
        let mut child = std::process::Command::new("sh")
            .args(["-c", "cat > \"$0\" && chmod 755 \"$0\""])
            .arg(path)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
        assert!(child.wait().unwrap().success());
    }

    fn template(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| (*part).to_string()).collect()
    }

    #[test]
    fn placeholders_fill_and_empty_ones_take_their_flag_along() {
        let argv = expand(
            &template(&[
                "whisper",
                "{input}",
                "--language",
                "{language}",
                "--model",
                "{model}",
                "-q",
            ]),
            &[("input", "a b.wav"), ("language", ""), ("model", "base")],
        )
        .unwrap();
        assert_eq!(argv, ["whisper", "a b.wav", "--model", "base", "-q"]);
        // A value is one argument whatever it contains: nothing is parsed by a shell.
        let argv = expand(
            &template(&["say", "{text}"]),
            &[("text", "hi; rm -rf $HOME")],
        )
        .unwrap();
        assert_eq!(argv, ["say", "hi; rm -rf $HOME"]);
        assert!(expand(&[], &[]).is_err());
        assert!(uses(&template(&["x", "--out={output}"]), "output"));
        assert!(!uses(&template(&["x"]), "output"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_command_gets_stdin_and_fails_with_its_message_or_on_time() {
        let out = run(
            &template(&["cat"]),
            Some(b"spoken"),
            Duration::from_secs(10),
        )
        .await
        .unwrap();
        assert_eq!(out.stdout, b"spoken");
        let failed = run(
            &template(&["sh", "-c", "echo broken >&2; exit 3"]),
            None,
            Duration::from_secs(10),
        )
        .await
        .unwrap_err();
        assert!(
            failed.contains("broken") && failed.contains("sh"),
            "{failed}"
        );
        let late = run(&template(&["sleep", "5"]), None, Duration::from_millis(100))
            .await
            .unwrap_err();
        assert!(late.contains("timed out"), "{late}");
        assert!(run(
            &template(&["/nonexistent/program"]),
            None,
            Duration::from_secs(1)
        )
        .await
        .is_err());
        assert!(find_program("sh").is_some() && find_program("no-such-program-here").is_none());
        let scratch = Scratch::new().unwrap();
        let path = scratch.path().to_path_buf();
        assert!(path.is_dir());
        drop(scratch);
        assert!(!path.exists());
    }
}
