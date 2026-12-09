//! The index: one document that lists plugins, skills and skill bundles and
//! says where each can be fetched from. An index is a JSON or TOML file
//! (on disk or behind a URL), or a directory or git repository; a
//! repository without an index file is read as one by its layout.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::manifest::{PluginKind, PluginManifest, MANIFEST_FILE};
use crate::source::{self, Fetched, Location};

/// Index file names looked for at the top of a directory or repository.
pub const INDEX_FILES: [&str; 2] = ["index.json", "index.toml"];
/// The index consulted when none is configured.
pub const DEFAULT_INDEX: &str =
    "https://raw.githubusercontent.com/surya-koritala/Starlings/main/index.json";

/// A plugin an index offers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginEntry {
    pub name: String,
    pub version: String,
    pub description: String,
    pub kinds: Vec<PluginKind>,
    /// Where it is: a git URL (`URL#SUBDIR`), or a path relative to the
    /// index (its directory, or its `repository`).
    pub source: String,
    pub license: Option<String>,
    pub homepage: Option<String>,
    pub tags: Vec<String>,
    /// For a catalog entry with no repository of its own (an MCP server):
    /// the `[run]` of the manifest written at install.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run: Option<crate::manifest::RunSpec>,
}

/// `version` as a semantic version: as it is, padded (`1.2` -> `1.2.0`),
/// or `0.0.0`.
pub fn semantic_version(version: &str) -> String {
    let version = version.trim().trim_start_matches('v');
    if semver::Version::parse(version).is_ok() {
        return version.to_string();
    }
    let padded = match version.split('.').count() {
        1 => format!("{version}.0.0"),
        2 => format!("{version}.0"),
        _ => String::new(),
    };
    if semver::Version::parse(&padded).is_ok() {
        padded
    } else {
        "0.0.0".into()
    }
}

impl PluginEntry {
    /// The manifest a catalog entry installs as (`None` for an entry that
    /// points at a directory or repository).
    pub fn generated_manifest(&self) -> Option<String> {
        let run = self.run.clone()?;
        let mut description: String = self
            .description
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        while description.len() > 300 {
            description.pop();
        }
        let manifest = PluginManifest {
            name: self.name.clone(),
            version: semantic_version(&self.version),
            description,
            license: self.license.clone(),
            homepage: self.homepage.clone(),
            kinds: vec![PluginKind::Tools],
            protocol: crate::manifest::PluginProtocol::Mcp,
            run: Some(run),
            commands: Vec::new(),
            hooks: Vec::new(),
            provider: None,
            platform: None,
            memory: None,
            voice: None,
            pages: Vec::new(),
            context_engine: None,
            delegation: None,
            idle_tasks: Vec::new(),
        };
        toml::to_string(&manifest).ok()
    }
}

/// A skill an index offers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SkillEntry {
    pub name: String,
    pub version: String,
    pub description: String,
    pub category: String,
    /// Where its directory is; as [`PluginEntry::source`].
    pub source: String,
    pub tags: Vec<String>,
}

/// A named set of skills installed together.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BundleEntry {
    pub name: String,
    pub description: String,
    pub skills: Vec<String>,
}

/// An index document.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Index {
    /// Format version; this is 1.
    pub schema: u32,
    pub name: String,
    pub description: String,
    /// The git repository relative `source` values are directories of, for
    /// an index served over HTTP.
    pub repository: Option<String>,
    pub plugins: Vec<PluginEntry>,
    pub skills: Vec<SkillEntry>,
    pub bundles: Vec<BundleEntry>,
}

impl Index {
    /// Parse an index document: TOML when `toml`, JSON otherwise.
    pub fn parse(text: &str, toml: bool) -> Result<Self, String> {
        let index: Self = if toml {
            ::toml::from_str(text).map_err(|error| format!("invalid index: {error}"))?
        } else {
            serde_json::from_str(text).map_err(|error| format!("invalid index: {error}"))?
        };
        if index.schema > 1 {
            return Err(format!(
                "index schema {} is newer than this release reads (1)",
                index.schema
            ));
        }
        Ok(index)
    }

