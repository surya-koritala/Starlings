//! Release-SLO synthetic load driver for the 30-day target deployment.
//!
//! ```text
//! slo-load-driver --validate [--manifest PATH]
//! slo-load-driver steady   [--manifest PATH] [--duration-seconds N] [--report PATH]
//! slo-load-driver campaign [--manifest PATH] [--report PATH]
//! slo-load-driver enforcement-check
//! ```
//!
//! Connects with the SDK connection profile (`STARLINGS_ADDR`,
//! `STARLINGS_TLS_CA`, `STARLINGS_TLS_SERVER_NAME`) and the system credential
//! in `STARLINGS_SERVER_TOKEN`. `steady` runs until stopped unless a duration
//! is given; run it under a restarting supervisor. `--smoke` lifts the SLO
//! volume floors for development only.

use std::path::PathBuf;
use std::time::Duration;

use os_benchmark::slo_driver::{enforcement_check, run_campaign, run_steady, Target, Workload};
use starlings_sdk::ConnectionProfile;

const DEFAULT_MANIFEST: &str = include_str!("../../slo-workload.toml");

fn fail(message: impl std::fmt::Display) -> ! {
    eprintln!("slo-load-driver: {message}");
    std::process::exit(1);
}

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let (mut phase, mut manifest, mut duration, mut report, mut smoke) =
        (None, None::<PathBuf>, None, None::<PathBuf>, false);
    while let Some(arg) = args.next() {
        let mut value = |name: &str| {
            args.next()
                .unwrap_or_else(|| fail(format!("{name} needs a value")))
        };
        match arg.as_str() {
            "--validate" | "steady" | "campaign" | "enforcement-check" => phase = Some(arg),
            "--manifest" => manifest = Some(PathBuf::from(value("--manifest"))),
            "--duration-seconds" => {
                duration = Some(Duration::from_secs(
                    value("--duration-seconds")
                        .parse()
                        .unwrap_or_else(|_| fail("--duration-seconds must be an integer")),
                ))
            }
            "--report" => report = Some(PathBuf::from(value("--report"))),
            "--smoke" => smoke = true,
            other => fail(format!("unknown argument {other}")),
        }
    }
    let phase = phase.unwrap_or_else(|| fail("choose --validate, steady or campaign"));
    let text = match &manifest {
        Some(path) => std::fs::read_to_string(path)
            .unwrap_or_else(|error| fail(format!("read {}: {error}", path.display()))),
        None => DEFAULT_MANIFEST.to_string(),
    };
    let digest = ring::digest::digest(&ring::digest::SHA256, text.as_bytes())
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let workload = Workload::parse(&text).unwrap_or_else(|error| fail(error));
    if !smoke {
        workload
            .check_slo_volumes()
            .unwrap_or_else(|error| fail(error));
    }
    if phase == "--validate" {
        println!("validated {} manifest sha256 {digest}", workload.suite);
        return;
    }

    let target = Target {
        profile: ConnectionProfile::from_env().unwrap_or_else(|error| fail(error)),
        system_token: kernel::config::legacy_env::var("STARLINGS_SERVER_TOKEN").ok(),
    };
    if phase == "enforcement-check" {
        let check = enforcement_check(&target)
            .await
            .unwrap_or_else(|error| fail(error));
        println!("{check}");
        if check["passed"] != true {
            std::process::exit(1);
        }
        return;
    }
    let started_at = chrono::Utc::now().to_rfc3339();
    eprintln!("slo-load-driver: {phase} with manifest sha256 {digest}");
    let (result, passed) = if phase == "steady" {
        let steady = run_steady(&target, &workload, duration)
            .await
            .unwrap_or_else(|error| fail(error));
        let passed = steady.control.failed + steady.turns.failed + steady.tools.failed == 0;
        (serde_json::json!({ "steady": steady }), passed)
    } else {
        let campaign = run_campaign(&target, &workload)
            .await
            .unwrap_or_else(|error| fail(error));
        let passed = campaign.passed;
        (serde_json::json!({ "campaign": campaign }), passed)
    };
    let mut output = serde_json::json!({
        "schema_version": 1,
        "suite": workload.suite,
        "manifest_sha256": digest,
        "smoke": smoke,
        "started_at": started_at,
        "ended_at": chrono::Utc::now().to_rfc3339(),
        "passed": passed,
    });
    output
        .as_object_mut()
        .expect("report object")
        .extend(result.as_object().expect("phase object").clone());
    let rendered = serde_json::to_string_pretty(&output).expect("report serializes");
    match report {
        Some(path) => std::fs::write(&path, rendered + "\n")
            .unwrap_or_else(|error| fail(format!("write {}: {error}", path.display()))),
        None => println!("{rendered}"),
    }
    if !passed {
        std::process::exit(1);
    }
}
