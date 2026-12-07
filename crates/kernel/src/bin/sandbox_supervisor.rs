//! `starlings-sandbox-supervisor`: the supervisor of the macOS process
//! sandbox. It applies the per-command Seatbelt profile to itself, runs the
//! command, enforces the process and memory limits, and stops every process
//! of the sandbox when the command ends or the kernel asks. The protocol is
//! documented on `kernel::process_sandbox::seatbelt::supervisor_main`.

#[cfg(target_os = "macos")]
fn main() {
    std::process::exit(kernel::process_sandbox::seatbelt::supervisor_main());
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("starlings-sandbox-supervisor is only supported on macOS");
    std::process::exit(125);
}