    /// The index a directory's layout implies: plugins at `plugin.toml`,
    /// `plugins/*/plugin.toml` and `*/plugin.toml`; skills at `SKILL.md`,
    /// `skills/*/SKILL.md`, `skills/<category>/*/SKILL.md` and
    /// `*/SKILL.md`. A manifest or skill that does not load is left out.
    pub fn from_layout(root: &Path) -> Self {
        let mut index = Self {
            schema: 1,
            name: root
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            ..Default::default()
        };
        let children = |directory: &Path| -> Vec<PathBuf> {
            let mut found: Vec<PathBuf> = std::fs::read_dir(directory)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
                .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
                .map(|entry| entry.path())
                .collect();
            found.sort();
            found
        };
        let relative = |path: &Path| -> String {
            let text = path
                .strip_prefix(root)
                .unwrap_or(path)
                .components()
                .map(|part| part.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            if text.is_empty() {
                ".".into()
            } else {
                text
            }
        };
        let mut plugin_dirs = vec![root.to_path_buf()];
        plugin_dirs.extend(children(&root.join("plugins")));
        plugin_dirs.extend(children(root));
        for directory in plugin_dirs {
            if !directory.join(MANIFEST_FILE).is_file() {
                continue;
            }
            if let Ok(manifest) = PluginManifest::load(&directory) {
                index.plugins.push(PluginEntry {
                    name: manifest.name,
                    version: manifest.version,
                    description: manifest.description,
                    kinds: manifest.kinds,
                    source: relative(&directory),
                    license: manifest.license,
                    homepage: manifest.homepage,
                    tags: Vec::new(),
                    run: None,
                });
            }
        }
        let mut skill_dirs: Vec<(PathBuf, String)> = vec![(root.to_path_buf(), String::new())];
        for directory in children(&root.join("skills")) {
            if directory.join(kernel::skills::SKILL_MD).is_file() {
                skill_dirs.push((directory, String::new()));
            } else {
                let category = relative(&directory)
                    .rsplit('/')
                    .next()
                    .unwrap_or_default()
                    .to_string();
                for skill in children(&directory) {
                    skill_dirs.push((skill, category.clone()));
                }
            }
        }
        skill_dirs.extend(
            children(root)
                .into_iter()
                .map(|directory| (directory, String::new())),
        );
        for (directory, category) in skill_dirs {
            if !directory.join(kernel::skills::SKILL_MD).is_file() {
                continue;
            }
            if let Ok(bundle) = kernel::skills::SkillBundle::from_dir(&directory) {
                index.skills.push(SkillEntry {
                    name: bundle.manifest.name.clone(),
                    version: bundle.version.to_string(),
                    description: bundle.manifest.description.clone(),
                    category,
                    source: relative(&directory),
                    tags: Vec::new(),
                });
            }
        }
        index
    }
}

enum Base {
    Directory(PathBuf),
    Remote,
}

/// An index that was read, and what its relative sources are relative to.
pub struct LoadedIndex {
    /// The location as configured.
    pub location: String,
    pub index: Index,
    base: Base,
    _fetched: Option<Fetched>,
}

impl LoadedIndex {
    /// An index built in the program (the skills shipped in the binary).
    pub fn built_in(location: &str, index: Index) -> Self {
        Self {
            location: location.to_string(),
            index,
            base: Base::Remote,
            _fetched: None,
        }
    }

    /// Where plugin `entry` can be installed from: a written manifest for a
    /// catalog entry or a bundled plugin (kept in the returned directory,
    /// removed when it is dropped), else its resolved `source`.
    pub fn materialize(
        &self,
        entry: &PluginEntry,
    ) -> Result<(Location, Option<tempfile::TempDir>), String> {
        let files: Vec<(String, String)> = if let Some(name) = entry
            .source
            .strip_prefix(crate::bundled::BUILTIN_SOURCE)
            .and_then(|rest| rest.strip_prefix(':'))
        {
            crate::bundled::files(name)
                .ok_or_else(|| format!("no bundled plugin is called '{name}'"))?
        } else if let Some(manifest) = entry.generated_manifest() {
            vec![(MANIFEST_FILE.to_string(), manifest)]
        } else {
            return Ok((self.resolve(&entry.source)?, None));
        };
        let directory = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = directory.path().join(&entry.name);
        for (path, text) in files {
            let file = root.join(&path);
            if let Some(parent) = file.parent() {
                std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
            }
            std::fs::write(&file, text).map_err(|error| error.to_string())?;
        }
        Ok((Location::Path(root), Some(directory)))
    }

