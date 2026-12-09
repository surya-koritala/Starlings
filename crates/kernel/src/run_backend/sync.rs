//! File sync between an agent's local workspace and a run backend.
//!
//! Before a command, local files that changed since the last sync are sent
//! as one tar stream and locally deleted files are removed on the backend.
//! After it, files the backend changed are fetched and files it deleted are
//! removed locally. The first sync fetches backend files the workspace does
//! not have and never overwrites a local file. Symbolic links are not
//! followed or created, and Starlings' own workspace state is never written
//! from the backend.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use base64::Engine as _;

use super::{shell_quote, BackendSession};

/// Top-level names never written from a backend.
const NEVER_PULLED: &[&str] = &[
    ".starlings",
    ".ai-agent-os",
    ".starlings-managed",
    ".aiagentos-managed",
];
const DELETE_BATCH: usize = 200;

/// What one sync moved.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Moved {
    pub files: usize,
    /// Files left for the next sync by `sync_max_bytes`.
    pub deferred: usize,
}

#[derive(Default)]
pub struct SyncState {
    /// Local files as last seen in sync with the backend.
    local: BTreeMap<String, (u64, Option<SystemTime>)>,
    /// Backend files at the last pull.
    remote: BTreeSet<String>,
    pulled_once: bool,
}

struct LocalFile {
    path: String,
    size: u64,
    modified: Option<SystemTime>,
    executable: bool,
}

fn walk(root: &Path, exclude: &[String]) -> Vec<LocalFile> {
    let mut files = Vec::new();
    let mut pending = vec![PathBuf::new()];
    while let Some(relative) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(root.join(&relative)) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if exclude.contains(&name) || name.contains('\n') {
                continue;
            }
            // `file_type` does not follow links, so a link is neither.
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = relative.join(&name);
            if kind.is_dir() {
                pending.push(path);
            } else if kind.is_file() {
                let Ok(metadata) = entry.metadata() else {
                    continue;
                };
                #[cfg(unix)]
                let executable = {
                    use std::os::unix::fs::PermissionsExt;
                    metadata.permissions().mode() & 0o111 != 0
                };
                #[cfg(not(unix))]
                let executable = false;
                files.push(LocalFile {
                    path: path.to_string_lossy().replace('\\', "/"),
                    size: metadata.len(),
                    modified: metadata.modified().ok(),
                    executable,
                });
            }
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    files
}

fn octal(field: &mut [u8], value: u64) {
    let text = format!("{value:0width$o}", width = field.len() - 1);
    field[..text.len()].copy_from_slice(text.as_bytes());
}

fn tar_header(name: &[u8], size: u64, mode: u64, mtime: u64, kind: u8) -> [u8; 512] {
    let mut header = [0_u8; 512];
    header[..name.len().min(100)].copy_from_slice(&name[..name.len().min(100)]);
    octal(&mut header[100..108], mode);
    octal(&mut header[108..116], 0);
    octal(&mut header[116..124], 0);
    octal(&mut header[124..136], size);
    octal(&mut header[136..148], mtime);
    header[148..156].fill(b' ');
    header[156] = kind;
    header[257..265].copy_from_slice(b"ustar  \0");
    let sum: u64 = header.iter().map(|byte| u64::from(*byte)).sum();
    let text = format!("{sum:06o}\0 ");
    header[148..156].copy_from_slice(text.as_bytes());
    header
}

fn pad(archive: &mut Vec<u8>) {
    archive.resize(archive.len().div_ceil(512) * 512, 0);
}

/// Append one regular file to a tar stream (GNU long names past 100 bytes).
fn tar_append(archive: &mut Vec<u8>, path: &str, bytes: &[u8], mode: u64, mtime: u64) {
    if path.len() > 100 {
        let mut name = path.as_bytes().to_vec();
        name.push(0);
        archive.extend_from_slice(&tar_header(
            b"././@LongLink",
            name.len() as u64,
            0o644,
            0,
            b'L',
        ));
        archive.extend_from_slice(&name);
        pad(archive);
    }
    archive.extend_from_slice(&tar_header(
        path.as_bytes(),
        bytes.len() as u64,
        mode,
        mtime,
        b'0',
    ));
    archive.extend_from_slice(bytes);
    pad(archive);
}

