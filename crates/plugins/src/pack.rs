//! Plugin packs: one JSON file holding a plugin directory, for sharing a
//! plugin without a repository (`starlings plugin pack`). Installing one
//! unpacks it into a temporary directory and checks its digest; the files
//! then go through the same scan and grant as any plugin.

use std::path::Path;

use base64::Engine;
use serde_json::{json, Map, Value};

use crate::manifest::PluginManifest;
use crate::source;

/// Format name inside a pack.
pub const PACK_FORMAT: &str = "starlings-plugin-pack/1";
/// File name ending of a pack.
pub const PACK_SUFFIX: &str = ".splugin.json";

/// The pack of the plugin in `directory`.
pub fn pack(directory: &Path) -> Result<Value, String> {
    let manifest = PluginManifest::load(directory)?;
    let mut files = Map::new();
    for path in source::tree_files(directory)? {
        let bytes =
            std::fs::read(directory.join(&path)).map_err(|error| format!("{path}: {error}"))?;
        files.insert(
            path,
            json!(base64::engine::general_purpose::STANDARD.encode(bytes)),
        );
    }
    Ok(json!({
        "format": PACK_FORMAT,
        "name": manifest.name,
        "version": manifest.version,
        "digest": source::tree_digest(directory)?,
        "files": files,
    }))
}

/// Unpack `text` into a new temporary directory; the plugin is at
/// `<dir>/<name>`. Refused when a path leaves the plugin or the files do
/// not have the recorded digest.
pub fn unpack(text: &str) -> Result<(tempfile::TempDir, std::path::PathBuf), String> {
    let pack: Value = serde_json::from_str(text).map_err(|error| format!("not a pack: {error}"))?;
    if pack.get("format").and_then(Value::as_str) != Some(PACK_FORMAT) {
        return Err(format!("not a {PACK_FORMAT} file"));
    }
    let name = pack
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| crate::manifest::valid_name(name))
        .ok_or("the pack names no valid plugin")?;
    let directory = tempfile::tempdir().map_err(|error| error.to_string())?;
    let root = directory.path().join(name);
    let files = pack
        .get("files")
        .and_then(Value::as_object)
        .ok_or("the pack has no files")?;
    for (path, data) in files {
        if path.is_empty()
            || path.starts_with('/')
            || path.contains('\\')
            || path
                .split('/')
                .any(|part| part.is_empty() || part == "." || part == "..")
        {
            return Err(format!("'{path}' leaves the plugin"));
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data.as_str().unwrap_or_default())
            .map_err(|error| format!("{path}: {error}"))?;
        let file = root.join(path);
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        std::fs::write(&file, bytes).map_err(|error| error.to_string())?;
    }
    let digest = source::tree_digest(&root)?;
    if pack.get("digest").and_then(Value::as_str) != Some(digest.as_str()) {
        return Err("the files do not match the pack's digest".into());
    }
    PluginManifest::load(&root)?;
    Ok((directory, root))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pack_round_trips_and_tampering_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("greeter");
        std::fs::create_dir_all(source.join("skills/hello")).unwrap();
        std::fs::write(
            source.join("plugin.toml"),
            "name = \"greeter\"\nversion = \"1.0.0\"\n[[commands]]\nname = \"hi\"\nprompt = \"Say hi {args}\"\n",
        )
        .unwrap();
        std::fs::write(source.join("skills/hello/notes.txt"), [0u8, 159, 146, 150]).unwrap();
        let packed = pack(&source).unwrap();
        let (_keep, root) = unpack(&packed.to_string()).unwrap();
        assert_eq!(
            source::tree_digest(&root).unwrap(),
            source::tree_digest(&source).unwrap()
        );
        let mut tampered = packed.clone();
        tampered["files"]["plugin.toml"] = json!(base64::engine::general_purpose::STANDARD
            .encode("name = \"greeter\"\nversion = \"9.9.9\"\n"));
        assert!(unpack(&tampered.to_string())
            .unwrap_err()
            .contains("digest"));
        let mut escaping = packed;
        escaping["files"]["../evil"] = json!("");
        assert!(unpack(&escaping.to_string())
            .unwrap_err()
            .contains("leaves"));
        assert!(unpack("{}").is_err());
    }
}
