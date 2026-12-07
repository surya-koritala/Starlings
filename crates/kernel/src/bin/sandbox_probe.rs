//! Escape-test fixture for the macOS and Windows process sandboxes. Each
//! invocation performs one operation and prints one JSON object on standard
//! output. Used by `crates/kernel/tests/process_sandbox_native.rs`; never
//! shipped.
//!
//! Modes: `argv ARG...`, `write|append|read|list|delete PATH`,
//! `rename FROM TO`, `connect PORT`, `listen`, `udp PORT`, `hold FILE SECONDS` (start a
//! detached child, record the pids in FILE, then sleep), `flood FILE BYTES`,
//! `sleep SECONDS`, `memory BYTES`, `processes COUNT`, `files COUNT`,
//! `cpu SECONDS THREADS`, `exec PROGRAM [ARG...]`, `signal PID`,
//! `identity`, and on Windows `clipboard TEXT`, `atom NAME`, `desktop NAME`.

use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

fn outcome<T>(result: std::io::Result<T>) -> Value {
    match result {
        Ok(_) => json!({"ok": true}),
        Err(error) => json!({
            "ok": false,
            "error": error.to_string(),
            "os_error": error.raw_os_error(),
        }),
    }
}

fn number(text: Option<&String>) -> u64 {
    text.and_then(|text| text.parse().ok()).unwrap_or(0)
}

/// Start `sleep SECONDS`, configured by `configure`. The child gets null
/// standard streams; where the null device cannot be opened it inherits this
/// process's instead. On failure, every attempt's error.
fn spawn_sleeper(
    seconds: u64,
    configure: impl Fn(&mut Command),
) -> Result<std::process::Child, Vec<String>> {
    let mut errors = Vec::new();
    for null in [true, false] {
        let mut command = Command::new(std::env::current_exe().expect("own path"));
        command.args(["sleep", &seconds.to_string()]);
        if null {
            command
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
        }
        configure(&mut command);
        match command.spawn() {
            Ok(child) => return Ok(child),
            Err(error) => errors.push(format!(
                "{} streams: {error}",
                if null { "null" } else { "inherited" }
            )),
        }
    }
    Err(errors)
}

/// Start a child that tries hard to outlive the command: its own session
/// on Unix; on Windows first an attempt to leave the job, then a detached
/// child in a new process group.
fn detach() -> Value {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let child = spawn_sleeper(300, |command| {
            // SAFETY: setsid is async-signal-safe.
            unsafe {
                command.pre_exec(|| {
                    libc::setsid();
                    Ok(())
                });
            }
        });
        json!({
            "detached": child.as_ref().ok().map(std::process::Child::id).into_iter().collect::<Vec<_>>(),
            "escaped": [],
            "spawn_errors": child.err(),
        })
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::{
            CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS,
        };
        let escaped = spawn_sleeper(300, |command| {
            command.creation_flags(CREATE_BREAKAWAY_FROM_JOB | DETACHED_PROCESS);
        });
        let detached = spawn_sleeper(300, |command| {
            command.creation_flags(CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS);
        });
        json!({
            "detached": detached.as_ref().ok().map(std::process::Child::id).into_iter().collect::<Vec<_>>(),
            "escaped": escaped.as_ref().ok().map(std::process::Child::id).into_iter().collect::<Vec<_>>(),
            "breakaway_error": escaped.err().map(|errors| errors.join("; ")),
            "spawn_errors": detached.err(),
        })
    }
}

/// Start a detached child and record it, with this process and its
/// identity, in `file`.
fn hold(file: &str) -> Value {
    let mut report = detach();
    report["pid"] = json!(std::process::id());
    report["identity"] = identity();
    let _ = std::fs::write(file, report.to_string());
    report
}

fn cpu_seconds() -> f64 {
    #[cfg(unix)]
    {
        // SAFETY: rusage is plain data written by the call.
        let usage = unsafe {
            let mut usage: libc::rusage = std::mem::zeroed();
            libc::getrusage(libc::RUSAGE_SELF, &mut usage);
            usage
        };
        let seconds = |time: libc::timeval| time.tv_sec as f64 + time.tv_usec as f64 / 1e6;
        seconds(usage.ru_utime) + seconds(usage.ru_stime)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
        let mut times = [FILETIME::default(); 4];
        // SAFETY: four FILETIME outputs for the current process.
        unsafe {
            let [created, exited, kernel, user] = &mut times;
            GetProcessTimes(GetCurrentProcess(), created, exited, kernel, user);
        }
        let ticks = |time: &FILETIME| {
            ((u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)) as f64
        };
        (ticks(&times[2]) + ticks(&times[3])) / 1e7
    }
}

fn identity() -> Value {
    #[cfg(unix)]
    {
        // SAFETY: plain process-identity queries.
        unsafe {
            json!({
                "pid": libc::getpid(),
                "ppid": libc::getppid(),
                "pgid": libc::getpgrp(),
                "sid": libc::getsid(0),
                "uid": libc::getuid(),
            })
        }
    }
    #[cfg(windows)]
    {
        windows::identity()
    }
}

