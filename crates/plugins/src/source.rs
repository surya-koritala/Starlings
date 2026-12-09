//! Where plugins, skills and indexes come from: a local path, a git
//! repository or an HTTP URL; and copying and digesting a directory.

use std::path::{Path, PathBuf};

/// Largest index or other document fetched over HTTP.
pub const MAX_FETCH_BYTES: usize = 4 * 1024 * 1024;
/// Most files in one installed plugin.
pub const MAX_TREE_FILES: usize = 4000;
/// Most bytes in one installed plugin.
pub const MAX_TREE_BYTES: u64 = 256 * 1024 * 1024;

/// A place a plugin, a skill or an index can be read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Location {
    /// A file or directory on this machine.
    Path(PathBuf),
    /// A git repository, optionally one directory of it (`URL#SUBDIR`).
    Git { url: String, subdir: Option<String> },
    /// A document served over HTTP(S).
    Http(String),
}

const GIT_HOSTS: [&str; 5] = [
    "github.com",
    "gitlab.com",
    "bitbucket.org",
    "codeberg.org",
    "git.sr.ht",
];

impl Location {
    /// Read a location as a person writes it. `git+URL` forces a
    /// repository; an `http(s)` URL is a repository when it ends in `.git`,
    /// carries a `#SUBDIR` or is on a well-known git host, and a document
    /// otherwise; `ssh://`, `git@` and `file://` are repositories; anything
    /// else is a path.
    pub fn parse(text: &str) -> Self {
        let text = text.trim();
        let git = |text: &str| {
            let (url, subdir) = match text.split_once('#') {
                Some((url, subdir)) if !subdir.is_empty() => (url, Some(subdir.to_string())),
                Some((url, _)) => (url, None),
                None => (text, None),
            };
            Self::Git {
                url: url.to_string(),
                subdir,
            }
        };
        if let Some(rest) = text.strip_prefix("git+") {
            return git(rest);
        }
        if ["ssh://", "git@", "file://"]
            .iter()
            .any(|prefix| text.starts_with(prefix))
        {
            return git(text);
        }
        if text.starts_with("https://") || text.starts_with("http://") {
            let host = text
                .split("://")
                .nth(1)
                .and_then(|rest| rest.split('/').next())
                .unwrap_or_default();
            let path = text.split('#').next().unwrap_or_default();
            let document = [".json", ".toml", ".md", ".txt"]
                .iter()
                .any(|extension| path.ends_with(extension));
            if !document
                && (text.contains('#') || path.ends_with(".git") || GIT_HOSTS.contains(&host))
            {
                return git(text);
            }
            return Self::Http(text.to_string());
        }
        Self::Path(PathBuf::from(text))
    }

    /// The text [`Location::parse`] reads back.
    pub fn display(&self) -> String {
        match self {
            Self::Path(path) => path.display().to_string(),
            Self::Git {
                url,
                subdir: Some(subdir),
            } => format!("{url}#{subdir}"),
            Self::Git { url, subdir: None } => url.clone(),
            Self::Http(url) => url.clone(),
        }
    }
}

/// A fetched directory; a clone is removed when this is dropped.
pub struct Fetched {
    _clone: Option<tempfile::TempDir>,
    /// The directory to read.
    pub directory: PathBuf,
}

fn safe_subdir(subdir: &str) -> Result<(), String> {
    if subdir
        .split('/')
        .any(|part| part.is_empty() || part == ".." || part.starts_with('.') || part.contains('\\'))
    {
        return Err("the subdirectory must stay inside the repository".into());
    }
    Ok(())
}

