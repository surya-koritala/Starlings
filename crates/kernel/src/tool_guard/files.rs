//! Per-agent file state: what each agent last saw of every file it read or
//! wrote, the stale-write guard built on it, and the checks run after a
//! write.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock, Weak};

use serde_json::{json, Value};

use super::FileGuardSettings;
use crate::resources::opaque_identity;
use crate::vfs::fileops::{join_relative, WorkspaceFs};
use crate::AgentId;

/// Files remembered per agent before the oldest knowledge is dropped.
const MAX_PATHS_PER_AGENT: usize = 4096;
/// Longest diagnostic text of one check.
const MAX_DIAGNOSTIC_BYTES: usize = 4096;
/// Seconds one configured check may run.
const LINT_TIMEOUT_SECS: u64 = 30;

/// What an agent last saw of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stamp {
    digest: String,
    modified: Option<u64>,
}

/// Maps a tool-argument path to the file it names, so two spellings of one
/// file share their state. `None` for a path outside the workspace.
pub type Resolve<'a> = &'a dyn Fn(&str) -> Option<PathBuf>;

/// The kernel's record of what each agent last saw of each file.
#[derive(Default)]
pub struct FileGuard {
    seen: Mutex<HashMap<AgentId, HashMap<PathBuf, Stamp>>>,
    kernel: RwLock<Weak<crate::AgentKernelImpl>>,
}

fn changes(operation: &str) -> bool {
    matches!(operation, "write" | "create" | "edit" | "patch")
}

/// The files a filesystem operation reads or writes, in tool-argument form.
fn affected(operation: &str, target: &str, parameters: &Value) -> Vec<String> {
    if operation != "patch" {
        return vec![target.to_string()];
    }
    let mut paths = Vec::new();
    for step in parameters
        .get("operations")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        for name in ["path", "to"] {
            if let Some(path) = step
                .get(name)
                .and_then(Value::as_str)
                .and_then(|path| join_relative(target, path).ok())
            {
                if !paths.contains(&path) {
                    paths.push(path);
                }
            }
        }
    }
    paths
}

fn dry_run(parameters: &Value) -> bool {
    parameters.get("dry_run").and_then(Value::as_bool) == Some(true)
}

fn bounded(text: &str) -> String {
    let mut end = text.len().min(MAX_DIAGNOSTIC_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].trim().to_string()
}

fn extension(path: &str) -> Option<String> {
    std::path::Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
}

/// The built-in syntax check for `path`, by extension: `Some((check,
/// problem))` when the content does not parse.
pub fn builtin_lint(path: &str, content: &str) -> Option<(&'static str, String)> {
    match extension(path)?.as_str() {
        "json" => serde_json::from_str::<serde::de::IgnoredAny>(content)
            .err()
            .map(|error| ("json", error.to_string())),
        "toml" => toml::from_str::<toml::Table>(content)
            .err()
            .map(|error| ("toml", error.to_string())),
        _ => None,
    }
}

fn add_diagnostic(data: &mut Value, diagnostic: Value) {
    let Some(object) = data.as_object_mut() else {
        return;
    };
    let list = object.entry("lint").or_insert_with(|| json!([]));
    if let Some(list) = list.as_array_mut() {
        list.push(diagnostic);
    }
}

impl FileGuard {
    /// Give the guard the kernel it runs in, for the configured checks.
    pub fn attach(&self, kernel: &Arc<crate::AgentKernelImpl>) {
        *self
            .kernel
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::downgrade(kernel);
    }

    fn seen(&self) -> std::sync::MutexGuard<'_, HashMap<AgentId, HashMap<PathBuf, Stamp>>> {
        self.seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Forget everything an agent saw (the agent ended).
    pub fn forget(&self, agent: AgentId) {
        self.seen().remove(&agent);
    }

    /// Refuse a changing operation on a file that is no longer what `agent`
    /// last saw. A file the agent never read, a new file and a dry run pass.
    #[allow(clippy::too_many_arguments)]
    pub fn check_write(
        &self,
        settings: &FileGuardSettings,
        fs: &dyn WorkspaceFs,
        resolve: Resolve<'_>,
        agent: AgentId,
        operation: &str,
        target: &str,
        parameters: &Value,
    ) -> Result<(), String> {
        if !settings.stale_write_guard || !changes(operation) || dry_run(parameters) {
            return Ok(());
        }
        for path in affected(operation, target, parameters) {
            let Some(key) = resolve(&path) else { continue };
            let Some(stamp) = self
                .seen()
                .get(&agent)
                .and_then(|files| files.get(&key))
                .cloned()
            else {
                continue;
            };
            // Gone or unreadable now: the write creates it, nothing is lost.
            let Ok(current) = fs.read(&path) else {
                continue;
            };
            if opaque_identity(current.as_bytes()) != stamp.digest {
                return Err(format!(
                    "'{path}' changed on disk since you last read or wrote it (someone else modified it). Nothing was written. Read the file again, then make your change against its current content."
                ));
            }
        }
        Ok(())
    }

