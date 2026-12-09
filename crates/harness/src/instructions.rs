//! Project instruction files: `AGENTS.md`, with `CLAUDE.md` and then
//! `.cursorrules` (or the files of `.cursor/rules/`) as fallbacks, and a
//! list of the instruction files in directories below the working
//! directory.
//!
//! Repositories carry guidance for coding agents in these files. They are
//! read from the workspace root (the nearest enclosing directory with a
//! `.git` entry) down to the working directory, one file per directory,
//! outermost first so the nearest, most specific file comes last. The kernel
//! renders them as one bounded block of the system prompt
//! ([`kernel::execution::ProjectInstructions`]); the block is guidance, never
//! authority, and the syscall gate never reads it.

use std::path::{Path, PathBuf};

use kernel::execution::{ProjectInstructionSource, ProjectInstructions};

/// File names read in each directory, in order of preference: the first one
/// present is used and the others in that directory are ignored.
pub const INSTRUCTION_FILE_NAMES: [&str; 3] = ["AGENTS.md", "CLAUDE.md", ".cursorrules"];

/// A directory with none of [`INSTRUCTION_FILE_NAMES`] is read from this
/// directory of rule files instead (`*.mdc` and `*.md`, in name order).
pub const RULES_DIRECTORY: &str = ".cursor/rules";

/// Most rule files read from one [`RULES_DIRECTORY`].
pub const MAX_RULE_FILES: usize = 16;

/// Path under which the list of instruction files below the working
/// directory appears in the prompt.
pub const SUBDIRECTORY_HINTS_PATH: &str = "instruction files in subdirectories";

/// How far below the working directory instruction files are looked for.
pub const HINT_DEPTH: usize = 4;
/// Most instruction files listed.
pub const MAX_HINTS: usize = 24;
const MAX_HINT_DIRECTORIES: usize = 4000;
const SKIPPED_DIRECTORIES: [&str; 9] = [
    "node_modules",
    "target",
    "dist",
    "build",
    "vendor",
    "venv",
    "__pycache__",
    "site-packages",
    "third_party",
];

static SUBDIRECTORY_HINTS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Whether [`load`] lists the instruction files of subdirectories
/// (`[project_instructions] subdirectory_hints`, on by default).
pub fn set_subdirectory_hints(enabled: bool) {
    SUBDIRECTORY_HINTS.store(enabled, std::sync::atomic::Ordering::Relaxed);
}

/// Files larger than this are skipped rather than read.
pub const MAX_INSTRUCTION_FILE_BYTES: u64 = 1024 * 1024;

/// The workspace root for `working_dir`: the nearest directory at or above it
/// that holds a `.git` entry, or `working_dir` itself when there is none.
pub fn workspace_root(working_dir: &Path) -> PathBuf {
    working_dir
        .ancestors()
        .find(|directory| directory.join(".git").exists())
        .unwrap_or(working_dir)
        .to_path_buf()
}

/// The instruction files from `root` down to `working_dir`, outermost
/// first. A `working_dir` outside `root` reads only `working_dir`. A file
/// whose real path leaves `root` (a symbolic link out of the workspace), one
/// that is not a regular file, one larger than
/// [`MAX_INSTRUCTION_FILE_BYTES`] or one that cannot be read is skipped with
/// a warning.
pub fn discover(root: &Path, working_dir: &Path) -> Vec<ProjectInstructionSource> {
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let working_dir = working_dir
        .canonicalize()
        .unwrap_or_else(|_| working_dir.to_path_buf());
    let (base, directories): (PathBuf, Vec<PathBuf>) = match working_dir.strip_prefix(&root) {
        Ok(relative) => {
            let mut directories = vec![root.clone()];
            let mut current = root.clone();
            for component in relative.components() {
                current.push(component);
                directories.push(current.clone());
            }
            (root.clone(), directories)
        }
        Err(_) => (working_dir.clone(), vec![working_dir.clone()]),
    };
    let mut sources = Vec::new();
    for directory in directories {
        let mut named = false;
        for name in INSTRUCTION_FILE_NAMES {
            let path = directory.join(name);
            if !path.exists() {
                continue;
            }
            if let Some(source) = read_source(&base, &path) {
                sources.push(source);
            }
            // The first name present wins, readable or not.
            named = true;
            break;
        }
        if !named {
            sources.extend(
                rule_files(&directory)
                    .iter()
                    .filter_map(|path| read_source(&base, path)),
            );
        }
    }
    sources
}

/// The rule files of `directory`'s [`RULES_DIRECTORY`], in name order.
fn rule_files(directory: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(directory.join(RULES_DIRECTORY))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "mdc" || extension == "md")
        })
        .collect();
    files.sort();
    files.truncate(MAX_RULE_FILES);
    files
}