/// Clone `url` shallowly into a temporary directory. Only plain transports
/// are allowed, nothing is prompted for, and no hook of the repository runs
/// (a fresh clone has none).
pub fn clone_git(url: &str, subdir: Option<&str>) -> Result<Fetched, String> {
    if url.starts_with('-') || url.contains(char::is_whitespace) {
        return Err("not a repository URL".into());
    }
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let checkout = temp.path().join("repo");
    let output = std::process::Command::new("git")
        .args([
            "-c",
            "protocol.ext.allow=never",
            "-c",
            "protocol.allow=user",
            "clone",
            "--depth",
            "1",
            "--quiet",
            "--",
            url,
        ])
        .arg(&checkout)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| format!("cannot run git: {error}"))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "git clone of {url} failed: {}",
            detail.lines().last().unwrap_or("no output").trim()
        ));
    }
    let directory = match subdir {
        Some(subdir) => {
            safe_subdir(subdir)?;
            checkout.join(subdir)
        }
        None => checkout,
    };
    if !directory.is_dir() {
        return Err(format!("{url} has no such directory"));
    }
    Ok(Fetched {
        _clone: Some(temp),
        directory,
    })
}

/// The commit a clone is at, when git can tell.
pub fn git_revision(directory: &Path) -> Option<String> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
        .filter(|revision| !revision.is_empty())
}

/// The directory behind `location`: the path itself, or a fresh clone.
pub fn fetch_directory(location: &Location) -> Result<Fetched, String> {
    match location {
        Location::Path(path) if path.is_dir() => Ok(Fetched {
            _clone: None,
            directory: path.clone(),
        }),
        Location::Path(path) => Err(format!("{} is not a directory", path.display())),
        Location::Git { url, subdir } => clone_git(url, subdir.as_deref()),
        Location::Http(url) => Err(format!(
            "{url} is a document, not a directory; give a path or a git repository (git+URL forces one)"
        )),
    }
}

/// The text at `url`, at most [`MAX_FETCH_BYTES`].
pub async fn http_text(url: &str) -> Result<String, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .user_agent(concat!("starlings/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|error| error.to_string())?;
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|error| format!("{url}: {error}"))?;
    if !response.status().is_success() {
        return Err(format!("{url}: HTTP {}", response.status().as_u16()));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| format!("{url}: {error}"))?
    {
        if bytes.len() + chunk.len() > MAX_FETCH_BYTES {
            return Err(format!("{url}: larger than {MAX_FETCH_BYTES} bytes"));
        }
        bytes.extend_from_slice(&chunk);
    }
    String::from_utf8(bytes).map_err(|_| format!("{url}: not UTF-8 text"))
}

