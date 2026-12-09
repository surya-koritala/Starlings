//! Embed the built web UI (`crates/tauri-app/ui/dist`, from `npm run build`)
//! into `starlings-server` when it exists. Without it the server serves the
//! UI from `STARLINGS_WEB_UI_DIR`, or a page saying how to build it.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

fn walk(root: &Path, dir: &Path, files: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk(root, &path, files);
        } else if let Ok(relative) = path.strip_prefix(root) {
            let name = relative
                .components()
                .map(|part| part.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            files.push((name, path));
        }
    }
}

fn main() {
    println!("cargo:rerun-if-env-changed=STARLINGS_WEB_UI_DIST");
    println!("cargo:rerun-if-env-changed=STARLINGS_REQUIRE_WEB_UI");
    let dist = std::env::var_os("STARLINGS_WEB_UI_DIST")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../tauri-app/ui/dist")
        });
    let mut files = Vec::new();
    if dist.join("index.html").is_file() {
        println!("cargo:rerun-if-changed={}", dist.display());
        walk(&dist, &dist, &mut files);
        files.sort();
    }
    if files.is_empty() && std::env::var_os("STARLINGS_REQUIRE_WEB_UI").is_some() {
        panic!(
            "STARLINGS_REQUIRE_WEB_UI is set but {} has no built web UI: run `npm ci && npm run build` in crates/tauri-app/ui",
            dist.display()
        );
    }
    let mut code = String::from("pub static ASSETS: &[(&str, &[u8])] = &[\n");
    for (name, path) in &files {
        println!("cargo:rerun-if-changed={}", path.display());
        let _ = writeln!(
            code,
            "    ({name:?}, include_bytes!({:?})),",
            path.display().to_string()
        );
    }
    code.push_str("];\n");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("web_assets.rs");
    std::fs::write(out, code).unwrap();
}