    /// After a successful operation: remember what the agent now knows of
    /// the files it touched and, for a write, append the built-in checks'
    /// findings to `data` under `lint`.
    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &self,
        settings: &FileGuardSettings,
        fs: &dyn WorkspaceFs,
        resolve: Resolve<'_>,
        agent: AgentId,
        operation: &str,
        target: &str,
        parameters: &Value,
        data: &mut Value,
    ) {
        let changing = changes(operation);
        if !(changing || matches!(operation, "read" | "delete")) || dry_run(parameters) {
            return;
        }
        for path in affected(operation, target, parameters) {
            let Some(key) = resolve(&path) else { continue };
            let content = (operation != "delete")
                .then(|| fs.read(&path).ok())
                .flatten();
            {
                let mut seen = self.seen();
                let files = seen.entry(agent).or_default();
                match &content {
                    Some(content) => {
                        if files.len() >= MAX_PATHS_PER_AGENT && !files.contains_key(&key) {
                            files.clear();
                        }
                        files.insert(
                            key,
                            Stamp {
                                digest: opaque_identity(content.as_bytes()),
                                modified: fs.modified(&path),
                            },
                        );
                    }
                    None => {
                        files.remove(&key);
                    }
                }
            }
            if let (true, true, Some(content)) = (changing, settings.lint_builtin, &content) {
                if let Some((check, problem)) = builtin_lint(&path, content) {
                    add_diagnostic(
                        data,
                        json!({"path": path, "check": check, "ok": false, "message": bounded(&problem)}),
                    );
                }
            }
        }
    }

    /// When `agent` last saw `path` modified (seconds since the epoch), if
    /// it has read or written it.
    pub fn last_seen_modified(&self, agent: AgentId, path: &std::path::Path) -> Option<u64> {
        self.seen().get(&agent)?.get(path)?.modified
    }

    /// The operator's configured checks for the files a successful write
    /// touched: `(path, command, arguments)` each. `relative` turns a
    /// tool-argument path into a workspace-relative one.
    pub fn configured_lint(
        settings: &FileGuardSettings,
        relative: Resolve<'_>,
        operation: &str,
        target: &str,
        parameters: &Value,
    ) -> Vec<LintRun> {
        if settings.lint.is_empty() || !changes(operation) || dry_run(parameters) {
            return Vec::new();
        }
        let mut runs = Vec::new();
        for path in affected(operation, target, parameters) {
            let Some(argv) = extension(&path).and_then(|extension| settings.lint.get(&extension))
            else {
                continue;
            };
            let Some((command, arguments)) = argv.split_first() else {
                continue;
            };
            let file = relative(&path).map_or_else(
                || path.clone(),
                |relative| relative.to_string_lossy().replace('\\', "/"),
            );
            runs.push(LintRun {
                path,
                command: command.clone(),
                arguments: arguments
                    .iter()
                    .map(|argument| argument.replace("{path}", &file))
                    .collect(),
            });
        }
        runs
    }

    /// Run configured checks, each as a sandboxed `run_command` of `agent`
    /// through the syscall gate, and append the findings to `data` under
    /// `lint`.
    pub async fn run_configured_lint(&self, agent: AgentId, runs: Vec<LintRun>, data: &mut Value) {
        if runs.is_empty() {
            return;
        }
        let kernel = self
            .kernel
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .upgrade();
        for run in runs {
            let outcome = match &kernel {
                Some(kernel) => run_check(kernel, agent, &run.command, &run.arguments).await,
                None => Err("no running kernel".to_string()),
            };
            match outcome {
                Ok(None) => {}
                Ok(Some(problem)) => add_diagnostic(
                    data,
                    json!({"path": run.path, "check": run.command, "ok": false, "message": problem}),
                ),
                Err(reason) => add_diagnostic(
                    data,
                    json!({"path": run.path, "check": run.command, "skipped": bounded(&reason)}),
                ),
            }
        }
    }
}

