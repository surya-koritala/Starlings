//! macOS process sandbox: one Seatbelt (SBPL) profile per command, applied
//! and policed by `starlings-sandbox-supervisor`.
//!
//! Linux analogue: an LSM policy (`security/`) plus the PID-namespace init
//! that takes every descendant down with it. The supervisor applies the
//! profile to itself with `sandbox_init`, so it and every process the
//! command creates share one sandbox instance. Only the supervisor's own
//! executable may list that instance or signal its members; a command may
//! signal itself and its own children and nothing else. The supervisor can
//! therefore find and kill every member, including one that left its
//! process group (`setsid`) and was re-parented to launchd, while no member
//! can stop the supervisor. Why Seatbelt rather than App Sandbox is recorded
//! in `docs/MACOS_PROCESS_ISOLATION.md`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// File name of the supervisor executable.
pub const SUPERVISOR_NAME: &str = "starlings-sandbox-supervisor";
/// `PATH` inside the sandbox.
pub const SANDBOX_PATH: &str = "/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin";
/// Stands for the supervisor's own executable path in a rendered profile.
/// The supervisor replaces it with the path the kernel reports for itself,
/// which is the path `process-path` is matched against, even when the
/// executable has several names (Cargo hard-links its outputs).
const SELF: &str = "\"@starlings-supervisor@\"";

/// Directories a command may read and execute from: the operating system
/// and Apple's developer tools. Nothing of any user.
const SYSTEM_ROOTS: &[&str] = &[
    "/usr",
    "/bin",
    "/sbin",
    "/System",
    "/Library/Apple",
    "/Library/Developer/CommandLineTools",
    "/Applications/Xcode.app",
    "/private/var/select",
    "/private/var/db/timezone",
    "/private/etc/ssl",
];
/// Single files the loader and common tools open. `/` is listed by the
/// dynamic loader at start-up.
const SYSTEM_FILES: &[&str] = &[
    "/",
    "/private/etc/localtime",
    "/private/var/db/xcode_select_link",
];
/// Devices a command may read and write.
const DEVICES: &[&str] = &[
    "/dev/null",
    "/dev/zero",
    "/dev/random",
    "/dev/urandom",
    "/dev/stdin",
    "/dev/stdout",
    "/dev/stderr",
];
/// Read-only `sysctl` values beyond the `hw.` and `machdep.cpu.` trees. The
/// host name and the process table (`kern.proc`, `kern.procargs2`, which
/// hold other processes' arguments and environments) are not among them.
const SYSCTLS: &[&str] = &[
    "kern.argmax",
    "kern.boottime",
    "kern.clockrate",
    "kern.hv_vmm_present",
    "kern.maxfilesperproc",
    "kern.maxproc",
    "kern.ngroups",
    "kern.osproductversion",
    "kern.osrelease",
    "kern.ostype",
    "kern.osvariant_status",
    "kern.osversion",
    "kern.secure_kernel",
    "kern.usrstack64",
    "kern.version",
    "sysctl.proc_cputype",
    "sysctl.proc_native",
    "sysctl.proc_translated",
    "vm.loadavg",
];

/// The inputs of one command's profile. Every path must be canonical.
#[derive(Debug, Clone, Copy)]
pub struct Profile<'a> {
    /// The agent workspace: readable, writable, executable.
    pub workspace: &'a Path,
    /// The command's private temporary directory (`TMPDIR`, `HOME`).
    pub temporary: &'a Path,
    /// Existing protected workspace entries; read-only.
    pub protected: &'a [PathBuf],
    /// Operator-listed read-only directories (toolchains outside `/usr`).
    pub readonly: &'a [PathBuf],
    /// The supervisor executable: never executable inside the sandbox. The
    /// running supervisor (by the path it reports for itself) is the only
    /// process allowed to list and signal the sandbox's members.
    pub supervisor: &'a Path,
    /// A loopback port (the kernel's egress proxy) the command may connect
    /// to. `None`: no network use at all.
    pub proxy_port: Option<u16>,
}