/// The instruction files in directories below `working_dir` (not in it:
/// that one is loaded), as paths relative to it, nearest first then by
/// name. Hidden directories, dependency and build directories and links
/// are not entered; the search is bounded in depth and size.
pub fn subdirectory_files(working_dir: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut level = vec![working_dir.to_path_buf()];
    let mut visited = 0usize;
    for _ in 0..HINT_DEPTH {
        let mut next = Vec::new();
        for directory in &level {
            let mut children: Vec<PathBuf> = std::fs::read_dir(directory)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
                .filter(|entry| {
                    let name = entry.file_name();
                    let name = name.to_string_lossy();
                    !name.starts_with('.') && !SKIPPED_DIRECTORIES.contains(&name.as_ref())
                })
                .map(|entry| entry.path())
                .collect();
            children.sort();
            for child in children {
                visited += 1;
                if visited > MAX_HINT_DIRECTORIES {
                    return found;
                }
                if let Some(name) = INSTRUCTION_FILE_NAMES
                    .iter()
                    .find(|name| child.join(name).is_file())
                {
                    let relative = child.join(name);
                    let relative = relative.strip_prefix(working_dir).unwrap_or(&relative);
                    found.push(
                        relative
                            .components()
                            .map(|component| component.as_os_str().to_string_lossy())
                            .collect::<Vec<_>>()
                            .join("/"),
                    );
                    if found.len() == MAX_HINTS {
                        return found;
                    }
                }
                next.push(child);
            }
        }
        level = next;
    }
    found
}

/// The prompt entry that lists `files`, or `None` when there are none.
fn subdirectory_hint(files: &[String]) -> Option<ProjectInstructionSource> {
    if files.is_empty() {
        return None;
    }
    let mut text = String::from(
        "These directories below the working directory have their own instruction files. They are not loaded here; read the one for a directory before changing files in it.\n",
    );
    for file in files {
        text.push_str("- ");
        text.push_str(file);
        text.push('\n');
    }
    Some(ProjectInstructionSource {
        path: SUBDIRECTORY_HINTS_PATH.into(),
        content: text.into_bytes(),
    })
}

fn read_source(base: &Path, path: &Path) -> Option<ProjectInstructionSource> {
    let skip = |reason: &str| {
        tracing::warn!(path = %path.display(), "project instruction file skipped: {reason}");
        None
    };
    let Ok(real) = path.canonicalize() else {
        return skip("its path cannot be resolved");
    };
    if !real.starts_with(base) {
        return skip("it resolves outside the workspace");
    }
    let Ok(metadata) = std::fs::metadata(&real) else {
        return skip("its metadata cannot be read");
    };
    if !metadata.is_file() {
        return skip("it is not a regular file");
    }
    if metadata.len() > MAX_INSTRUCTION_FILE_BYTES {
        return skip("it is larger than 1 MiB");
    }
    let Ok(content) = std::fs::read(&real) else {
        return skip("it cannot be read");
    };
    let relative = path.strip_prefix(base).unwrap_or(path);
    let display = relative
        .components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/");
    Some(ProjectInstructionSource {
        path: display,
        content,
    })
}

/// Project guidance for an agent working in `working_dir`, bounded to
/// `max_bytes` of file text; `None` when no instruction file was found.
pub fn load(working_dir: &Path, max_bytes: usize) -> Option<ProjectInstructions> {
    load_with(working_dir, max_bytes, Vec::new())
}

/// [`load`], with `extra` sources after the files (lines the client adds,
/// such as where its answer is shown); they are cut last.
pub fn load_with(
    working_dir: &Path,
    max_bytes: usize,
    extra: Vec<ProjectInstructionSource>,
) -> Option<ProjectInstructions> {
    let root = workspace_root(working_dir);
    // The list goes first: the files themselves, nearest last, keep their
    // order and are the last to be cut.
    let mut sources = Vec::new();
    if SUBDIRECTORY_HINTS.load(std::sync::atomic::Ordering::Relaxed) {
        sources.extend(subdirectory_hint(&subdirectory_files(working_dir)));
    }
    sources.extend(discover(&root, working_dir));
    sources.extend(extra);
    ProjectInstructions::from_sources(sources, max_bytes)
}