    /// Where an entry's `source` is.
    pub fn resolve(&self, entry_source: &str) -> Result<Location, String> {
        let location = Location::parse(entry_source);
        let Location::Path(path) = &location else {
            return Ok(location);
        };
        if path.is_absolute() {
            return Ok(location);
        }
        let relative = entry_source.trim_start_matches("./");
        if relative
            .split('/')
            .any(|part| part == ".." || part.contains('\\'))
        {
            return Err(format!("source '{entry_source}' leaves the index"));
        }
        match (&self.base, &self.index.repository) {
            (Base::Directory(directory), _) => Ok(Location::Path(if relative == "." {
                directory.clone()
            } else {
                directory.join(relative)
            })),
            (Base::Remote, Some(repository)) => Ok(Location::Git {
                url: repository.clone(),
                subdir: (relative != "." && !relative.is_empty()).then(|| relative.to_string()),
            }),
            (Base::Remote, None) => Err(format!(
                "source '{entry_source}' is relative, and the index at {} names no `repository`",
                self.location
            )),
        }
    }
}

fn read_index_file(path: &Path) -> Result<Index, String> {
    let text =
        std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    Index::parse(&text, path.extension().is_some_and(|ext| ext == "toml"))
}

fn from_directory(location: &str, fetched: Fetched) -> Result<LoadedIndex, String> {
    let directory = fetched.directory.clone();
    let index = match INDEX_FILES
        .iter()
        .map(|name| directory.join(name))
        .find(|path| path.is_file())
    {
        Some(path) => read_index_file(&path)?,
        None => Index::from_layout(&directory),
    };
    Ok(LoadedIndex {
        location: location.to_string(),
        index,
        base: Base::Directory(directory),
        _fetched: Some(fetched),
    })
}

/// Read the index at `location`.
pub async fn load(location: &str) -> Result<LoadedIndex, String> {
    if location == crate::bundled::BUILTIN_SOURCE {
        return Ok(LoadedIndex::built_in(location, crate::bundled::index()));
    }
    if let Some(catalog) = crate::catalog::Catalog::parse(location) {
        let index = crate::catalog::load(&catalog, location, crate::catalog::ttl()).await?;
        return Ok(LoadedIndex::built_in(location, index));
    }
    match Location::parse(location) {
        Location::Http(url) => {
            let text = source::http_text(&url).await?;
            let toml = url
                .split(['?', '#'])
                .next()
                .unwrap_or(&url)
                .ends_with(".toml");
            Ok(LoadedIndex {
                location: location.to_string(),
                index: Index::parse(&text, toml)?,
                base: Base::Remote,
                _fetched: None,
            })
        }
        Location::Path(path) if path.is_file() => Ok(LoadedIndex {
            location: location.to_string(),
            index: read_index_file(&path)?,
            base: Base::Directory(
                path.parent()
                    .filter(|parent| !parent.as_os_str().is_empty())
                    .unwrap_or(Path::new("."))
                    .to_path_buf(),
            ),
            _fetched: None,
        }),
        parsed => {
            // A clone blocks; indexes are few and this is a command.
            let fetched = tokio::task::spawn_blocking(move || source::fetch_directory(&parsed))
                .await
                .map_err(|error| error.to_string())??;
            from_directory(location, fetched)
        }
    }
}

/// Read every index of `locations`; one that cannot be read is reported
/// and the others still load.
pub async fn load_all(locations: &[String]) -> (Vec<LoadedIndex>, Vec<String>) {
    let mut loaded = Vec::new();
    let mut problems = Vec::new();
    for location in locations {
        match load(location).await {
            Ok(index) => loaded.push(index),
            Err(error) => problems.push(format!("index {location}: {error}")),
        }
    }
    (loaded, problems)
}

/// How well `fields` (weight, text) match `query`: 0 when a word of the
/// query appears nowhere, else the sum of the weights of the fields each
/// word appears in. An empty query matches everything with 1.
pub fn match_score(query: &str, fields: &[(u32, &str)]) -> u32 {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return 1;
    }
    let lowered: Vec<(u32, String)> = fields
        .iter()
        .map(|(weight, text)| (*weight, text.to_lowercase()))
        .collect();
    let mut total = 0;
    for word in &words {
        let score: u32 = lowered
            .iter()
            .filter(|(_, text)| text.contains(word.as_str()))
            .map(|(weight, _)| *weight)
            .sum();
        if score == 0 {
            return 0;
        }
        total += score;
    }
    total
}