/// The regular files under `root`, as paths relative to it with `/`
/// separators, sorted. `.git` is left out. A symbolic link or a special
/// file is an error: nothing is followed.
pub fn tree_files(root: &Path) -> Result<Vec<String>, String> {
    let mut files = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        let entries = std::fs::read_dir(&directory)
            .map_err(|error| format!("{}: {error}", directory.display()))?;
        for entry in entries {
            let entry = entry.map_err(|error| error.to_string())?;
            let path = entry.path();
            let kind = entry.file_type().map_err(|error| error.to_string())?;
            if entry.file_name() == ".git" {
                continue;
            }
            if kind.is_dir() {
                pending.push(path);
            } else if kind.is_file() {
                let relative = path
                    .strip_prefix(root)
                    .map_err(|error| error.to_string())?
                    .components()
                    .map(|part| part.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/");
                files.push(relative);
                if files.len() > MAX_TREE_FILES {
                    return Err(format!("more than {MAX_TREE_FILES} files"));
                }
            } else {
                return Err(format!(
                    "{} is a symbolic link or a special file; nothing is followed",
                    path.display()
                ));
            }
        }
    }
    files.sort();
    Ok(files)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// `sha256:<hex>` over the names and contents of the files under `root`.
pub fn tree_digest(root: &Path) -> Result<String, String> {
    let mut context = ring::digest::Context::new(&ring::digest::SHA256);
    for file in tree_files(root)? {
        let bytes = std::fs::read(root.join(&file)).map_err(|error| format!("{file}: {error}"))?;
        context.update(&(file.len() as u64).to_be_bytes());
        context.update(file.as_bytes());
        context.update(&(bytes.len() as u64).to_be_bytes());
        context.update(&bytes);
    }
    Ok(format!("sha256:{}", hex(context.finish().as_ref())))
}

/// Copy the files under `from` into the new directory `to`, keeping the
/// executable bit. Fails, leaving nothing behind, on a link, a special file
/// or a tree over the limits.
pub fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    let files = tree_files(from)?;
    let copy = || -> Result<(), String> {
        let mut total = 0u64;
        for file in &files {
            let source = from.join(file);
            let target = to.join(file);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
            }
            total += std::fs::copy(&source, &target).map_err(|error| format!("{file}: {error}"))?;
            if total > MAX_TREE_BYTES {
                return Err(format!("larger than {MAX_TREE_BYTES} bytes"));
            }
        }
        Ok(())
    };
    std::fs::create_dir_all(to).map_err(|error| format!("{}: {error}", to.display()))?;
    copy().inspect_err(|_| {
        let _ = std::fs::remove_dir_all(to);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locations_are_told_apart_by_how_they_are_written() {
        let git = |url: &str, subdir: Option<&str>| Location::Git {
            url: url.into(),
            subdir: subdir.map(str::to_string),
        };
        for (text, expected) in [
            (
                "https://github.com/o/r",
                git("https://github.com/o/r", None),
            ),
            (
                "https://github.com/o/r#plugins/x",
                git("https://github.com/o/r", Some("plugins/x")),
            ),
            (
                "https://example.com/repo.git",
                git("https://example.com/repo.git", None),
            ),
            (
                "git+https://example.com/repo",
                git("https://example.com/repo", None),
            ),
            ("git@host:o/r.git", git("git@host:o/r.git", None)),
            ("file:///srv/repo#a", git("file:///srv/repo", Some("a"))),
            (
                "https://example.com/index.json",
                Location::Http("https://example.com/index.json".into()),
            ),
            (
                "https://raw.githubusercontent.com/o/r/main/index.json",
                Location::Http("https://raw.githubusercontent.com/o/r/main/index.json".into()),
            ),
            (
                "https://example.com/catalog",
                Location::Http("https://example.com/catalog".into()),
            ),
            ("./plugins/x", Location::Path("./plugins/x".into())),
        ] {
            assert_eq!(Location::parse(text), expected, "{text}");
        }
        assert_eq!(
            Location::parse("https://github.com/o/r#a/b").display(),
            "https://github.com/o/r#a/b"
        );
        assert!(safe_subdir("a/../b").is_err());
        assert!(safe_subdir(".git").is_err());
        assert!(safe_subdir("plugins/x").is_ok());
    }

    #[test]
    fn a_tree_is_copied_and_its_digest_follows_names_and_contents() {
        let temp = tempfile::tempdir().unwrap();
        let from = temp.path().join("from");
        std::fs::create_dir_all(from.join("bin")).unwrap();
        std::fs::create_dir_all(from.join(".git")).unwrap();
        std::fs::write(from.join("plugin.toml"), "a").unwrap();
        std::fs::write(from.join("bin/run"), "b").unwrap();
        std::fs::write(from.join(".git/config"), "ignored").unwrap();
        assert_eq!(tree_files(&from).unwrap(), ["bin/run", "plugin.toml"]);
        let to = temp.path().join("to");
        copy_tree(&from, &to).unwrap();
        assert!(!to.join(".git").exists());
        let digest = tree_digest(&from).unwrap();
        assert_eq!(digest, tree_digest(&to).unwrap());
        std::fs::write(to.join("bin/run"), "c").unwrap();
        assert_ne!(digest, tree_digest(&to).unwrap());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc/passwd", from.join("link")).unwrap();
            let refused = temp.path().join("refused");
            assert!(copy_tree(&from, &refused)
                .unwrap_err()
                .contains("symbolic link"));
            assert!(!refused.exists());
        }
    }
}