/// One configured check to run after a write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LintRun {
    /// The written file, as the tool call named it.
    pub path: String,
    /// The program.
    pub command: String,
    /// Its arguments, `{path}` filled in.
    pub arguments: Vec<String>,
}

/// Run one check. `Ok(None)` when it passed, `Ok(Some(output))` when it
/// reported a problem, `Err` when it could not run.
async fn run_check(
    kernel: &Arc<crate::AgentKernelImpl>,
    agent: AgentId,
    command: &str,
    arguments: &[String],
) -> Result<Option<String>, String> {
    use crate::resources::ResourceBroker as _;
    let call = json!({"command": command, "args": arguments, "timeout_secs": LINT_TIMEOUT_SECS});
    let (prepared, _slot) = kernel
        .tool_registry
        .authorize_and_acquire_call(&kernel.syscall_gate, agent, "run_command", &call)
        .await
        .map_err(|error| format!("the check was not run: {error}"))?;
    let response = kernel
        .resource_broker
        .execute(prepared.request)
        .await
        .map_err(|error| format!("the check was not run: {error}"))?;
    if !response.success {
        return Err(format!(
            "the check was not run: {}",
            response.error.unwrap_or_default()
        ));
    }
    if response.data.get("exit_code").and_then(Value::as_i64) == Some(0) {
        return Ok(None);
    }
    let text = |name: &str| {
        response
            .data
            .get(name)
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let (stderr, stdout) = (text("stderr"), text("stdout"));
    let output = match (stderr.is_empty(), stdout.is_empty()) {
        (false, false) => format!("{stderr}\n{stdout}"),
        (false, true) => stderr,
        (true, false) => stdout,
        (true, true) => "the check failed without output".to_string(),
    };
    Ok(Some(bounded(&output)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct MemoryFs(RefCell<BTreeMap<String, String>>);

    impl MemoryFs {
        fn put(&self, path: &str, content: &str) {
            self.0.borrow_mut().insert(path.into(), content.into());
        }
    }

    impl WorkspaceFs for MemoryFs {
        fn read(&self, path: &str) -> Result<String, String> {
            self.0
                .borrow()
                .get(path.trim_start_matches("./"))
                .cloned()
                .ok_or_else(|| "not found".to_string())
        }
        fn write(&self, path: &str, content: &str) -> Result<(), String> {
            self.put(path, content);
            Ok(())
        }
        fn remove(&self, path: &str) -> Result<(), String> {
            self.0.borrow_mut().remove(path);
            Ok(())
        }
        fn create_dir(&self, _path: &str) -> Result<(), String> {
            Ok(())
        }
        fn list(&self, _path: &str) -> Result<Vec<(String, String)>, String> {
            Ok(Vec::new())
        }
        fn resolvable(&self, _path: &str) -> bool {
            true
        }
        fn allowed(&self, _action: &str, _path: &str) -> bool {
            true
        }
        fn modified(&self, _path: &str) -> Option<u64> {
            Some(7)
        }
        fn cancelled(&self) -> bool {
            false
        }
    }

    fn resolve(path: &str) -> Option<PathBuf> {
        Some(PathBuf::from(path.trim_start_matches("./")))
    }

    struct Rig {
        guard: FileGuard,
        fs: MemoryFs,
        settings: FileGuardSettings,
        agent: AgentId,
    }

    impl Rig {
        fn new() -> Self {
            Self {
                guard: FileGuard::default(),
                fs: MemoryFs::default(),
                settings: FileGuardSettings::default(),
                agent: uuid::Uuid::new_v4(),
            }
        }
        fn check(&self, operation: &str, target: &str, parameters: Value) -> Result<(), String> {
            self.guard.check_write(
                &self.settings,
                &self.fs,
                &resolve,
                self.agent,
                operation,
                target,
                &parameters,
            )
        }
        fn record(&self, operation: &str, target: &str, parameters: Value) -> Value {
            let mut data = json!({});
            self.guard.record(
                &self.settings,
                &self.fs,
                &resolve,
                self.agent,
                operation,
                target,
                &parameters,
                &mut data,
            );
            data
        }
    }

    #[test]
    fn a_write_to_a_file_changed_by_someone_else_is_refused_until_it_is_read_again() {
        let rig = Rig::new();
        rig.fs.put("notes.txt", "one");
        // Never read: not blocked. A new file: not blocked.
        rig.check("write", "notes.txt", json!({})).unwrap();
        rig.check("write", "new.txt", json!({})).unwrap();

        rig.record("read", "notes.txt", json!({}));
        rig.check("edit", "./notes.txt", json!({})).unwrap();
        rig.fs.put("notes.txt", "changed elsewhere");
        let error = rig.check("edit", "./notes.txt", json!({})).unwrap_err();
        assert!(error.contains("changed on disk"), "{error}");
        assert!(rig.check("write", "notes.txt", json!({})).is_err());

        rig.record("read", "notes.txt", json!({}));
        rig.check("write", "notes.txt", json!({})).unwrap();
        assert_eq!(
            rig.guard
                .last_seen_modified(rig.agent, std::path::Path::new("notes.txt")),
            Some(7)
        );
    }

    #[test]
    fn the_agents_own_writes_keep_its_view_current_and_other_agents_have_their_own() {
        let mut rig = Rig::new();
        rig.fs.put("a.txt", "one");
        rig.record("read", "a.txt", json!({}));
        rig.fs.put("a.txt", "two");
        rig.record("write", "a.txt", json!({}));
        rig.check("write", "a.txt", json!({})).unwrap();

        // Deleted elsewhere: writing it again creates it.
        rig.fs.remove("a.txt").unwrap();
        rig.check("write", "a.txt", json!({})).unwrap();

        rig.fs.put("a.txt", "three");
        assert!(rig.check("write", "a.txt", json!({})).is_err());
        let other = Rig {
            agent: uuid::Uuid::new_v4(),
            ..Rig::new()
        };
        other.fs.put("a.txt", "three");
        other.check("write", "a.txt", json!({})).unwrap();

        rig.settings.stale_write_guard = false;
        rig.check("write", "a.txt", json!({})).unwrap();
        rig.guard.forget(rig.agent);
        rig.settings.stale_write_guard = true;
        rig.check("write", "a.txt", json!({})).unwrap();
    }

    #[test]
    fn a_patch_checks_every_file_it_names() {
        let rig = Rig::new();
        rig.fs.put("src/a.rs", "a");
        rig.fs.put("src/b.rs", "b");
        rig.record("read", "src/b.rs", json!({}));
        rig.fs.put("src/b.rs", "b changed");
        let patch = json!({"operations": [
            {"op": "update", "path": "a.rs", "hunks": []},
            {"op": "move", "path": "c.rs", "to": "b.rs"},
        ]});
        let error = rig.check("patch", "src", patch.clone()).unwrap_err();
        assert!(error.contains("src/b.rs"), "{error}");
        let mut rehearsal = patch;
        rehearsal["dry_run"] = json!(true);
        rig.check("patch", "src", rehearsal).unwrap();
    }

    #[test]
    fn written_json_and_toml_are_checked() {
        let mut rig = Rig::new();
        rig.fs.put("ok.json", "{\"a\": 1}");
        rig.fs.put("bad.json", "{\"a\": }");
        rig.fs.put("bad.toml", "a = = 1");
        rig.fs.put("plain.txt", "{");
        assert_eq!(rig.record("write", "ok.json", json!({})), json!({}));
        assert_eq!(rig.record("write", "plain.txt", json!({})), json!({}));
        let bad = rig.record("write", "bad.json", json!({}));
        assert_eq!(bad["lint"][0]["check"], "json");
        assert_eq!(bad["lint"][0]["ok"], false);
        assert_eq!(
            rig.record("edit", "bad.toml", json!({}))["lint"][0]["check"],
            "toml"
        );
        // A read is never linted.
        assert_eq!(rig.record("read", "bad.json", json!({})), json!({}));
        rig.settings.lint_builtin = false;
        assert_eq!(rig.record("write", "bad.json", json!({})), json!({}));
    }

    #[test]
    fn configured_checks_are_planned_per_extension_with_the_path_filled_in() {
        let mut settings = FileGuardSettings::default();
        let relative = |path: &str| Some(PathBuf::from(path.trim_start_matches("/ws/")));
        assert!(
            FileGuard::configured_lint(&settings, &relative, "write", "a.py", &json!({}))
                .is_empty()
        );
        settings.lint.insert(
            "py".into(),
            vec![
                "python3".into(),
                "-m".into(),
                "py_compile".into(),
                "{path}".into(),
            ],
        );
        let runs =
            FileGuard::configured_lint(&settings, &relative, "write", "/ws/src/a.PY", &json!({}));
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].command, "python3");
        assert_eq!(runs[0].arguments, ["-m", "py_compile", "src/a.PY"]);
        for (operation, path) in [("read", "a.py"), ("write", "a.rs")] {
            assert!(
                FileGuard::configured_lint(&settings, &relative, operation, path, &json!({}))
                    .is_empty()
            );
        }
    }
}
