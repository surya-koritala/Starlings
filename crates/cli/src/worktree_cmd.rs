//! `-w/--worktree` and `starlings worktree`: sessions that work in a git
//! worktree of their own, under `<repository>/.starlings/worktrees/`, each
//! on a branch `starlings/<name>`.

use std::path::{Path, PathBuf};
use std::process::Command;

pub const USAGE: &str = "\
Usage:
  starlings worktree list                The worktrees sessions made in this repository
  starlings worktree prune [--force] [--dry-run]
                                         Remove those with no uncommitted changes (all of
                                         them with --force); their branches are kept
  starlings worktree restore <NAME>      Make the worktree of branch starlings/NAME again

Start a session in a new worktree with: starlings -w   (or --worktree=NAME)";

fn git(directory: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(args)
        .output()
        .map_err(|error| format!("could not run git: {error}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

/// The main working tree of the repository `directory` is in (also from
/// inside one of its worktrees).
pub fn repository(directory: &Path) -> Result<PathBuf, String> {
    let common = git(
        directory,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .map_err(|_| format!("{} is not in a git repository", directory.display()))?;
    PathBuf::from(common)
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| "the repository has no working tree".to_string())
}

fn root(repository: &Path) -> PathBuf {
    repository.join(".starlings").join("worktrees")
}

fn valid_name(name: &str) -> Result<(), String> {
    let fine = !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
        && !name.starts_with('.')
        && !name.ends_with('.');
    fine.then_some(())
        .ok_or_else(|| format!("'{name}' is not a worktree name (letters, digits, - _ .)"))
}

/// Make the worktree `name` (a new time-stamped name when `None`) of the
/// repository `directory` is in, on branch `starlings/<name>` from HEAD (or
/// on that branch when it already exists). Returns its path.
pub fn create(directory: &Path, name: Option<&str>) -> Result<PathBuf, String> {
    let repository = repository(directory)?;
    let name = match name {
        Some(name) => name.to_string(),
        None => format!(
            "{}-{}",
            chrono::Utc::now().format("%Y%m%d-%H%M%S"),
            &uuid::Uuid::new_v4().simple().to_string()[..4]
        ),
    };
    valid_name(&name)?;
    let path = root(&repository).join(&name);
    if path.exists() {
        return Ok(path);
    }
    std::fs::create_dir_all(root(&repository)).map_err(|error| error.to_string())?;
    // Keep the worktrees out of the repository's own status, without a
    // tracked file: the repository's private exclude list.
    if let Ok(common) = git(
        &repository,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    ) {
        let exclude = PathBuf::from(common).join("info").join("exclude");
        let listed = std::fs::read_to_string(&exclude).unwrap_or_default();
        if !listed
            .lines()
            .any(|line| line.trim() == ".starlings/worktrees/")
        {
            let _ = std::fs::create_dir_all(exclude.parent().unwrap_or(&repository));
            let _ = std::fs::write(
                &exclude,
                format!("{}\n.starlings/worktrees/\n", listed.trim_end()),
            );
        }
    }
    let branch = format!("starlings/{name}");
    let path_text = path.to_string_lossy().into_owned();
    let exists = git(
        &repository,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ],
    )
    .is_ok();
    if exists {
        git(&repository, &["worktree", "add", &path_text, &branch])?;
    } else {
        git(&repository, &["worktree", "add", "-b", &branch, &path_text])?;
    }
    Ok(path)
}

/// [`create`] from the current directory, then work there.
pub fn enter(name: Option<&str>) -> Result<PathBuf, String> {
    let here = std::env::current_dir().map_err(|error| error.to_string())?;
    let path = create(&here, name)?;
    std::env::set_current_dir(&path).map_err(|error| error.to_string())?;
    Ok(path)
}

/// A session worktree: its name, path and whether it has uncommitted changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    pub name: String,
    pub path: PathBuf,
    pub dirty: bool,
}

/// The session worktrees of the repository `directory` is in.
pub fn list(directory: &Path) -> Result<Vec<Worktree>, String> {
    let repository = repository(directory)?;
    let mut found = Vec::new();
    for entry in std::fs::read_dir(root(&repository))
        .into_iter()
        .flatten()
        .flatten()
    {
        let path = entry.path();
        if !path.join(".git").exists() {
            continue;
        }
        let dirty =
            git(&path, &["status", "--porcelain"]).map_or(true, |status| !status.is_empty());
        found.push(Worktree {
            name: entry.file_name().to_string_lossy().into_owned(),
            path,
            dirty,
        });
    }
    found.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(found)
}

/// Remove the clean session worktrees (every one with `force`). Returns the
/// names removed and the names kept for their changes.
pub fn prune(
    directory: &Path,
    force: bool,
    dry_run: bool,
) -> Result<(Vec<String>, Vec<String>), String> {
    let repository = repository(directory)?;
    let (mut removed, mut kept) = (Vec::new(), Vec::new());
    for worktree in list(directory)? {
        if worktree.dirty && !force {
            kept.push(worktree.name);
            continue;
        }
        if !dry_run {
            let path = worktree.path.to_string_lossy().into_owned();
            let mut args = vec!["worktree", "remove"];
            if force {
                args.push("--force");
            }
            args.push(&path);
            git(&repository, &args)?;
        }
        removed.push(worktree.name);
    }
    if !dry_run {
        let _ = git(&repository, &["worktree", "prune"]);
    }
    Ok((removed, kept))
}

/// Run `starlings worktree ...`; returns the exit code.
pub fn run(args: &[String]) -> i32 {
    let flag = |name: &str| args.iter().any(|argument| argument == name);
    let words: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .filter(|argument| !argument.starts_with('-'))
        .collect();
    let here = match std::env::current_dir() {
        Ok(here) => here,
        Err(error) => {
            eprintln!("starlings: {error}");
            return 1;
        }
    };
    let result = match words.as_slice() {
        ["list"] | [] if !flag("--help") => list(&here).map(|worktrees| {
            if worktrees.is_empty() {
                vec!["No session worktrees in this repository.".to_string()]
            } else {
                worktrees
                    .iter()
                    .map(|worktree| {
                        format!(
                            "{:<28} {}{}",
                            worktree.name,
                            worktree.path.display(),
                            if worktree.dirty {
                                "  (uncommitted changes)"
                            } else {
                                ""
                            }
                        )
                    })
                    .collect()
            }
        }),
        ["prune"] => prune(&here, flag("--force"), flag("--dry-run")).map(|(removed, kept)| {
            let mut lines = vec![format!(
                "{} {} worktree(s){}",
                if flag("--dry-run") {
                    "Would remove"
                } else {
                    "Removed"
                },
                removed.len(),
                if removed.is_empty() {
                    String::new()
                } else {
                    format!(": {}", removed.join(", "))
                }
            )];
            if !kept.is_empty() {
                lines.push(format!(
                    "Kept for their uncommitted changes (--force removes them): {}",
                    kept.join(", ")
                ));
            }
            lines
        }),
        ["restore", name] => {
            create(&here, Some(name)).map(|path| vec![format!("{}", path.display())])
        }
        _ => {
            println!("{USAGE}");
            return if flag("--help") { 0 } else { 2 };
        }
    };
    match result {
        Ok(lines) => {
            for line in lines {
                println!("{line}");
            }
            0
        }
        Err(error) => {
            eprintln!("starlings: {error}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repository_with_a_commit() -> Option<tempfile::TempDir> {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path();
        git(path, &["init", "-q"]).ok()?;
        std::fs::write(path.join("file.txt"), "one\n").unwrap();
        git(path, &["add", "."]).ok()?;
        git(
            path,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "commit",
                "-q",
                "-m",
                "first",
            ],
        )
        .ok()?;
        Some(directory)
    }

    #[test]
    fn a_worktree_is_made_listed_pruned_when_clean_and_restored_on_its_branch() {
        // Without git there is nothing to test.
        let Some(directory) = repository_with_a_commit() else {
            return;
        };
        let path = create(directory.path(), Some("fix-login")).unwrap();
        assert!(path.join("file.txt").exists());
        assert_eq!(
            git(&path, &["branch", "--show-current"]).unwrap(),
            "starlings/fix-login"
        );
        // From inside a worktree the repository is still the main tree.
        let second = create(&path, Some("other")).unwrap();
        assert_eq!(second.parent(), path.parent());
        std::fs::write(second.join("new.txt"), "x").unwrap();
        let names: Vec<(String, bool)> = list(directory.path())
            .unwrap()
            .into_iter()
            .map(|worktree| (worktree.name, worktree.dirty))
            .collect();
        assert_eq!(
            names,
            [
                ("fix-login".to_string(), false),
                ("other".to_string(), true)
            ]
        );
        assert_eq!(
            git(directory.path(), &["status", "--porcelain"]).unwrap(),
            ""
        );

        let (removed, kept) = prune(directory.path(), false, false).unwrap();
        assert_eq!(
            (removed, kept),
            (vec!["fix-login".to_string()], vec!["other".to_string()])
        );
        assert!(!path.exists());
        // The branch outlives its worktree and comes back with restore.
        let restored = create(directory.path(), Some("fix-login")).unwrap();
        assert_eq!(
            git(&restored, &["branch", "--show-current"]).unwrap(),
            "starlings/fix-login"
        );
        assert!(create(directory.path(), Some("../escape")).is_err());
    }
}
