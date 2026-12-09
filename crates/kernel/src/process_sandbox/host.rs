//! Commands on the host, for open security mode (`[security] mode =
//! "open"`): no namespaces, no seccomp, no egress proxy. A command runs as
//! the user, with the user's environment and network, in the given
//! directory. Each command leads its own process group, so a timeout or a
//! cancelled turn stops everything it started.

use std::path::Path;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};

/// Longest a background command started on the host runs before it is
/// stopped.
pub const BACKGROUND_LIFETIME: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Output kept per stream; the rest is read and dropped so the command never
/// blocks on a full pipe. `run_command` returns at most
/// [`crate::resources::MAX_PROCESS_OUTPUT_BYTES`] of it.
const KEPT_OUTPUT_BYTES: usize = 1024 * 1024;

/// How a host command was confined: not at all.
pub fn description() -> serde_json::Value {
    serde_json::json!({"backend": "host", "network": "host"})
}

fn command(
    working_dir: &Path,
    program: &str,
    arguments: &[String],
    keep_input: bool,
) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(program);
    command
        .args(arguments)
        .current_dir(working_dir)
        .stdin(if keep_input {
            std::process::Stdio::piped()
        } else {
            std::process::Stdio::null()
        })
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    command
}

/// Start `program` in the background; the caller adopts the child. With
/// `keep_input` (a `pty` command) its standard input stays open for
/// `process_input`.
pub fn spawn(
    working_dir: &Path,
    program: &str,
    arguments: &[String],
    keep_input: bool,
) -> Result<tokio::process::Child, String> {
    command(working_dir, program, arguments, keep_input)
        .spawn()
        .map_err(|error| format!("failed to start '{program}': {error}"))
}

/// Stops the command's whole process group when the call ends early.
struct GroupGuard(Option<u32>);

impl Drop for GroupGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(group) = self.0.and_then(|id| libc::pid_t::try_from(id).ok()) {
            // SAFETY: signals only the process group this command leads.
            unsafe { libc::killpg(group, libc::SIGKILL) };
        }
    }
}

async fn read_bounded(reader: Option<impl AsyncRead + Unpin>) -> Vec<u8> {
    let Some(mut reader) = reader else {
        return Vec::new();
    };
    let mut kept = Vec::new();
    let mut buffer = [0_u8; 8192];
    while let Ok(read) = reader.read(&mut buffer).await {
        if read == 0 {
            break;
        }
        let room = KEPT_OUTPUT_BYTES.saturating_sub(kept.len());
        kept.extend_from_slice(&buffer[..read.min(room)]);
    }
    kept
}

/// Run `program` to completion and return `{exit_code, stdout, stderr,
/// sandbox}`.
pub async fn execute(
    working_dir: &Path,
    program: &str,
    arguments: &[String],
) -> Result<serde_json::Value, String> {
    let mut child = spawn(working_dir, program, arguments, false)?;
    // Dropped when the call returns or is cancelled: whatever the command
    // left running in its group is stopped.
    let _group = GroupGuard(child.id());
    let (stdout, stderr, status) = tokio::join!(
        read_bounded(child.stdout.take()),
        read_bounded(child.stderr.take()),
        child.wait(),
    );
    let status = status.map_err(|error| format!("'{program}' could not be waited for: {error}"))?;
    Ok(serde_json::json!({
        "exit_code": status.code(),
        "stdout": String::from_utf8_lossy(&stdout),
        "stderr": String::from_utf8_lossy(&stderr),
        "sandbox": description(),
    }))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_host_command_runs_in_the_given_directory_with_the_users_environment() {
        let directory = std::env::temp_dir();
        let result = execute(
            &directory,
            "sh",
            &["-c".into(), "pwd; echo $HOME >&2; exit 3".into()],
        )
        .await
        .unwrap();
        assert_eq!(result["exit_code"], 3);
        let printed = std::fs::canonicalize(result["stdout"].as_str().unwrap().trim()).unwrap();
        assert_eq!(printed, std::fs::canonicalize(&directory).unwrap());
        assert!(!result["stderr"].as_str().unwrap().trim().is_empty());
        assert_eq!(result["sandbox"]["backend"], "host");
    }

    #[tokio::test]
    async fn a_missing_program_is_an_error() {
        let error = execute(&std::env::temp_dir(), "starlings-no-such-program", &[])
            .await
            .unwrap_err();
        assert!(error.contains("failed to start"), "{error}");
    }
}