/// A path a backend named, as a safe path inside the workspace.
fn safe_relative(name: &str) -> Option<PathBuf> {
    let name = name.strip_prefix("./").unwrap_or(name);
    let path = Path::new(name);
    let normal = path
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    let first = path.components().next()?;
    let protected = NEVER_PULLED
        .iter()
        .any(|name| first.as_os_str() == std::ffi::OsStr::new(name));
    (normal && !protected).then(|| path.to_path_buf())
}

/// Whether any existing component below `root` on the way to `relative` is
/// a symbolic link.
fn crosses_link(root: &Path, relative: &Path) -> bool {
    let mut current = root.to_path_buf();
    relative.components().any(|part| {
        current.push(part);
        std::fs::symlink_metadata(&current).is_ok_and(|metadata| metadata.file_type().is_symlink())
    })
}

fn find_expression(exclude: &[String]) -> String {
    if exclude.is_empty() {
        return String::new();
    }
    let names = exclude
        .iter()
        .map(|name| format!("-name {}", shell_quote(name)))
        .collect::<Vec<_>>()
        .join(" -o ");
    format!("\\( {names} \\) -prune -o ")
}

impl SyncState {
    /// Send local changes to the backend.
    pub async fn push(
        &mut self,
        session: &BackendSession,
        workspace: &Path,
    ) -> Result<Moved, String> {
        if !self.pulled_once {
            // The first sync learns what the backend already has.
            self.pull(session, workspace).await?;
        }
        let root = workspace.to_path_buf();
        let exclude = session.options.sync_exclude.clone();
        let files = tokio::task::spawn_blocking(move || walk(&root, &exclude))
            .await
            .map_err(|error| error.to_string())?;
        let present: BTreeSet<&str> = files.iter().map(|file| file.path.as_str()).collect();
        let deleted: Vec<String> = self
            .local
            .keys()
            .filter(|path| !present.contains(path.as_str()))
            .cloned()
            .collect();
        let target = session.backend.workspace();
        for batch in deleted.chunks(DELETE_BATCH) {
            let names: Vec<String> = batch.iter().map(|path| shell_quote(path)).collect();
            session
                .run(
                    format!("cd {target} && rm -f -- {}", names.join(" ")),
                    None,
                    4096,
                )
                .await?;
        }
        for path in &deleted {
            self.local.remove(path);
            self.remote.remove(path);
        }

        let mut moved = Moved::default();
        let mut archive = Vec::new();
        let mut sent = Vec::new();
        let mut budget = session.options.sync_max_bytes;
        for file in &files {
            if self.local.get(&file.path) == Some(&(file.size, file.modified)) {
                continue;
            }
            if file.size > budget {
                moved.deferred += 1;
                continue;
            }
            let Ok(bytes) = std::fs::read(workspace.join(&file.path)) else {
                continue;
            };
            budget = budget.saturating_sub(bytes.len() as u64);
            let mtime = file
                .modified
                .and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok())
                .map_or(0, |since| since.as_secs());
            let mode = if file.executable { 0o755 } else { 0o644 };
            tar_append(&mut archive, &file.path, &bytes, mode, mtime);
            sent.push(file);
        }
        if sent.is_empty() {
            return Ok(moved);
        }
        archive.resize(archive.len() + 1024, 0);
        let output = session
            .run(
                format!("mkdir -p {target} && cd {target} && tar -xf -"),
                Some(archive),
                4096,
            )
            .await?;
        if output.exit_code != Some(0) {
            return Err(format!(
                "files could not be sent to the {} backend (it needs tar): {}",
                session.backend.name(),
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        for file in sent {
            self.local
                .insert(file.path.clone(), (file.size, file.modified));
            self.remote.insert(file.path.clone());
            moved.files += 1;
        }
        Ok(moved)
    }

    /// Fetch what the backend changed and apply what it deleted.
    pub async fn pull(
        &mut self,
        session: &BackendSession,
        workspace: &Path,
    ) -> Result<Moved, String> {
        let first = !self.pulled_once;
        let state = &session.state_dir;
        let exclude = find_expression(&session.options.sync_exclude);
        let script = format!(
            "cd {target} 2>/dev/null || exit 0\nmkdir -p {state}; touch {state}/mark.new\nfind . {exclude}-type f -print\necho @@changed\nt=0\nif [ -f {state}/mark ]; then N=\"-newer {state}/mark\"; else N=\"\"; fi\nfind . {exclude}-type f $N -print | while IFS= read -r f; do\n  s=$(wc -c < \"$f\" | tr -d ' ') || continue\n  t=$((t+s)); if [ \"$t\" -gt {max} ]; then echo @@over; break; fi\n  printf '%s\\n' \"$f\"; if [ -x \"$f\" ]; then echo x; else echo -; fi\n  base64 < \"$f\" | tr -d '\\n'; echo\ndone\nmv {state}/mark.new {state}/mark",
            target = session.backend.workspace(),
            max = session.options.sync_max_bytes,
        );
        let limit = usize::try_from(session.options.sync_max_bytes)
            .unwrap_or(usize::MAX)
            .saturating_mul(2)
            .saturating_add(16 * 1024 * 1024);
        let output = session.run(script, None, limit).await?;
        if output.exit_code != Some(0) {
            return Err(format!(
                "files could not be fetched from the {} backend: {}",
                session.backend.name(),
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        self.pulled_once = true;
        let text = String::from_utf8_lossy(&output.stdout);
        let mut lines = text.lines();
        let mut listed = BTreeSet::new();
        for line in lines.by_ref() {
            if line == "@@changed" {
                break;
            }
            listed.insert(line.strip_prefix("./").unwrap_or(line).to_string());
        }
        let mut moved = Moved::default();
        while let Some(name) = lines.next() {
            if name == "@@over" {
                moved.deferred += 1;
                break;
            }
            let (Some(mode), Some(encoded)) = (lines.next(), lines.next()) else {
                break;
            };
            let Some(relative) = safe_relative(name) else {
                continue;
            };
            let key = relative.to_string_lossy().replace('\\', "/");
            let local = workspace.join(&relative);
            if crosses_link(workspace, &relative) || (first && local.exists()) {
                continue;
            }
            let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(encoded.trim()) else {
                continue;
            };
            if std::fs::read(&local).is_ok_and(|current| current == bytes) {
                continue;
            }
            if let Some(parent) = local.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if std::fs::write(&local, &bytes).is_err() {
                continue;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = if mode == "x" { 0o755 } else { 0o644 };
                let _ = std::fs::set_permissions(&local, std::fs::Permissions::from_mode(mode));
            }
            #[cfg(not(unix))]
            let _ = mode;
            if let Ok(metadata) = std::fs::metadata(&local) {
                self.local
                    .insert(key, (metadata.len(), metadata.modified().ok()));
            }
            moved.files += 1;
        }
        // What the backend had and no longer has was deleted there.
        for gone in self.remote.difference(&listed) {
            if let Some(relative) = safe_relative(gone) {
                if !crosses_link(workspace, &relative) {
                    let _ = std::fs::remove_file(workspace.join(&relative));
                }
            }
            self.local.remove(gone);
        }
        self.remote = listed;
        Ok(moved)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::test_support::LocalShell;
    use super::super::{BackendSession, BackendSettings};
    use super::*;

    async fn run(session: &BackendSession, local: &Path, script: &str) -> serde_json::Value {
        session
            .execute(local, None, "sh", &["-c".into(), script.into()], false)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn file_tools_and_commands_see_the_same_files_in_both_directions() {
        for native_stdin in [true, false] {
            let remote = tempfile::tempdir().unwrap();
            let local = tempfile::tempdir().unwrap();
            let ws = remote.path().join("ws");
            // The backend already holds a project file; the workspace holds
            // its own copy of another, which must win.
            std::fs::create_dir_all(ws.join("src")).unwrap();
            std::fs::write(ws.join("src/remote.txt"), "from the backend").unwrap();
            std::fs::write(ws.join("both.txt"), "backend copy").unwrap();
            std::fs::write(local.path().join("both.txt"), "local copy").unwrap();
            let long = format!("deep/{}/file.txt", "d".repeat(120));
            std::fs::create_dir_all(local.path().join(&long).parent().unwrap()).unwrap();
            std::fs::write(local.path().join(&long), "long name").unwrap();
            std::fs::create_dir_all(local.path().join("node_modules")).unwrap();
            std::fs::write(local.path().join("node_modules/skip.js"), "skip").unwrap();
            std::fs::write(local.path().join("bin\u{e9} file.sh"), [0_u8, 255, 10, 13]).unwrap();

            let key = uuid::Uuid::new_v4().simple().to_string();
            let session = BackendSession::new(
                LocalShell::new(remote.path(), native_stdin),
                &BackendSettings::default(),
                &key,
                None,
            );
            let result = run(&session, local.path(), "cat both.txt; echo made > made.txt; chmod +x made.txt; rm src/remote.txt; mkdir -p .starlings; echo x > .starlings/evil").await;
            assert_eq!(result["stdout"], "local copy", "{result}");
            assert_eq!(
                std::fs::read(ws.join("bin\u{e9} file.sh")).unwrap(),
                [0_u8, 255, 10, 13]
            );
            assert_eq!(
                std::fs::read_to_string(ws.join(&long)).unwrap(),
                "long name"
            );
            assert!(!ws.join("node_modules").exists(), "excluded names stay");
            // The command's file came back, executable; its deletion too.
            let made = local.path().join("made.txt");
            assert_eq!(std::fs::read_to_string(&made).unwrap(), "made\n");
            use std::os::unix::fs::PermissionsExt;
            assert_ne!(made.metadata().unwrap().permissions().mode() & 0o111, 0);
            assert!(!local.path().join("src/remote.txt").exists());
            assert!(!local.path().join(".starlings").exists());

            // A local edit and a local deletion reach the next command.
            std::fs::write(local.path().join("both.txt"), "edited locally").unwrap();
            std::fs::remove_file(&made).unwrap();
            let result = run(
                &session,
                local.path(),
                "cat both.txt; ls made.txt 2>/dev/null",
            )
            .await;
            assert_eq!(result["stdout"], "edited locally", "{result}");
            assert_eq!(result["sync"]["sent"], 1);
            session.close().await;
        }
    }

    #[tokio::test]
    async fn a_backend_cannot_write_outside_the_workspace_or_through_a_link() {
        let remote = tempfile::tempdir().unwrap();
        let local = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), local.path().join("link")).unwrap();
        let key = uuid::Uuid::new_v4().simple().to_string();
        let session = BackendSession::new(
            LocalShell::new(remote.path(), true),
            &BackendSettings::default(),
            &key,
            None,
        );
        run(&session, local.path(), "mkdir link; echo x > link/escaped").await;
        assert!(!outside.path().join("escaped").exists());
        assert!(safe_relative("../x").is_none());
        assert!(safe_relative("/etc/passwd").is_none());
        assert!(safe_relative("./.starlings/session/plan.md").is_none());
        assert_eq!(safe_relative("./a/b").unwrap(), Path::new("a/b"));
    }
}