impl PluginEntry {
    /// [`match_score`] of this entry.
    pub fn score(&self, query: &str) -> u32 {
        let kinds = self
            .kinds
            .iter()
            .map(|kind| kind.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        match_score(
            query,
            &[
                (4, &self.name),
                (2, &self.tags.join(" ")),
                (2, &kinds),
                (1, &self.description),
            ],
        )
    }
}

impl SkillEntry {
    /// [`match_score`] of this entry.
    pub fn score(&self, query: &str) -> u32 {
        match_score(
            query,
            &[
                (4, &self.name),
                (2, &self.tags.join(" ")),
                (2, &self.category),
                (1, &self.description),
            ],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    const SKILL: &str = "---\nname: tidy-notes\ndescription: Tidy a folder of notes.\n---\n\n# Tidy notes\n\nDo it.\n";

    #[tokio::test]
    async fn a_directory_without_an_index_file_is_read_by_its_layout() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        write(
            &root.join("plugins/echo/plugin.toml"),
            "name = \"echo\"\nversion = \"0.1.0\"\ndescription = \"Echo tool\"\nprotocol = \"mcp\"\n[run]\ncommand = \"echo\"\n",
        );
        write(&root.join("plugins/broken/plugin.toml"), "name = 1");
        write(&root.join("skills/tidy-notes/SKILL.md"), SKILL);
        write(
            &root.join("skills/writing/edit-draft/SKILL.md"),
            &SKILL.replace("tidy-notes", "edit-draft"),
        );
        let loaded = load(&root.to_string_lossy()).await.unwrap();
        assert_eq!(loaded.index.plugins.len(), 1);
        assert_eq!(loaded.index.plugins[0].source, "plugins/echo");
        assert_eq!(loaded.index.plugins[0].kinds, [PluginKind::Tools]);
        let skills: Vec<(&str, &str)> = loaded
            .index
            .skills
            .iter()
            .map(|skill| (skill.name.as_str(), skill.category.as_str()))
            .collect();
        assert_eq!(skills, [("tidy-notes", ""), ("edit-draft", "writing")]);
        assert_eq!(
            loaded.resolve("plugins/echo").unwrap(),
            Location::Path(root.join("plugins/echo"))
        );
        assert!(loaded.resolve("../outside").is_err());
    }

    #[tokio::test]
    async fn an_index_file_resolves_sources_against_itself_or_its_repository() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("index.toml");
        write(
            &file,
            "schema = 1\nname = \"mine\"\n[[plugins]]\nname = \"a\"\nversion = \"1.0.0\"\nsource = \"./a\"\nkinds = [\"tools\", \"memory\"]\n[[plugins]]\nname = \"b\"\nsource = \"https://github.com/o/r#b\"\n[[bundles]]\nname = \"writing\"\nskills = [\"x\", \"y\"]\n",
        );
        let loaded = load(&file.to_string_lossy()).await.unwrap();
        assert_eq!(
            loaded.resolve(&loaded.index.plugins[0].source).unwrap(),
            Location::Path(temp.path().join("a"))
        );
        assert_eq!(
            loaded.resolve(&loaded.index.plugins[1].source).unwrap(),
            Location::parse("https://github.com/o/r#b")
        );
        assert_eq!(loaded.index.bundles[0].skills, ["x", "y"]);

        let remote = |repository: Option<&str>| LoadedIndex {
            location: "https://h/index.json".into(),
            index: Index {
                repository: repository.map(str::to_string),
                ..Default::default()
            },
            base: Base::Remote,
            _fetched: None,
        };
        assert_eq!(
            remote(Some("https://github.com/o/r"))
                .resolve("examples/plugins/x")
                .unwrap(),
            Location::parse("https://github.com/o/r#examples/plugins/x")
        );
        assert!(remote(None).resolve("examples/plugins/x").is_err());
        assert!(Index::parse("{\"schema\": 2}", false).is_err());
    }

    #[test]
    fn every_word_of_a_query_must_match_and_names_weigh_most() {
        let entry = |name: &str, description: &str| PluginEntry {
            name: name.into(),
            description: description.into(),
            kinds: vec![PluginKind::Memory],
            ..Default::default()
        };
        let by_name = entry("vector-memory", "Stores things");
        let by_description = entry("recall", "A vector store for memory");
        assert!(by_name.score("vector") > by_description.score("vector"));
        assert!(by_description.score("vector memory") > 0);
        assert_eq!(by_name.score("vector weather"), 0);
        assert_eq!(by_name.score(""), 1);
        assert!(entry("x", "y").score("memory") > 0, "kinds are searched");
    }
}