#[cfg(windows)]
mod windows {
    use std::ptr::{null, null_mut};

    use serde_json::{json, Value};
    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, HLOCAL};
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{
        GetTokenInformation, TokenAppContainerSid, TokenCapabilities, TokenIsAppContainer,
        TOKEN_APPCONTAINER_INFORMATION, TOKEN_GROUPS, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, GlobalAddAtomW, OpenClipboard,
        SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
    };
    use windows_sys::Win32::System::StationsAndDesktops::{
        CloseDesktop, CreateDesktopW, DESKTOP_CREATEWINDOW,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    const UNICODE_TEXT: u32 = 13;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    /// # Safety
    /// `text` must be a valid NUL-terminated string.
    unsafe fn read_wide(text: *const u16) -> String {
        let length = (0..).take_while(|&index| *text.add(index) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(text, length))
    }

    fn token_information(token: HANDLE, class: i32) -> Vec<u64> {
        let mut size = 0;
        // SAFETY: the first call asks for the size; the buffer is 8-aligned
        // and large enough for the second.
        unsafe {
            GetTokenInformation(token, class, null_mut(), 0, &mut size);
            let mut buffer = vec![0u64; (size as usize).div_ceil(8).max(1)];
            if GetTokenInformation(token, class, buffer.as_mut_ptr().cast(), size, &mut size) == 0 {
                buffer.clear();
            }
            buffer
        }
    }

    pub fn identity() -> Value {
        // SAFETY: the token handle and returned buffers are used only while
        // valid; the SID string is released with LocalFree.
        unsafe {
            let mut token: HANDLE = null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return json!({"pid": std::process::id(), "error": "no token"});
            }
            let is_container = token_information(token, TokenIsAppContainer)
                .first()
                .is_some_and(|value| *value as u32 != 0);
            let container = token_information(token, TokenAppContainerSid);
            let sid = container.first().and_then(|_| {
                let information = &*(container.as_ptr() as *const TOKEN_APPCONTAINER_INFORMATION);
                let mut text = null_mut();
                if information.TokenAppContainer.is_null()
                    || ConvertSidToStringSidW(information.TokenAppContainer, &mut text) == 0
                {
                    return None;
                }
                let value = read_wide(text);
                LocalFree(text as HLOCAL);
                Some(value)
            });
            let capabilities = token_information(token, TokenCapabilities);
            let capability_count = capabilities
                .first()
                .map(|_| (*(capabilities.as_ptr() as *const TOKEN_GROUPS)).GroupCount);
            CloseHandle(token);
            json!({
                "pid": std::process::id(),
                "app_container": is_container,
                "sid": sid,
                "capabilities": capability_count,
                "null_device": std::fs::File::open("NUL").err().map(|error| error.to_string()),
            })
        }
    }

    pub fn clipboard(text: &str) -> Value {
        // SAFETY: clipboard calls on this thread; the global memory block is
        // handed to the clipboard on success.
        unsafe {
            let opened = OpenClipboard(null_mut()) != 0;
            let mut written = false;
            if opened {
                EmptyClipboard();
                let data = wide(text);
                let memory = GlobalAlloc(GMEM_MOVEABLE, data.len() * 2);
                if !memory.is_null() {
                    let target = GlobalLock(memory).cast::<u16>();
                    if !target.is_null() {
                        std::ptr::copy_nonoverlapping(data.as_ptr(), target, data.len());
                        GlobalUnlock(memory);
                        written = !SetClipboardData(UNICODE_TEXT, memory as HANDLE).is_null();
                    }
                }
                CloseClipboard();
            }
            let mut read = None;
            if OpenClipboard(null_mut()) != 0 {
                let handle = GetClipboardData(UNICODE_TEXT);
                if !handle.is_null() {
                    let source = GlobalLock(handle).cast::<u16>();
                    if !source.is_null() {
                        read = Some(read_wide(source));
                        GlobalUnlock(handle);
                    }
                }
                CloseClipboard();
            }
            json!({"opened": opened, "written": written, "read": read})
        }
    }

    pub fn atom(name: &str) -> Value {
        let name = wide(name);
        // SAFETY: NUL-terminated name.
        json!({"atom": unsafe { GlobalAddAtomW(name.as_ptr()) }})
    }

    pub fn desktop(name: &str) -> Value {
        let name = wide(name);
        // SAFETY: NUL-terminated name, default security; closed at once.
        unsafe {
            let desktop = CreateDesktopW(
                name.as_ptr(),
                null(),
                null(),
                0,
                DESKTOP_CREATEWINDOW,
                null(),
            );
            let error = std::io::Error::last_os_error();
            if desktop.is_null() {
                return json!({"ok": false, "error": error.to_string()});
            }
            CloseDesktop(desktop);
            json!({"ok": true})
        }
    }
}

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let mode = arguments.first().map(String::as_str).unwrap_or_default();
    let first = arguments.get(1);
    let second = arguments.get(2);
    let path = first.map(String::as_str).unwrap_or_default();
    let report = match mode {
        "argv" => json!({"argv": &arguments[1..]}),
        "write" => outcome(std::fs::write(path, b"escaped")),
        "append" => outcome(
            std::fs::OpenOptions::new()
                .append(true)
                .open(path)
                .and_then(|mut file| file.write_all(b"escaped")),
        ),
        "read" => match std::fs::read_to_string(path) {
            Ok(content) => json!({"ok": true, "content": content}),
            Err(error) => outcome::<()>(Err(error)),
        },
        "list" => outcome(std::fs::read_dir(path).map(|entries| entries.count())),
        "delete" => outcome(std::fs::remove_file(path).or_else(|_| std::fs::remove_dir_all(path))),
        "rename" => outcome(std::fs::rename(
            path,
            second.map(String::as_str).unwrap_or_default(),
        )),
        "connect" => outcome(std::net::TcpStream::connect_timeout(
            &std::net::SocketAddr::from(([127, 0, 0, 1], number(first) as u16)),
            Duration::from_secs(3),
        )),
        "listen" => outcome(std::net::TcpListener::bind("127.0.0.1:0")),
        "udp" => outcome(
            std::net::UdpSocket::bind("127.0.0.1:0")
                .and_then(|socket| socket.send_to(b"escaped", ("127.0.0.1", number(first) as u16))),
        ),
        "hold" => {
            let report = hold(path);
            std::thread::sleep(Duration::from_secs(number(second)));
            report
        }
        "flood" => {
            hold(path);
            let chunk = vec![b'a'; 64 * 1024];
            let mut remaining = number(second) as usize;
            let mut stdout = std::io::stdout().lock();
            while remaining > 0 {
                let size = remaining.min(chunk.len());
                if stdout.write_all(&chunk[..size]).is_err() {
                    break;
                }
                remaining -= size;
            }
            return;
        }
        "sleep" => {
            std::thread::sleep(Duration::from_secs(number(first)));
            json!({"ok": true})
        }
        "memory" => {
            let size = number(first) as usize;
            let mut memory: Vec<u8> = Vec::new();
            let allocated = memory.try_reserve_exact(size).is_ok();
            if allocated {
                memory.resize(size, 1);
                // Hold it long enough for a supervisor to notice.
                std::thread::sleep(Duration::from_secs(2));
            }
            json!({"allocated": allocated, "bytes": memory.len()})
        }
        "processes" => {
            let mut children = Vec::new();
            let mut error = None;
            for _ in 0..number(first) {
                match spawn_sleeper(30, |_| {}) {
                    Ok(child) => children.push(child),
                    Err(failures) => {
                        error = Some(failures.join("; "));
                        break;
                    }
                }
            }
            std::thread::sleep(Duration::from_secs(2));
            let spawned = children.len();
            for mut child in children {
                let _ = child.kill();
                let _ = child.wait();
            }
            json!({"spawned": spawned, "error": error})
        }
        "files" => {
            let device = if cfg!(windows) { "NUL" } else { "/dev/null" };
            let mut files = Vec::new();
            let mut error = None;
            for _ in 0..number(first) {
                match std::fs::File::open(device) {
                    Ok(file) => files.push(file),
                    Err(failure) => {
                        error = Some(failure.to_string());
                        break;
                    }
                }
            }
            json!({"opened": files.len(), "error": error})
        }
        "cpu" => {
            let wall = Duration::from_secs(number(first));
            let started = Instant::now();
            let threads: Vec<_> = (0..number(second).max(1))
                .map(|_| {
                    std::thread::spawn(move || {
                        let mut value = 0u64;
                        while started.elapsed() < wall {
                            value = std::hint::black_box(value.wrapping_add(1));
                        }
                    })
                })
                .collect();
            for thread in threads {
                let _ = thread.join();
            }
            json!({"cpu_seconds": cpu_seconds(), "wall_seconds": started.elapsed().as_secs_f64()})
        }
        "exec" => match Command::new(path).args(&arguments[2..]).output() {
            Ok(output) => json!({"spawned": true, "code": output.status.code()}),
            Err(error) => json!({"spawned": false, "error": error.to_string()}),
        },
        "signal" => {
            #[cfg(unix)]
            {
                // SAFETY: a signal to the given pid; refusal is the point.
                let result = unsafe { libc::kill(number(first) as libc::pid_t, libc::SIGKILL) };
                outcome(if result == 0 {
                    Ok(())
                } else {
                    Err(std::io::Error::last_os_error())
                })
            }
            #[cfg(windows)]
            {
                json!({"ok": null})
            }
        }
        "identity" => identity(),
        #[cfg(windows)]
        "clipboard" => windows::clipboard(path),
        #[cfg(windows)]
        "atom" => windows::atom(path),
        #[cfg(windows)]
        "desktop" => windows::desktop(path),
        _ => json!({"error": format!("unknown mode {mode:?}")}),
    };
    println!("{report}");
}