/// One line per loaded file for a terminal: path, size, digest prefix and
/// whether it was cut to fit.
pub fn describe(instructions: &ProjectInstructions) -> Vec<String> {
    instructions
        .files
        .iter()
        .map(|file| {
            let digest = file.digest.strip_prefix("sha256:").unwrap_or(&file.digest);
            let short = &digest[..digest.len().min(12)];
            if file.truncated {
                format!(
                    "{} ({} of {} bytes, truncated, sha256:{short})",
                    file.path, file.included_bytes, file.bytes
                )
            } else {
                format!("{} ({} bytes, sha256:{short})", file.path, file.bytes)
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn files_are_read_from_the_root_down_with_agents_md_preferred() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join(".git")).unwrap();
        write(&root.join("AGENTS.md"), "root agents");
        write(&root.join("CLAUDE.md"), "root claude (ignored)");
        write(&root.join("crates/CLAUDE.md"), "crates claude");
        write(&root.join("crates/kernel/AGENTS.md"), "kernel agents");
        let working = root.join("crates/kernel/src");
        std::fs::create_dir_all(&working).unwrap();

        assert_eq!(workspace_root(&working), root);
        let sources = discover(root, &working);
        let paths: Vec<&str> = sources.iter().map(|s| s.path.as_str()).collect();
        assert_eq!(
            paths,
            ["AGENTS.md", "crates/CLAUDE.md", "crates/kernel/AGENTS.md"]
        );
        assert_eq!(sources[0].content, b"root agents");

        let instructions = load(&working, 1024).unwrap();
        assert_eq!(instructions.files.len(), 3);
        let nearest = instructions.text.find("kernel agents").unwrap();
        let outer = instructions.text.find("root agents").unwrap();
        assert!(outer < nearest, "the nearest file comes last");
        assert!(!instructions.text.contains("ignored"));
        assert!(instructions.text.contains("not authority"));
        assert_eq!(
            instructions.files[0].digest,
            crate::digest(b"root agents"),
            "the digest is of the file as read"
        );
    }

    #[test]
    fn the_total_is_bounded_and_outer_files_are_cut_first() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join(".git")).unwrap();
        write(&root.join("AGENTS.md"), &"o".repeat(100));
        write(&root.join("sub/AGENTS.md"), &"n".repeat(60));
        let instructions = load(&root.join("sub"), 80).unwrap();
        let outer = &instructions.files[0];
        let nearest = &instructions.files[1];
        assert!(!nearest.truncated);
        assert_eq!(nearest.included_bytes, 60);
        assert!(outer.truncated);
        assert_eq!(outer.included_bytes, 20);
        assert_eq!(outer.bytes, 100);
        assert!(instructions.text.contains("[truncated: 20 of 100 bytes"));
        let lines = describe(&instructions);
        assert!(lines[0].contains("truncated"), "{lines:?}");
    }

    #[test]
    fn no_files_means_no_instructions_and_outside_dirs_read_only_themselves() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load(dir.path(), 1024).is_none());
        let other = tempfile::tempdir().unwrap();
        write(&other.path().join("CLAUDE.md"), "fallback");
        let sources = discover(dir.path(), other.path());
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].path, "CLAUDE.md");
    }

    #[test]
    fn cursor_rules_are_the_fallback_and_subdirectory_files_are_listed_not_loaded() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join(".git")).unwrap();
        write(&root.join(".cursorrules"), "root cursor rules");
        write(
            &root.join(".cursor/rules/ignored.mdc"),
            "ignored: a named file is present",
        );
        write(&root.join("app/.cursor/rules/b-style.mdc"), "app style");
        write(&root.join("app/.cursor/rules/a-tests.md"), "app tests");
        write(&root.join("app/.cursor/rules/notes.txt"), "not a rule file");
        write(&root.join("app/api/AGENTS.md"), "api agents");
        write(&root.join("app/web/ui/CLAUDE.md"), "ui claude");
        write(&root.join("app/node_modules/pkg/AGENTS.md"), "dependency");
        write(&root.join("app/.hidden/AGENTS.md"), "hidden");
        let working = root.join("app");

        let paths: Vec<String> = discover(root, &working)
            .into_iter()
            .map(|s| s.path)
            .collect();
        assert_eq!(
            paths,
            [
                ".cursorrules",
                "app/.cursor/rules/a-tests.md",
                "app/.cursor/rules/b-style.mdc"
            ]
        );
        assert_eq!(
            subdirectory_files(&working),
            ["api/AGENTS.md", "web/ui/CLAUDE.md"]
        );

        let instructions = load(&working, 4096).unwrap();
        assert_eq!(instructions.files[0].path, SUBDIRECTORY_HINTS_PATH);
        assert!(instructions
            .text
            .contains("- api/AGENTS.md\n- web/ui/CLAUDE.md"));
        assert!(instructions.text.contains("root cursor rules"));
        assert!(instructions.text.contains("app style"));
        for absent in [
            "api agents",
            "ui claude",
            "dependency",
            "hidden",
            "ignored:",
        ] {
            assert!(!instructions.text.contains(absent), "{absent}");
        }
        // Only a list is not worth a block when the switch is off.
        let bare = tempfile::tempdir().unwrap();
        write(&bare.path().join("sub/AGENTS.md"), "sub");
        assert!(load(bare.path(), 1024).is_some());
        assert!(subdirectory_hint(&[]).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_workspace_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        write(&outside.path().join("secret.md"), "secret");
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("secret.md"),
            dir.path().join("AGENTS.md"),
        )
        .unwrap();
        assert!(load(dir.path(), 1024).is_none());
    }
}
