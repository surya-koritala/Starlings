//! `docs/CONFIG_REFERENCE.md` is generated from the configuration structs,
//! so a key cannot be added without its row. Regenerate with
//! `STARLINGS_UPDATE_CONFIG_REFERENCE=1 cargo test -p starlings-cli --test config_reference`.

#[test]
// Defaults differ by platform (sandbox, paths); the reference is the Linux one.
#[cfg(target_os = "linux")]
fn the_configuration_reference_matches_the_configuration_structs() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/CONFIG_REFERENCE.md");
    let generated = starlings_cli::config_cmd::reference();
    if std::env::var_os("STARLINGS_UPDATE_CONFIG_REFERENCE").is_some() {
        std::fs::write(&path, &generated).unwrap();
    }
    let committed = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        committed == generated,
        "docs/CONFIG_REFERENCE.md is out of date: run\n  STARLINGS_UPDATE_CONFIG_REFERENCE=1 cargo test -p starlings-cli --test config_reference"
    );
}

#[test]
fn every_key_of_the_reference_can_be_read() {
    let config = kernel::config::Config::default();
    for key in starlings_cli::config_schema::keys() {
        if key.path.contains("<name>") || key.path.contains("[]") {
            continue;
        }
        assert!(
            starlings_cli::config_cmd::get(&config, &key.path, false).is_ok(),
            "config get {} failed",
            key.path
        );
    }
}
