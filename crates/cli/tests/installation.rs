//! `starlings update` and `starlings uninstall` with the real binary: copied into
//! an installer-made layout, it runs the installer built into it. The release
//! listing is a `file://` copy of the GitHub API, so nothing touches the network.
#![cfg(unix)]

use std::path::PathBuf;
use std::process::{Command, Output};

struct Layout {
    root: tempfile::TempDir,
    exe: PathBuf,
    manifest: PathBuf,
}

fn layout(channel: &str) -> Layout {
    let root = tempfile::tempdir().unwrap();
    let bin = root.path().join("prefix/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let exe = bin.join("starlings");
    std::fs::copy(env!("CARGO_BIN_EXE_starlings"), &exe).unwrap();
    let manifest = root.path().join("prefix/share/starlings/install-manifest");
    std::fs::create_dir_all(manifest.parent().unwrap()).unwrap();
    std::fs::write(
        &manifest,
        format!(
            "version=v1.0.0\nchannel={channel}\nrepository=owner/name\ntarget=t\nfile={}\n",
            exe.display()
        ),
    )
    .unwrap();
    Layout {
        root,
        exe,
        manifest,
    }
}

fn run(layout: &Layout, args: &[&str], releases: &[&str]) -> Output {
    let api = layout.root.path().join("api");
    let listing = api.join("repos/owner/name/releases");
    std::fs::create_dir_all(listing.parent().unwrap()).unwrap();
    let tags: Vec<String> = releases
        .iter()
        .map(|tag| format!("{{\"tag_name\": \"{tag}\"}}"))
        .collect();
    std::fs::write(&listing, format!("[{}]", tags.join(","))).unwrap();
    let home = layout.root.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    Command::new(&layout.exe)
        .args(args)
        .env("HOME", &home)
        .env("TMPDIR", layout.root.path())
        .env(
            "STARLINGS_INSTALL_API_URL",
            format!("file://{}", api.display()),
        )
        .output()
        .unwrap()
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn update_check_follows_the_recorded_channel_and_never_moves_back() {
    let installed = "v1.0.0";
    let layout = layout("preview");
    let releases = ["v99.0.0-preview.1", "v0.0.1"];
    let check = run(&layout, &["update", "--check"], &releases);
    assert!(check.status.success(), "{}", text(&check));
    assert!(
        text(&check).contains(&format!(
            "Update available: {installed} -> v99.0.0-preview.1 (preview channel)"
        )),
        "{}",
        text(&check)
    );
    let stable = run(
        &layout,
        &["update", "--check", "--channel", "stable"],
        &releases,
    );
    assert!(stable.status.success(), "{}", text(&stable));
    assert!(
        text(&stable).contains(&format!("{installed} is newer than v0.0.1")),
        "{}",
        text(&stable)
    );
    let current = run(&layout, &["update"], &[installed]);
    assert!(
        text(&current).contains("is the newest preview release; nothing to do"),
        "{}",
        text(&current)
    );
}

#[test]
fn uninstall_removes_the_running_binary_and_its_record() {
    let layout = layout("stable");
    let dry = run(&layout, &["uninstall", "--dry-run"], &[]);
    assert!(dry.status.success(), "{}", text(&dry));
    // The installer works on the canonical prefix (on macOS /var is /private/var).
    let exe = layout.exe.canonicalize().unwrap();
    assert!(
        text(&dry).contains(&format!("would remove {}", exe.display())),
        "{}",
        text(&dry)
    );
    assert!(layout.exe.exists() && layout.manifest.exists());

    let removed = run(&layout, &["uninstall"], &[]);
    assert!(removed.status.success(), "{}", text(&removed));
    assert!(!layout.exe.exists() && !layout.manifest.exists());
    assert!(text(&removed).contains("Configuration and data were left in place"));
}

#[test]
fn a_binary_the_installer_did_not_place_says_how_to_update_it() {
    let output = Command::new(env!("CARGO_BIN_EXE_starlings"))
        .arg("update")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("was not installed by the Starlings installer"),
        "{stderr}"
    );
    assert!(
        stderr.contains("cargo install --locked --force"),
        "{stderr}"
    );

    let usage = Command::new(env!("CARGO_BIN_EXE_starlings"))
        .args(["update", "--purge"])
        .output()
        .unwrap();
    assert_eq!(usage.status.code(), Some(2));
    let help = Command::new(env!("CARGO_BIN_EXE_starlings"))
        .args(["uninstall", "--help"])
        .output()
        .unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("starlings uninstall [--purge"));
}