/// An SBPL string literal for `path`. Paths with control characters are
/// refused rather than escaped.
fn quoted(path: &Path) -> Result<String, String> {
    let text = path
        .to_str()
        .filter(|text| !text.chars().any(char::is_control))
        .ok_or_else(|| format!("sandbox path {} cannot be expressed", path.display()))?;
    Ok(format!(
        "\"{}\"",
        text.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

fn filters<'a>(kind: &str, paths: impl IntoIterator<Item = &'a Path>) -> Result<String, String> {
    paths
        .into_iter()
        .map(|path| Ok(format!("({kind} {})", quoted(path)?)))
        .collect::<Result<Vec<_>, String>>()
        .map(|filters| filters.join(" "))
}

impl Profile<'_> {
    /// The SBPL text: everything is denied unless listed here.
    pub fn render(&self) -> Result<String, String> {
        let roots: Vec<&Path> = SYSTEM_ROOTS
            .iter()
            .map(Path::new)
            .chain(self.readonly.iter().map(PathBuf::as_path))
            .chain([self.workspace, self.temporary])
            .collect();
        let ancestors: BTreeSet<&Path> = roots.iter().flat_map(|root| root.ancestors()).collect();
        let roots = filters("subpath", roots.iter().copied())?;
        let supervisor = quoted(self.supervisor)?;
        let devices = format!(
            "{} (subpath \"/dev/fd\")",
            filters("literal", DEVICES.iter().map(Path::new))?
        );
        let mut writable = vec![format!("(subpath {})", quoted(self.workspace)?)];
        for entry in self.protected {
            writable.push(format!("(require-not (subpath {}))", quoted(entry)?));
        }
        let writable = writable.join(" ");
        let sysctls = SYSCTLS
            .iter()
            .map(|name| format!("(sysctl-name \"{name}\")"))
            .collect::<Vec<_>>()
            .join(" ");
        let proxy = self
            .proxy_port
            .map(|port| format!("(allow network-outbound (remote ip \"localhost:{port}\"))\n"))
            .unwrap_or_default();
        Ok([
            "(version 1)".to_string(),
            "(deny default)".to_string(),
            "(allow process-fork)".to_string(),
            format!(
                "(allow process-exec* file-map-executable (require-all (require-any {roots}) (require-not (literal {supervisor})) (require-not (literal {SELF}))))"
            ),
            "(allow signal (target self) (target children))".to_string(),
            "(allow signal (require-all (target same-sandbox) (signal-number 0)))".to_string(),
            "(allow process-info* (target self))".to_string(),
            format!(
                "(allow file-read* {roots} {devices} {})",
                filters("literal", SYSTEM_FILES.iter().map(Path::new))?
            ),
            format!(
                "(allow file-read-metadata {})",
                filters("literal", ancestors)?
            ),
            format!(
                "(allow file-write* {devices} (subpath {}) (require-all {writable}))",
                quoted(self.temporary)?
            ),
            format!("(allow file-ioctl {devices})"),
            format!(
                "(allow sysctl-read (sysctl-name-prefix \"hw.\") (sysctl-name-prefix \"machdep.cpu.\") {sysctls})"
            ),
            format!(
                "(with-filter (process-path {SELF}) (allow signal process-info* (target same-sandbox)) (allow process-info-listpids))"
            ),
        ]
        .join("\n")
            + "\n"
            + &proxy)
    }
}

#[cfg(target_os = "macos")]
pub use launcher::{
    availability, execute, reconcile_orphans, self_test, spawn_service, supervisor_main,
    LaunchSpec, Service, ServiceSpec,
};

#[cfg(target_os = "macos")]
mod launcher {
    use std::collections::HashMap;
    use std::ffi::{c_char, c_int, CStr, CString, OsString};
    use std::fs::File;
    use std::io::{Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::path::{Path, PathBuf};
    use std::process::Stdio;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    use super::{Profile, SANDBOX_PATH, SUPERVISOR_NAME};
    use crate::process_sandbox::{ProcessLimits, ProcessSandboxSettings};
    use crate::sandbox::PrivateDirectory;

    /// The supervisor writes its one-line report here.
    const STATUS_FD: RawFd = 3;
    /// A service's control pipe: its standard input is the server's.
    const CONTROL_FD: RawFd = 4;
    /// How long stopping a sandbox (or the self-test) may take.
    const STOP_DEADLINE: Duration = Duration::from_secs(15);
    /// How often the supervisor checks the command, its limits and the
    /// control pipe.
    const POLL_INTERVAL: Duration = Duration::from_millis(25);
    /// The same for a long-lived service, which is not waited on.
    const SERVICE_POLL_INTERVAL: Duration = Duration::from_millis(250);
    /// `PROC_UID_ONLY` from `<sys/proc_info.h>`.
    const PROC_UID_ONLY: u32 = 4;

    extern "C" {
        fn sandbox_init(profile: *const c_char, flags: u64, errorbuf: *mut *mut c_char) -> c_int;
        fn sandbox_free_error(errorbuf: *mut c_char);
    }

    /// Everything needed to run one confined command.
    #[derive(Debug, Clone)]
    pub struct LaunchSpec<'a> {
        /// Canonical path of the supervisor, as returned by [`availability`].
        pub supervisor: &'a Path,
        /// The agent workspace.
        pub workspace: &'a Path,
        /// Directory the command starts in, relative to the workspace and
        /// already resolved inside it; `None` starts in the workspace.
        pub working_dir: Option<&'a Path>,
        /// Program to execute; resolved on the sandbox `PATH`, never by a shell.
        pub program: &'a str,
        /// Arguments passed verbatim.
        pub arguments: &'a [String],
        /// Resource bounds.
        pub limits: ProcessLimits,
        /// Extra host directories, readable and executable.
        pub readonly_paths: &'a [PathBuf],
    }

    /// Processes of this user, by pid.
    fn user_processes() -> Vec<libc::pid_t> {
        // SAFETY: a null buffer asks for the size; the second call writes at
        // most `capacity` bytes into a buffer of that size.
        unsafe {
            let uid = libc::getuid();
            let needed = libc::proc_listpids(PROC_UID_ONLY, uid, std::ptr::null_mut(), 0);
            if needed <= 0 {
                return Vec::new();
            }
            let mut pids = vec![0 as libc::pid_t; needed as usize / 4 + 64];
            let capacity = (pids.len() * std::mem::size_of::<libc::pid_t>()) as c_int;
            let written =
                libc::proc_listpids(PROC_UID_ONLY, uid, pids.as_mut_ptr().cast(), capacity);
            pids.truncate(written.max(0) as usize / std::mem::size_of::<libc::pid_t>());
            pids.retain(|pid| *pid > 0);
            pids
        }
    }

    fn bsd_info(pid: libc::pid_t) -> Option<libc::proc_bsdinfo> {
        // SAFETY: proc_bsdinfo is plain data; the call writes at most `size`.
        unsafe {
            let mut info: libc::proc_bsdinfo = std::mem::zeroed();
            let size = std::mem::size_of::<libc::proc_bsdinfo>() as c_int;
            (libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                (&mut info as *mut libc::proc_bsdinfo).cast(),
                size,
            ) == size)
                .then_some(info)
        }
    }

    fn executable_path(pid: libc::pid_t) -> Option<PathBuf> {
        let mut path = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        // SAFETY: the buffer holds PROC_PIDPATHINFO_MAXSIZE bytes.
        let length =
            unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
        path.truncate(usize::try_from(length).ok().filter(|length| *length > 0)?);
        Some(PathBuf::from(OsString::from_vec(path)))
    }

    /// Running (not zombie) processes of this sandbox instance other than
    /// the caller, found by which processes this one may signal. Only the
    /// supervisor may list processes and signal the whole instance.
    fn members() -> Vec<libc::pid_t> {
        // SAFETY: getpid has no preconditions.
        let me = unsafe { libc::getpid() };
        user_processes()
            .into_iter()
            .filter(|&pid| {
                // SAFETY: signal 0 only checks permission and existence.
                // kill(2) reports success for any zombie without a permission
                // check, so a member must also be a running process whose
                // information the profile lets this supervisor read.
                pid != me
                    && unsafe { libc::kill(pid, 0) } == 0
                    && bsd_info(pid).is_some_and(|info| info.pbi_status != libc::SZOMB)
            })
            .collect()
    }

    fn footprint(members: &[libc::pid_t]) -> u64 {
        members
            .iter()
            .map(|&pid| {
                // SAFETY: rusage_info_v4 is plain data written by the call.
                unsafe {
                    let mut usage: libc::rusage_info_v4 = std::mem::zeroed();
                    let pointer = (&mut usage as *mut libc::rusage_info_v4).cast();
                    if libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, pointer) == 0 {
                        usage.ri_phys_footprint
                    } else {
                        0
                    }
                }
            })
            .sum()
    }

    /// Kill every member until none is left, reaping `child`. When the
    /// sandbox cannot be emptied in time, says what is left.
    fn sweep(mut child: Option<&mut std::process::Child>) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(child) = child.as_mut() {
                let _ = child.try_wait();
            }
            let members = members();
            if members.is_empty() {
                return Ok(());
            }
            let mut refusals = Vec::new();
            for &pid in &members {
                // SAFETY: `pid` is a member of this sandbox instance.
                if unsafe { libc::kill(pid, libc::SIGKILL) } != 0 {
                    refusals.push(format!("{pid}: {}", std::io::Error::last_os_error()));
                }
            }
            if Instant::now() >= deadline {
                let left = members
                    .iter()
                    .map(|&pid| {
                        let info = bsd_info(pid);
                        format!(
                            "{pid} {} status {:?} parent {:?}",
                            executable_path(pid).unwrap_or_default().display(),
                            info.map(|info| info.pbi_status),
                            info.map(|info| info.pbi_ppid)
                        )
                    })
                    .collect::<Vec<_>>();
                return Err(format!(
                    "left {left:?}, kill refused {refusals:?}, supervisor {}",
                    // SAFETY: getpid has no preconditions.
                    executable_path(unsafe { libc::getpid() })
                        .unwrap_or_default()
                        .display()
                ));
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    static STOP: AtomicBool = AtomicBool::new(false);

    extern "C" fn request_stop(_: c_int) {
        STOP.store(true, Ordering::SeqCst);
    }

    /// Whether the kernel asked the supervisor to stop: `SIGTERM`, or the
    /// control pipe (`control`: standard input, or a service's descriptor 4)
    /// closed or written to. Waits at most `wait` for the pipe.
    fn stop_requested(control: RawFd, wait: Duration) -> bool {
        let mut control = libc::pollfd {
            fd: control,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd.
        let ready = unsafe { libc::poll(&mut control, 1, wait.as_millis() as c_int) };
        STOP.load(Ordering::SeqCst) || (ready > 0 && control.revents != 0)
    }

    enum Mode {
        SelfTest(PathBuf),
        Run {
            max_processes: usize,
            max_memory: u64,
            /// 0, or [`CONTROL_FD`] for a service.
            control: RawFd,
            program: Vec<OsString>,
        },
    }

    fn parse(mut arguments: impl Iterator<Item = OsString>) -> Result<(String, Mode), String> {
        let mut profile = None;
        let mut self_test = None;
        let mut max_processes = crate::process_sandbox::DEFAULT_MAX_PROCESSES as usize;
        let mut max_memory = 0;
        let mut control = 0;
        let mut program = Vec::new();
        let number = |value: OsString| {
            value
                .to_str()
                .and_then(|text| text.parse::<u64>().ok())
                .ok_or_else(|| "limits must be numbers".to_string())
        };
        while let Some(argument) = arguments.next() {
            if argument == "--" {
                program = arguments.collect();
                break;
            }
            let value = arguments
                .next()
                .ok_or_else(|| format!("{} needs a value", argument.to_string_lossy()))?;
            match argument.to_str() {
                Some("--profile") => profile = Some(value),
                Some("--self-test") => self_test = Some(PathBuf::from(value)),
                Some("--max-processes") => max_processes = number(value)? as usize,
                Some("--max-memory") => max_memory = number(value)?,
                Some("--control-fd") if value == "4" => control = CONTROL_FD,
                _ => return Err(format!("unexpected argument {argument:?}")),
            }
        }
        let profile = profile
            .ok_or("--profile is required")?
            .into_string()
            .map_err(|_| "the profile is not UTF-8".to_string())?;
        let mode = match self_test {
            Some(outside) => Mode::SelfTest(outside),
            None if program.is_empty() => return Err("no program given after --".into()),
            None => Mode::Run {
                max_processes,
                max_memory,
                control,
                program,
            },
        };
        Ok((profile, mode))
    }

    /// Apply `profile` to this process, with its own executable path in
    /// place of [`super::SELF`].
    fn apply_profile(profile: &str) -> Result<(), String> {
        // SAFETY: getpid has no preconditions.
        let own = executable_path(unsafe { libc::getpid() })
            .ok_or("the supervisor cannot read its own path")?;
        let profile = CString::new(profile.replace(super::SELF, &super::quoted(&own)?))
            .map_err(|_| "the profile contains a NUL byte".to_string())?;
        let mut error = std::ptr::null_mut();
        // SAFETY: `profile` is NUL-terminated; `error` receives a buffer
        // owned by libsandbox, released with sandbox_free_error.
        unsafe {
            if sandbox_init(profile.as_ptr(), 0, &mut error) == 0 {
                return Ok(());
            }
            if error.is_null() {
                return Err("sandbox_init failed".into());
            }
            let message = CStr::from_ptr(error).to_string_lossy().into_owned();
            sandbox_free_error(error);
            Err(message)
        }
    }

    /// Run the command, enforce the limits, and empty the sandbox when the
    /// command exits, a limit is crossed, or the kernel asks to stop.
    /// Returns the report line.
    fn supervise(
        max_processes: usize,
        max_memory: u64,
        control: RawFd,
        program: &[OsString],
    ) -> String {
        // A service keeps the standard input it was given: it is the
        // server's request stream.
        let (stdin, interval) = if control == 0 {
            (Stdio::null(), POLL_INTERVAL)
        } else {
            (Stdio::inherit(), SERVICE_POLL_INTERVAL)
        };
        let mut command = std::process::Command::new(&program[0]);
        command.args(&program[1..]).stdin(stdin);
        // SAFETY: setsid is async-signal-safe. A new session keeps the
        // command off any terminal the kernel may have.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                eprintln!(
                    "starlings-sandbox: cannot execute {}: {error}",
                    program[0].to_string_lossy()
                );
                return "exit 127".into();
            }
        };
        let outcome = loop {
            if stop_requested(control, interval) {
                break "stopped".to_string();
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    break match (status.code(), status.signal()) {
                        (Some(code), _) => format!("exit {code}"),
                        (None, Some(signal)) => format!("signal {signal}"),
                        (None, None) => "failed the command ended without a status".into(),
                    }
                }
                Ok(None) => {}
                Err(_) => break "failed the command could not be waited for".into(),
            }
            let members = members();
            if members.len() > max_processes {
                break format!("limit processes {max_processes}");
            }
            if max_memory > 0 && footprint(&members) > max_memory {
                break format!("limit memory {max_memory}");
            }
        };
        match sweep(Some(&mut child)) {
            Ok(()) => outcome,
            Err(left) => format!("failed sandbox cleanup could not be confirmed: {left}"),
        }
    }

    /// Checks run inside a fresh sandbox before the backend is used: the
    /// profile confines files and refuses network use, a command cannot signal the
    /// supervisor, and the supervisor finds and stops a command that left
    /// for launchd.
    fn inside_self_test(outside: &Path) -> String {
        if !std::fs::File::create(outside.join("escape"))
            .is_err_and(|error| error.kind() == std::io::ErrorKind::PermissionDenied)
        {
            return "failed a write outside the workspace was not refused".into();
        }
        if std::fs::write("self-test", b"ok")
            .and_then(|()| std::fs::remove_file("self-test"))
            .is_err()
        {
            return "failed the workspace is not writable".into();
        }
        // Seatbelt does not mediate creating a socket descriptor, only using
        // one: connecting and binding must be refused, not merely fail.
        let refused = |result: std::io::Result<()>| {
            result.is_err_and(|error| error.kind() == std::io::ErrorKind::PermissionDenied)
        };
        if !refused(std::net::TcpStream::connect(("127.0.0.1", 9)).map(drop))
            || !refused(std::net::UdpSocket::bind(("127.0.0.1", 0)).map(drop))
        {
            return "failed a network connection or bind was not refused".into();
        }
        let probe = std::process::Command::new("/bin/sh")
            .args(["-c", "kill -KILL $PPID; (/bin/sleep 30 &); exit 0"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if !probe.is_ok_and(|status| status.success()) {
            return "failed the probe command did not run".into();
        }
        if members().is_empty() {
            return "failed a detached command was not found".into();
        }
        match sweep(None) {
            Ok(()) => "ok".into(),
            Err(left) => format!("failed a detached command could not be stopped: {left}"),
        }
    }

    /// Entry point of `starlings-sandbox-supervisor`.
    ///
    /// `--profile SBPL [--max-processes N] [--max-memory BYTES] -- PROGRAM [ARG...]`
    /// or `--profile SBPL --self-test OUTSIDE-DIR`. Standard input is the
    /// control pipe (closing it, or `SIGTERM`, stops the sandbox); descriptor
    /// 3 receives one report line: `exit N`, `signal N`, `stopped`,
    /// `limit processes|memory N`, `ok` (self-test) or `failed REASON`.
    /// Every report except `failed` means the sandbox is empty.
    pub fn supervisor_main() -> i32 {
        // SAFETY: fcntl on a descriptor number; failure means there is none.
        if unsafe { libc::fcntl(STATUS_FD, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
            eprintln!("{SUPERVISOR_NAME}: descriptor 3 must be the status pipe");
            return 125;
        }
        // SAFETY: descriptor 3 is open (checked above) and owned from here on.
        let mut status = unsafe { File::from_raw_fd(STATUS_FD) };
        let parsed = parse(std::env::args_os().skip(1));
        let control = match &parsed {
            Ok((_, Mode::Run { control, .. })) if *control == CONTROL_FD => Some(CONTROL_FD),
            _ => None,
        };
        // Nothing but the standard streams and the status pipe may reach the
        // command; a service's control pipe stays with the supervisor.
        for descriptor in (STATUS_FD + 1..1024).filter(|descriptor| Some(*descriptor) != control) {
            // SAFETY: closing a descriptor this process does not use.
            unsafe { libc::close(descriptor) };
        }
        if let Some(descriptor) = control {
            // SAFETY: fcntl on a descriptor number; a missing one makes the
            // first poll report it and the sandbox stops.
            unsafe { libc::fcntl(descriptor, libc::F_SETFD, libc::FD_CLOEXEC) };
        }
        let report = match parsed {
            Err(error) => format!("failed {error}"),
            Ok((profile, mode)) => {
                // A hang-up (an orphaned, stopped process group gets one) or
                // an interrupt stops the sandbox like SIGTERM instead of
                // killing the supervisor and leaving its members behind.
                for signal in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
                    // SAFETY: the handler only stores to an atomic.
                    unsafe {
                        libc::signal(
                            signal,
                            request_stop as extern "C" fn(c_int) as libc::sighandler_t,
                        )
                    };
                }
                match apply_profile(&profile) {
                    Err(error) => format!("failed sandbox_init: {error}"),
                    Ok(()) => match mode {
                        Mode::SelfTest(outside) => inside_self_test(&outside),
                        Mode::Run {
                            max_processes,
                            max_memory,
                            control,
                            program,
                        } => supervise(max_processes, max_memory, control, &program),
                    },
                }
            }
        };
        let _ = writeln!(status, "{report}");
        if report.starts_with("failed") {
            125
        } else {
            0
        }
    }

    fn set_limit(resource: c_int, value: u64) -> std::io::Result<()> {
        let mut limit = libc::rlimit {
            rlim_cur: value,
            rlim_max: value,
        };
        // SAFETY: valid rlimit pointers for the duration of each call. A
        // limit is never raised above the current hard limit.
        unsafe {
            let mut current = limit;
            if libc::getrlimit(resource, &mut current) == 0 {
                limit.rlim_cur = value.min(current.rlim_max);
                limit.rlim_max = limit.rlim_cur;
            }
            if libc::setrlimit(resource, &limit) == 0 {
                Ok(())
            } else {
                Err(std::io::Error::last_os_error())
            }
        }
    }

    /// A pipe whose ends sit above the standard descriptors, close-on-exec.
    fn status_pipe() -> Result<(File, OwnedFd), String> {
        let failure = || "sandbox status pipe could not be created".to_string();
        let mut ends = [0; 2];
        // SAFETY: `ends` holds two descriptors; each is moved with
        // F_DUPFD_CLOEXEC and the original closed.
        unsafe {
            if libc::pipe(ends.as_mut_ptr()) != 0 {
                return Err(failure());
            }
            let moved = ends.map(|end| {
                let moved = libc::fcntl(end, libc::F_DUPFD_CLOEXEC, 10);
                libc::close(end);
                moved
            });
            if moved.iter().any(|end| *end < 0) {
                moved.iter().filter(|end| **end >= 0).for_each(|end| {
                    libc::close(*end);
                });
                return Err(failure());
            }
            Ok((File::from_raw_fd(moved[0]), OwnedFd::from_raw_fd(moved[1])))
        }
    }

    /// The supervisor command, before the mode arguments: fixed environment,
    /// the workspace as working directory, its own process group, the
    /// status pipe on descriptor 3 (and a service's control pipe on 4), and
    /// kernel-enforced per-process limits.
    fn supervisor_command(
        supervisor: &Path,
        profile: &str,
        workspace: &Path,
        temporary: &Path,
        limits: &ProcessLimits,
        status: RawFd,
        control: Option<RawFd>,
    ) -> std::process::Command {
        // RLIMIT_NPROC counts every process of the user, so it is only a
        // fork-bomb backstop above what is running now; the supervisor
        // enforces the sandbox's own count. A long-lived service gets none:
        // the user's own process count drifts over hours.
        let backstop = (user_processes().len() as u64)
            .saturating_add(2 * u64::from(limits.max_processes))
            .saturating_add(64);
        let max_file_bytes = limits.max_file_bytes;
        let mut command = std::process::Command::new(supervisor);
        command
            .arg("--profile")
            .arg(profile)
            .env_clear()
            .env("PATH", SANDBOX_PATH)
            .env("HOME", temporary)
            .env("TMPDIR", temporary)
            .env("LANG", "en_US.UTF-8")
            .current_dir(workspace)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        // SAFETY: the hook runs between fork and exec and only calls
        // async-signal-safe functions (dup2, getrlimit, setrlimit) on
        // captured plain integers.
        unsafe {
            command.pre_exec(move || {
                if libc::dup2(status, STATUS_FD) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if let Some(control) = control {
                    if libc::dup2(control, CONTROL_FD) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                set_limit(libc::RLIMIT_NOFILE, 1024)?;
                set_limit(libc::RLIMIT_CORE, 0)?;
                if control.is_none() {
                    set_limit(libc::RLIMIT_NPROC, backstop)?;
                }
                if let Some(bytes) = max_file_bytes {
                    set_limit(libc::RLIMIT_FSIZE, bytes)?;
                }
                Ok(())
            });
        }
        command
    }

    /// The supervisor's last line, read until it closes the status pipe or
    /// `deadline` passes.
    fn read_report(status: &mut File, deadline: Duration) -> Option<String> {
        let end = Instant::now() + deadline;
        let mut report = Vec::new();
        let mut buffer = [0u8; 512];
        loop {
            let remaining = end.saturating_duration_since(Instant::now());
            let mut descriptor = libc::pollfd {
                fd: status.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: one valid pollfd.
            if remaining.is_zero()
                || unsafe { libc::poll(&mut descriptor, 1, remaining.as_millis() as c_int) } <= 0
            {
                return None;
            }
            match status.read(&mut buffer) {
                Ok(0) => return Some(String::from_utf8_lossy(&report).trim().to_string()),
                Ok(read) if report.len() < 4096 => report.extend_from_slice(&buffer[..read]),
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return None,
            }
        }
    }

    /// Run the supervisor's self-test once (what [`availability`] caches).
    pub fn self_test(supervisor: &Path) -> Result<(), String> {
        let scratch = PrivateDirectory::create().map_err(|error| error.to_string())?;
        let root = std::fs::canonicalize(scratch.path()).map_err(|error| error.to_string())?;
        let [workspace, temporary, outside] =
            ["workspace", "tmp", "outside"].map(|name| root.join(name));
        for directory in [&workspace, &temporary, &outside] {
            std::fs::create_dir(directory).map_err(|error| error.to_string())?;
        }
        let profile = Profile {
            workspace: &workspace,
            temporary: &temporary,
            protected: &[],
            readonly: &[],
            supervisor,
            proxy_port: None,
        }
        .render()?;
        let (mut status, status_write) = status_pipe()?;
        let mut child = supervisor_command(
            supervisor,
            &profile,
            &workspace,
            &temporary,
            &ProcessLimits::default(),
            status_write.as_raw_fd(),
            None,
        )
        .arg("--self-test")
        .arg(&outside)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| error.to_string())?;
        drop(status_write);
        let report = read_report(&mut status, STOP_DEADLINE);
        if report.is_none() {
            let _ = child.kill();
        }
        let _ = child.wait();
        match report {
            Some(line) if line == "ok" && !outside.join("escape").exists() => Ok(()),
            Some(line) => Err(line),
            None => Err("the supervisor did not report".into()),
        }
    }

    /// Locate the supervisor and prove, once per path, that this host
    /// enforces the profile: an outside write and a network socket are
    /// refused, a command cannot signal the supervisor, and a command that
    /// left for launchd is found and stopped. Returns the canonical
    /// supervisor path, or why the process sandbox cannot be used. There is
    /// no unconfined fallback.
    pub fn availability(settings: &ProcessSandboxSettings) -> Result<PathBuf, String> {
        static PROBED: OnceLock<Mutex<HashMap<PathBuf, Result<(), String>>>> = OnceLock::new();
        // A configured path is used as given; only without one is the
        // supervisor searched for.
        let supervisor = match &settings.supervisor_path {
            Some(path) => crate::process_sandbox::absolute_executable(path).then(|| path.clone()),
            None => crate::process_sandbox::locate_helper(
                None,
                "STARLINGS_SANDBOX_SUPERVISOR",
                SUPERVISOR_NAME,
            ),
        }
        .and_then(|path| std::fs::canonicalize(path).ok())
        .ok_or_else(|| {
            format!("process sandbox unavailable: {SUPERVISOR_NAME} was not found; install it next to the starlings executable or set sandbox.supervisor_path. Commands are never run unconfined")
        })?;
        let mut probed = PROBED
            .get_or_init(Default::default)
            .lock()
            .map_err(|_| "process sandbox probe state unavailable".to_string())?;
        probed
            .entry(supervisor.clone())
            .or_insert_with(|| {
                self_test(&supervisor).map_err(|reason| {
                    format!("process sandbox unavailable: the Seatbelt self-test failed: {reason}")
                })
            })
            .clone()
            .map(|()| supervisor)
    }

    /// A running supervisor. Dropping it before [`Supervision::finish`]
    /// (a cancelled call) stops the sandbox and blocks until the supervisor
    /// reports it empty.
    struct Supervision {
        pid: Option<u32>,
        control: Option<tokio::process::ChildStdin>,
        status: Option<File>,
    }

    impl Supervision {
        /// The supervisor's report, once it has exited.
        fn finish(&mut self) -> Result<String, String> {
            self.control.take();
            let mut status = self
                .status
                .take()
                .ok_or("sandbox status unavailable".to_string())?;
            read_report(&mut status, STOP_DEADLINE)
                .ok_or_else(|| "the sandbox supervisor did not report".to_string())
        }

        /// Stop the sandbox and wait until the supervisor has emptied it.
        async fn stop(&mut self, child: &mut tokio::process::Child) -> Result<(), String> {
            self.control.take();
            if tokio::time::timeout(STOP_DEADLINE, child.wait())
                .await
                .is_err()
            {
                let _ = child.start_kill();
                let _ = child.wait().await;
                self.status.take();
                return Err(
                    "sandbox cleanup could not be confirmed: the supervisor did not stop".into(),
                );
            }
            match self.finish()? {
                report if report.starts_with("failed") => {
                    Err(format!("sandbox cleanup failed: {report}"))
                }
                _ => Ok(()),
            }
        }
    }

    impl Drop for Supervision {
        fn drop(&mut self) {
            let Some(mut status) = self.status.take() else {
                return;
            };
            self.control.take();
            let confirmed = read_report(&mut status, STOP_DEADLINE)
                .is_some_and(|report| !report.starts_with("failed"));
            if !confirmed {
                tracing::error!(supervisor = ?self.pid, "a cancelled sandbox could not be confirmed empty");
                if let Some(pid) = self.pid.and_then(|pid| libc::pid_t::try_from(pid).ok()) {
                    // SAFETY: signals only the supervisor this call started.
                    unsafe { libc::kill(pid, libc::SIGKILL) };
                }
            }
        }
    }

    fn outcome(report: &str) -> Result<Option<i32>, String> {
        let (kind, detail) = report.split_once(' ').unwrap_or((report, ""));
        match kind {
            "exit" => detail
                .parse()
                .map(Some)
                .map_err(|_| "the sandbox supervisor reported nonsense".to_string()),
            "signal" => Ok(None),
            "limit" => {
                let (resource, value) = detail.split_once(' ').unwrap_or((detail, "?"));
                Err(format!(
                    "the sandbox {resource} limit of {value} was exceeded; the command was stopped"
                ))
            }
            "stopped" => Err("the sandbox was stopped".into()),
            _ => Err(format!("sandbox execution failed: {detail}")),
        }
    }

    /// Run one command under a fresh Seatbelt profile and return
    /// `{stdout, stderr, exit_code, sandbox}`.
    ///
    /// The command is executed by argv (no shell) with a fixed environment,
    /// a private temporary directory, no standard input, no network, writes
    /// confined to the workspace (minus protected entries), and the limits
    /// in `spec.limits`. When it exits, times out, overflows an output cap,
    /// crosses a limit or is cancelled, every process it created is killed
    /// before this returns.
    pub async fn execute(spec: LaunchSpec<'_>) -> Result<serde_json::Value, String> {
        let workspace = std::fs::canonicalize(spec.workspace)
            .map_err(|error| format!("sandbox workspace unavailable: {error}"))?;
        let scratch = PrivateDirectory::create().map_err(|error| {
            format!("sandbox temporary directory could not be created: {error}")
        })?;
        let temporary = std::fs::canonicalize(scratch.path())
            .map_err(|error| format!("sandbox temporary directory unavailable: {error}"))?;
        let protected = crate::process_sandbox::protected_entries(&workspace);
        let readonly: Vec<PathBuf> = spec
            .readonly_paths
            .iter()
            .filter_map(|path| std::fs::canonicalize(path).ok())
            .collect();
        let profile = Profile {
            workspace: &workspace,
            temporary: &temporary,
            protected: &protected,
            readonly: &readonly,
            supervisor: spec.supervisor,
            proxy_port: None,
        }
        .render()?;
        let (status, status_write) = status_pipe()?;
        let start = spec
            .working_dir
            .map_or_else(|| workspace.clone(), |directory| workspace.join(directory));
        let mut command = supervisor_command(
            spec.supervisor,
            &profile,
            &start,
            &temporary,
            &spec.limits,
            status_write.as_raw_fd(),
            None,
        );
        command
            .arg("--max-processes")
            .arg(spec.limits.max_processes.to_string())
            .arg("--max-memory")
            .arg(spec.limits.memory_bytes.to_string())
            .arg("--")
            .arg(spec.program)
            .args(spec.arguments);
        let mut child = tokio::process::Command::from(command)
            .spawn()
            .map_err(|error| format!("failed to start process sandbox: {error}"))?;
        drop(status_write);
        let mut supervision = Supervision {
            pid: child.id(),
            control: child.stdin.take(),
            status: Some(status),
        };
        let cap = spec.limits.max_output_bytes;
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| "sandbox stdout unavailable".to_string())?;
        let mut stderr = child
            .stderr
            .take()
            .ok_or_else(|| "sandbox stderr unavailable".to_string())?;
        let run = async {
            let (out, err) = tokio::try_join!(
                crate::process_sandbox::read_capped(&mut stdout, cap, "stdout"),
                crate::process_sandbox::read_capped(&mut stderr, cap, "stderr")
            )?;
            child
                .wait()
                .await
                .map_err(|_| "sandbox execution failed".to_string())?;
            Ok::<_, String>((out, err))
        };
        let outcome_of_run = match tokio::time::timeout(spec.limits.timeout, run).await {
            Ok(outcome) => outcome,
            Err(_) => Err(format!(
                "sandbox execution timed out after {} seconds",
                spec.limits.timeout.as_secs_f64()
            )),
        };
        let (out, err) = match outcome_of_run {
            Ok(output) => output,
            Err(error) => {
                supervision.stop(&mut child).await?;
                return Err(error);
            }
        };
        let exit_code = outcome(&supervision.finish()?)?;
        drop(scratch);
        Ok(serde_json::json!({
            "stdout": crate::process_sandbox::decode(out, "stdout")?,
            "stderr": crate::process_sandbox::decode(err, "stderr")?,
            "exit_code": exit_code,
            "sandbox": {"backend": "seatbelt", "network": "none"},
        }))
    }

    /// What starts a long-lived server (an MCP server speaking over standard
    /// input and output) under its own profile. No `Debug`: `environment`
    /// may hold credentials.
    pub struct ServiceSpec<'a> {
        /// Canonical path of the supervisor, as returned by [`availability`].
        pub supervisor: &'a Path,
        /// The server's private directory: its working directory and the
        /// only place it may write (besides its temporary directory).
        pub workspace: &'a Path,
        /// Program to execute; resolved on the sandbox `PATH`, never by a shell.
        pub program: &'a str,
        /// Arguments passed verbatim.
        pub arguments: &'a [String],
        /// Memory, process, file-size and descriptor bounds; the timeout and
        /// output caps do not apply to a service.
        pub limits: ProcessLimits,
        /// Extra host paths, readable and executable.
        pub readonly_paths: &'a [PathBuf],
        /// Variables added to the fixed environment.
        pub environment: &'a [(String, String)],
        /// Port of a loopback egress proxy; the only network the server may
        /// use, through the `HTTP(S)_PROXY` variables.
        pub proxy_port: Option<u16>,
    }

    /// A running service's supervisor. Dropping it closes the control pipe:
    /// the supervisor stops the server, empties the sandbox and reports.
    pub struct Service {
        control: Option<OwnedFd>,
        status: Option<File>,
        pid: Option<u32>,
        /// The server's temporary directory, removed once it has stopped.
        scratch: Option<PrivateDirectory>,
    }

    impl Drop for Service {
        fn drop(&mut self) {
            self.control.take();
            let (Some(mut status), pid) = (self.status.take(), self.pid) else {
                return;
            };
            let scratch = self.scratch.take();
            // Not on the async runtime: the report can take a moment.
            std::thread::spawn(move || {
                let _scratch = scratch;
                let confirmed = read_report(&mut status, STOP_DEADLINE)
                    .is_some_and(|report| !report.starts_with("failed"));
                if !confirmed {
                    tracing::error!(supervisor = ?pid, "a stopped MCP server sandbox could not be confirmed empty");
                    if let Some(pid) = pid.and_then(|pid| libc::pid_t::try_from(pid).ok()) {
                        // SAFETY: signals only the supervisor this service started.
                        unsafe { libc::kill(pid, libc::SIGKILL) };
                    }
                }
            });
        }
    }

    /// Start a long-lived server under a fresh Seatbelt profile: the same
    /// confinement as [`execute`] (writes only to `spec.workspace` and a
    /// private temporary directory, no network but `spec.proxy_port`), with
    /// the supervisor's standard streams handed to the server. The caller
    /// owns the child's pipes. Dropping the [`Service`] (or the kernel
    /// exiting, which closes the control pipe) stops the server and every
    /// process it started.
    pub fn spawn_service(
        spec: ServiceSpec<'_>,
    ) -> Result<(tokio::process::Child, Service), String> {
        let workspace = std::fs::canonicalize(spec.workspace)
            .map_err(|error| format!("MCP server directory unavailable: {error}"))?;
        let scratch = PrivateDirectory::create().map_err(|error| {
            format!("sandbox temporary directory could not be created: {error}")
        })?;
        let temporary = std::fs::canonicalize(scratch.path())
            .map_err(|error| format!("sandbox temporary directory unavailable: {error}"))?;
        let readonly: Vec<PathBuf> = spec
            .readonly_paths
            .iter()
            .filter_map(|path| std::fs::canonicalize(path).ok())
            .collect();
        let profile = Profile {
            workspace: &workspace,
            temporary: &temporary,
            protected: &[],
            readonly: &readonly,
            supervisor: spec.supervisor,
            proxy_port: spec.proxy_port,
        }
        .render()?;
        let (status, status_write) = status_pipe()?;
        let (control_read, control_write) = status_pipe()?;
        let mut command = supervisor_command(
            spec.supervisor,
            &profile,
            &workspace,
            &temporary,
            &spec.limits,
            status_write.as_raw_fd(),
            Some(control_read.as_raw_fd()),
        );
        command.envs(spec.environment.iter().map(|(name, value)| (name, value)));
        if let Some(port) = spec.proxy_port {
            let proxy = format!("http://127.0.0.1:{port}");
            for name in [
                "HTTP_PROXY",
                "HTTPS_PROXY",
                "ALL_PROXY",
                "http_proxy",
                "https_proxy",
                "all_proxy",
            ] {
                command.env(name, &proxy);
            }
        }
        command
            .arg("--max-processes")
            .arg(spec.limits.max_processes.to_string())
            .arg("--max-memory")
            .arg(spec.limits.memory_bytes.to_string())
            .arg("--control-fd")
            .arg(CONTROL_FD.to_string())
            .arg("--")
            .arg(spec.program)
            .args(spec.arguments);
        let child = tokio::process::Command::from(command)
            .spawn()
            .map_err(|error| format!("failed to start process sandbox: {error}"))?;
        drop((status_write, control_read));
        let pid = child.id();
        Ok((
            child,
            Service {
                control: Some(control_write),
                status: Some(status),
                pid,
                scratch: Some(scratch),
            },
        ))
    }

    /// Stop supervisors left by a kernel that exited without stopping them
    /// (their parent is launchd). Each empties its sandbox before it exits.
    /// Returns how many were found.
    pub fn reconcile_orphans() -> usize {
        let orphans: Vec<libc::pid_t> = user_processes()
            .into_iter()
            .filter(|&pid| {
                bsd_info(pid).is_some_and(|info| info.pbi_ppid == 1)
                    && executable_path(pid)
                        .is_some_and(|path| path.file_name() == Some(SUPERVISOR_NAME.as_ref()))
            })
            .collect();
        for &pid in &orphans {
            // SAFETY: signals an orphaned supervisor of this user.
            unsafe {
                libc::kill(pid, libc::SIGCONT);
                libc::kill(pid, libc::SIGTERM);
            }
        }
        // SAFETY: signal 0 only checks existence.
        let alive = |pid: libc::pid_t| unsafe { libc::kill(pid, 0) } == 0;
        let deadline = Instant::now() + STOP_DEADLINE;
        while orphans.iter().any(|&pid| alive(pid)) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        for &pid in orphans.iter().filter(|&&pid| alive(pid)) {
            tracing::error!(pid, "an orphaned sandbox supervisor did not stop");
            // SAFETY: as above.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        orphans.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_denies_by_default_and_confines_writes_to_the_workspace() {
        let protected = [PathBuf::from("/srv/ws/.git"), PathBuf::from("/srv/ws/.env")];
        let readonly = [PathBuf::from("/opt/homebrew")];
        let text = Profile {
            workspace: Path::new("/srv/ws"),
            temporary: Path::new("/private/tmp/t"),
            protected: &protected,
            readonly: &readonly,
            supervisor: Path::new("/opt/starlings/starlings-sandbox-supervisor"),
            proxy_port: None,
        }
        .render()
        .unwrap();
        assert!(text.starts_with("(version 1)\n(deny default)\n"));
        assert!(text.contains(
            "(require-all (subpath \"/srv/ws\") (require-not (subpath \"/srv/ws/.git\")) (require-not (subpath \"/srv/ws/.env\"))))"
        ));
        assert!(text.contains("(subpath \"/private/tmp/t\")"));
        assert!(text.contains("(subpath \"/opt/homebrew\")"));
        assert!(text.contains(
            "(require-not (literal \"/opt/starlings/starlings-sandbox-supervisor\")) (require-not (literal \"@starlings-supervisor@\"))"
        ));
        assert!(text.contains(
            "(with-filter (process-path \"@starlings-supervisor@\") (allow signal process-info* (target same-sandbox))"
        ));
        assert!(text.contains("(allow file-read-metadata"));
        assert!(text.contains("(literal \"/srv\")"));
        // No network, sockets of special domains, host processes, host name,
        // or Mach services.
        for absent in [
            "network",
            "system-socket",
            "mach-lookup",
            "kern.hostname",
            "kern.proc\"",
            "ipc-posix",
            "(allow default)",
        ] {
            assert!(!text.contains(absent), "{absent} in {text}");
        }
        // Writes outside the workspace and temporary directory: devices only.
        let writes = text
            .lines()
            .find(|line| line.starts_with("(allow file-write*"))
            .unwrap();
        assert!(!writes.contains("/opt/homebrew"));
        assert!(!writes.contains("\"/usr\""));
    }

    #[test]
    fn a_service_with_a_proxy_may_reach_only_that_loopback_port() {
        let text = Profile {
            workspace: Path::new("/srv/mcp/docs"),
            temporary: Path::new("/t"),
            protected: &[],
            readonly: &[],
            supervisor: Path::new("/s"),
            proxy_port: Some(49152),
        }
        .render()
        .unwrap();
        let network: Vec<&str> = text
            .lines()
            .filter(|line| line.contains("network"))
            .collect();
        assert_eq!(
            network,
            ["(allow network-outbound (remote ip \"localhost:49152\"))"]
        );
        assert!(!text.contains("network-bind") && !text.contains("network-inbound"));
    }

    #[test]
    fn profile_without_protected_entries_and_hostile_paths() {
        let text = Profile {
            workspace: Path::new("/srv/we \"ird\\ws"),
            temporary: Path::new("/t"),
            protected: &[],
            readonly: &[],
            supervisor: Path::new("/s"),
            proxy_port: None,
        }
        .render()
        .unwrap();
        assert!(text.contains("(require-all (subpath \"/srv/we \\\"ird\\\\ws\")))"));
        assert!(Profile {
            workspace: Path::new("/srv/ws\n(allow default)"),
            temporary: Path::new("/t"),
            protected: &[],
            readonly: &[],
            supervisor: Path::new("/s"),
            proxy_port: None,
        }
        .render()
        .is_err());
    }
}
