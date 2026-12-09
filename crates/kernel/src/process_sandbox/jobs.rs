//! Background commands of one sandbox: `run_command { background: true }`,
//! `process_list`, `process_wait`, `process_input` and `process_kill`.
//!
//! Linux analogue: a shell's job table over process groups. Each job is one
//! confined launch in its own process group (and, under bubblewrap, its own
//! PID namespace); stopping it signals the whole group, so nothing the
//! command started outlives it. The table belongs to the sandbox: destroying
//! the sandbox stops every job, and a job that runs longer than its lifetime
//! is stopped too. Only the end of each output stream is kept. A job
//! started with an open standard input (or a pseudo-terminal) takes input
//! from `process_input`.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

/// Most background commands one sandbox runs at once, unless the table is
/// given another limit ([`ProcessTable::set_limit`]).
pub const MAX_BACKGROUND_PROCESSES: usize = 4;
/// A background command still running after this long is stopped.
pub const MAX_BACKGROUND_LIFETIME: Duration = Duration::from_secs(30 * 60);
/// The most recent bytes kept of each output stream of a job.
pub const BACKGROUND_OUTPUT_BYTES: usize = 64 * 1024;
/// Bytes of each stream a plain listing shows; one job's listing shows all.
const LISTED_TAIL_BYTES: usize = 2 * 1024;
/// Finished jobs kept for listing; older ones are forgotten.
const MAX_FINISHED_KEPT: usize = 16;

#[derive(Debug, Default)]
struct JobState {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    /// Bytes each stream ever produced, and how many of them a reader of
    /// new output (`process_wait`) has been given.
    produced: [u64; 2],
    delivered: [u64; 2],
    /// `exited`, `killed`, `timed_out` or `failed`; `None` while running.
    ended: Option<&'static str>,
    exit_code: Option<i32>,
    ended_at: Option<chrono::DateTime<chrono::Utc>>,
}

struct Job {
    id: String,
    command: String,
    args: Vec<String>,
    cwd: Option<String>,
    started_at: chrono::DateTime<chrono::Utc>,
    state: Arc<Mutex<JobState>>,
    stop: CancellationToken,
    input: JobInput,
    terminal: bool,
}

/// The open standard input of a job (a pipe or the pseudo-terminal), `None`
/// once it is closed.
type JobInput = Arc<tokio::sync::Mutex<Option<Box<dyn tokio::io::AsyncWrite + Send + Unpin>>>>;

/// A started child for [`ProcessTable::start`]. The child leads its own
/// process group.
pub struct JobStart<'a> {
    /// The child, with piped output unless `terminal` is set.
    pub child: tokio::process::Child,
    /// The master side of the job's pseudo-terminal, when it has one.
    pub terminal: Option<std::fs::File>,
    /// Keep standard input open for `process_input`.
    pub keep_stdin: bool,
    /// Bytes written to standard input first.
    pub input: Option<Vec<u8>>,
    /// Program, for listings.
    pub command: &'a str,
    /// Arguments, for listings.
    pub args: &'a [String],
    /// Working directory, for listings.
    pub cwd: Option<&'a str>,
    /// The job is stopped when it runs longer than this.
    pub lifetime: Duration,
}

impl Job {
    fn running(&self) -> bool {
        self.state
            .lock()
            .map(|state| state.ended.is_none())
            .unwrap_or(false)
    }

    fn describe(&self, tail: usize) -> serde_json::Value {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let end = |bytes: &[u8]| {
            let start = bytes.len().saturating_sub(tail);
            String::from_utf8_lossy(&bytes[start..]).into_owned()
        };
        serde_json::json!({
            "process_id": self.id,
            "command": self.command,
            "args": self.args,
            "cwd": self.cwd,
            "status": state.ended.unwrap_or("running"),
            "exit_code": state.exit_code,
            "started_at": self.started_at.to_rfc3339(),
            "ended_at": state.ended_at.map(|time| time.to_rfc3339()),
            "stdout": end(&state.stdout),
            "stderr": end(&state.stderr),
            "output_truncated": state.stdout.len() > tail || state.stderr.len() > tail,
        })
    }

    /// Like [`describe`](Self::describe), but `stdout` and `stderr` hold only
    /// the output produced since the last call; `output_dropped` says some
    /// of it was no longer kept.
    fn describe_new(&self) -> serde_json::Value {
        let mut description = self.describe(0);
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let state = &mut *state;
        let mut dropped = false;
        for (index, (name, buffer)) in [("stdout", &state.stdout), ("stderr", &state.stderr)]
            .into_iter()
            .enumerate()
        {
            let pending = state.produced[index].saturating_sub(state.delivered[index]);
            let kept = usize::try_from(pending)
                .unwrap_or(usize::MAX)
                .min(buffer.len());
            dropped |= pending > kept as u64;
            state.delivered[index] = state.produced[index];
            description[name] = String::from_utf8_lossy(&buffer[buffer.len() - kept..])
                .into_owned()
                .into();
        }
        description["output_dropped"] = dropped.into();
        if let Some(object) = description.as_object_mut() {
            object.remove("output_truncated");
        }
        description["terminal"] = self.terminal.into();
        description
    }
}

/// The background jobs of one sandbox.
pub struct ProcessTable {
    next: AtomicU64,
    limit: std::sync::atomic::AtomicUsize,
    jobs: Mutex<Vec<Job>>,
    /// Told when a job ends by itself.
    exit_notifier: Mutex<Option<crate::run_backend::ExitNotifier>>,
}

/// Answers to the terminal queries a program may wait on before it draws:
/// cursor position and device attributes.
fn terminal_replies(output: &[u8]) -> Vec<u8> {
    let mut replies = Vec::new();
    let has = |query: &[u8]| output.windows(query.len()).any(|window| window == query);
    if has(b"\x1b[6n") {
        replies.extend_from_slice(b"\x1b[1;1R");
    }
    if has(b"\x1b[c") || has(b"\x1b[0c") {
        replies.extend_from_slice(b"\x1b[?1;2c");
    }
    replies
}

impl Default for ProcessTable {
    fn default() -> Self {
        Self {
            next: AtomicU64::new(0),
            limit: std::sync::atomic::AtomicUsize::new(MAX_BACKGROUND_PROCESSES),
            jobs: Mutex::new(Vec::new()),
            exit_notifier: Mutex::new(None),
        }
    }
}

fn append_tail(buffer: &mut Vec<u8>, bytes: &[u8]) {
    buffer.extend_from_slice(bytes);
    if buffer.len() > BACKGROUND_OUTPUT_BYTES {
        let excess = buffer.len() - BACKGROUND_OUTPUT_BYTES;
        buffer.drain(..excess);
    }
}

/// Stop a job's whole process group.
fn kill_group(child: &mut tokio::process::Child) {
    #[cfg(unix)]
    if let Some(group) = child.id().and_then(|id| libc::pid_t::try_from(id).ok()) {
        // SAFETY: signals only the process group the job was started in.
        unsafe { libc::killpg(group, libc::SIGKILL) };
    }
    let _ = child.start_kill();
}

impl ProcessTable {
    fn jobs(&self) -> std::sync::MutexGuard<'_, Vec<Job>> {
        self.jobs.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// Set the most jobs that run at once; 0 removes the limit.
    pub fn set_limit(&self, limit: usize) {
        let limit = if limit == 0 { usize::MAX } else { limit };
        self.limit.store(limit, Ordering::Relaxed);
    }

    /// Have `notify` told, with one line, when a job ends by itself.
    pub fn set_exit_notifier(&self, notify: crate::run_backend::ExitNotifier) {
        *self
            .exit_notifier
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(notify);
    }

    /// The most jobs that run at once.
    pub fn limit(&self) -> usize {
        self.limit.load(Ordering::Relaxed)
    }

    /// Whether one more job may start.
    pub fn has_room(&self) -> bool {
        self.jobs().iter().filter(|job| job.running()).count() < self.limit()
    }

    /// Take over a started child, which leads its own process group, as a
    /// job: collect the end of its output, record how it ends, and stop it
    /// after `lifetime`. Returns the job's id (`p1`, `p2`, ...).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn adopt(
        &self,
        child: tokio::process::Child,
        command: &str,
        args: &[String],
        cwd: Option<&str>,
        lifetime: Duration,
    ) -> Result<String, String> {
        self.start(JobStart {
            child,
            terminal: None,
            keep_stdin: false,
            input: None,
            command,
            args,
            cwd,
            lifetime,
        })
    }

    /// [`adopt`](Self::adopt) with the job's terminal options: a
    /// pseudo-terminal, an open standard input, and bytes to write first.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn start(&self, job: JobStart<'_>) -> Result<String, String> {
        let JobStart {
            mut child,
            terminal,
            keep_stdin,
            input: first_input,
            command,
            args,
            cwd,
            lifetime,
        } = job;
        let mut jobs = self.jobs();
        let limit = self.limit();
        if jobs.iter().filter(|job| job.running()).count() >= limit {
            kill_group(&mut child);
            return Err(format!(
                "at most {limit} background commands run at once; stop one with process_kill"
            ));
        }
        let finished: Vec<usize> = jobs
            .iter()
            .enumerate()
            .filter(|(_, job)| !job.running())
            .map(|(index, _)| index)
            .collect();
        for index in finished
            .iter()
            .take(finished.len().saturating_sub(MAX_FINISHED_KEPT - 1))
            .rev()
        {
            jobs.remove(*index);
        }

        let id = format!("p{}", self.next.fetch_add(1, Ordering::Relaxed) + 1);
        let state = Arc::new(Mutex::new(JobState::default()));
        let stop = CancellationToken::new();
        let notifier = self
            .exit_notifier
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        let announced = (id.clone(), command.to_string());
        type Stream = Box<dyn tokio::io::AsyncRead + Send + Unpin>;
        type Sink = Box<dyn tokio::io::AsyncWrite + Send + Unpin>;
        let has_terminal = terminal.is_some();
        // A pseudo-terminal carries input and both output streams.
        let (terminal_out, terminal_in) = match terminal {
            Some(master) => (
                master
                    .try_clone()
                    .ok()
                    .map(|read| Box::new(tokio::fs::File::from_std(read)) as Stream),
                Some(Box::new(tokio::fs::File::from_std(master)) as Sink),
            ),
            None => (None, None),
        };
        let writer = terminal_in.or_else(|| child.stdin.take().map(|pipe| Box::new(pipe) as Sink));
        let input: JobInput = Arc::new(tokio::sync::Mutex::new(
            writer.filter(|_| keep_stdin || first_input.is_some()),
        ));
        if let Some(bytes) = first_input {
            let input = Arc::clone(&input);
            tokio::spawn(async move {
                let mut input = input.lock().await;
                if let Some(writer) = input.as_mut() {
                    let _ = writer.write_all(&bytes).await;
                    let _ = writer.flush().await;
                }
                if !keep_stdin {
                    *input = None;
                }
            });
        }
        let streams: [(Option<Stream>, bool); 2] = [
            (
                terminal_out
                    .or_else(|| child.stdout.take().map(|stream| Box::new(stream) as Stream)),
                true,
            ),
            (
                child.stderr.take().map(|stream| Box::new(stream) as Stream),
                false,
            ),
        ];
        let readers: Vec<_> = streams
            .into_iter()
            .filter_map(|(stream, stdout)| stream.map(|stream| (stream, stdout)))
            .map(|(mut stream, stdout)| {
                let state = Arc::clone(&state);
                let stdin = has_terminal.then(|| Arc::clone(&input));
                tokio::spawn(async move {
                    let mut chunk = [0_u8; 8192];
                    while let Ok(read) = stream.read(&mut chunk).await {
                        if read == 0 {
                            break;
                        }
                        let replies = terminal_replies(&chunk[..read]);
                        if !replies.is_empty() {
                            use tokio::io::AsyncWriteExt;
                            if let Some(stdin) = &stdin {
                                if let Some(pipe) = stdin.lock().await.as_mut() {
                                    let _ = pipe.write_all(&replies).await;
                                }
                            }
                        }
                        let mut state = state.lock().unwrap_or_else(|error| error.into_inner());
                        state.produced[usize::from(!stdout)] += read as u64;
                        let buffer = if stdout {
                            &mut state.stdout
                        } else {
                            &mut state.stderr
                        };
                        append_tail(buffer, &chunk[..read]);
                    }
                })
            })
            .collect();
        let watched = Arc::clone(&state);
        let stopped = stop.clone();
        let closing = Arc::clone(&input);
        tokio::spawn(async move {
            let (ended, exit_code) = tokio::select! {
                status = child.wait() => match status {
                    Ok(status) => ("exited", status.code()),
                    Err(_) => ("failed", None),
                },
                () = stopped.cancelled() => ("killed", None),
                () = tokio::time::sleep(lifetime) => ("timed_out", None),
            };
            if ended != "exited" {
                kill_group(&mut child);
                let _ = child.wait().await;
            }
            *closing.lock().await = None;
            // The output is complete once the group is gone.
            for reader in readers {
                let _ = tokio::time::timeout(Duration::from_secs(2), reader).await;
            }
            {
                let mut state = watched.lock().unwrap_or_else(|error| error.into_inner());
                state.ended = Some(ended);
                state.exit_code = exit_code;
                state.ended_at = Some(chrono::Utc::now());
            }
            closing.lock().await.take();
            if let (Some(notify), "exited" | "timed_out") = (notifier, ended) {
                let (id, command) = announced;
                notify(format!(
                    "[background command {id} ({command}) {}; process_list {{\"process_id\": \"{id}\"}} shows its output]",
                    match exit_code {
                        Some(code) => format!("ended with exit code {code}"),
                        None if ended == "timed_out" => "was stopped at its time limit".into(),
                        None => "ended".into(),
                    }
                ));
            }
        });
        jobs.push(Job {
            id: id.clone(),
            command: command.to_string(),
            args: args.to_vec(),
            cwd: cwd.map(str::to_string),
            started_at: chrono::Utc::now(),
            state,
            stop,
            input,
            terminal: has_terminal,
        });
        Ok(id)
    }

    /// One job with only the output it produced since the last call.
    pub fn poll(&self, id: &str) -> Result<serde_json::Value, String> {
        self.jobs()
            .iter()
            .find(|job| job.id == id)
            .map(Job::describe_new)
            .ok_or_else(|| format!("no background process '{id}'"))
    }

    /// Wait until job `id` has ended (or, with `until_output`, has new
    /// output) or `timeout` has passed, then report it like
    /// [`poll`](Self::poll); `waited` is `ended`, `output` or `timeout`.
    pub async fn wait(
        &self,
        id: &str,
        timeout: Duration,
        until_output: bool,
    ) -> Result<serde_json::Value, String> {
        let state = self
            .jobs()
            .iter()
            .find(|job| job.id == id)
            .map(|job| Arc::clone(&job.state))
            .ok_or_else(|| format!("no background process '{id}'"))?;
        let deadline = tokio::time::Instant::now() + timeout;
        let waited = loop {
            {
                let state = state.lock().unwrap_or_else(|error| error.into_inner());
                if state.ended.is_some() {
                    break "ended";
                }
                if until_output && state.produced != state.delivered {
                    break "output";
                }
            }
            if tokio::time::Instant::now() >= deadline {
                break "timeout";
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        let mut description = self.poll(id)?;
        description["waited"] = waited.into();
        Ok(description)
    }

    /// Write `data` to the standard input of job `id`, then close it when
    /// `close` is set.
    pub async fn write(
        &self,
        id: &str,
        data: &[u8],
        close: bool,
    ) -> Result<serde_json::Value, String> {
        let (input, running) = self
            .jobs()
            .iter()
            .find(|job| job.id == id)
            .map(|job| (Arc::clone(&job.input), job.running()))
            .ok_or_else(|| format!("no background process '{id}'"))?;
        if !running {
            return Err(format!("background process '{id}' has ended"));
        }
        let mut input = input.lock().await;
        let Some(writer) = input.as_mut() else {
            return Err(format!(
                "background process '{id}' has no open standard input; start it with stdin: true"
            ));
        };
        let written = tokio::time::timeout(Duration::from_secs(10), async {
            writer.write_all(data).await?;
            writer.flush().await
        })
        .await;
        match written {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                *input = None;
                return Err(format!(
                    "background process '{id}' closed its standard input: {error}"
                ));
            }
            Err(_) => {
                return Err(format!(
                    "background process '{id}' is not reading its standard input"
                ))
            }
        }
        if close {
            *input = None;
        }
        Ok(serde_json::json!({
            "process_id": id,
            "written_bytes": data.len(),
            "stdin": if close { "closed" } else { "open" },
        }))
    }

    /// `{processes: [...]}`, oldest first, each with the end of its output;
    /// one job (`id`) with all the output kept.
    pub fn list(&self, id: Option<&str>) -> Result<serde_json::Value, String> {
        let jobs = self.jobs();
        match id {
            Some(id) => jobs
                .iter()
                .find(|job| job.id == id)
                .map(
                    |job| serde_json::json!({"processes": [job.describe(BACKGROUND_OUTPUT_BYTES)]}),
                )
                .ok_or_else(|| format!("no background process '{id}'")),
            None => Ok(serde_json::json!({
                "processes": jobs.iter().map(|job| job.describe(LISTED_TAIL_BYTES)).collect::<Vec<_>>(),
            })),
        }
    }

    /// Stop job `id` and its whole process group, and wait (up to five
    /// seconds) until it is recorded as ended.
    pub async fn kill(&self, id: &str) -> Result<serde_json::Value, String> {
        let (stop, state) = {
            let jobs = self.jobs();
            let job = jobs
                .iter()
                .find(|job| job.id == id)
                .ok_or_else(|| format!("no background process '{id}'"))?;
            (job.stop.clone(), Arc::clone(&job.state))
        };
        stop.cancel();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let ended = state
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .ended;
            if let Some(ended) = ended {
                return Ok(serde_json::json!({"process_id": id, "status": ended}));
            }
            if tokio::time::Instant::now() >= deadline {
                return Ok(serde_json::json!({"process_id": id, "status": "stopping"}));
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Stop every job (the sandbox is being destroyed).
    pub fn stop_all(&self) {
        for job in self.jobs().iter() {
            job.stop.cancel();
        }
    }
}

impl Drop for ProcessTable {
    fn drop(&mut self) {
        self.stop_all();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn shell(script: &str) -> tokio::process::Child {
        tokio::process::Command::new("sh")
            .args(["-c", script])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .unwrap()
    }

    async fn ended(table: &ProcessTable, id: &str) -> serde_json::Value {
        for _ in 0..250 {
            let listed = table.list(Some(id)).unwrap()["processes"][0].clone();
            if listed["status"] != "running" {
                return listed;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("job {id} did not end");
    }

    #[tokio::test]
    async fn a_job_with_open_input_is_written_to_and_announced_when_it_ends() {
        let table = ProcessTable::default();
        let (sent, mut notes) = tokio::sync::mpsc::unbounded_channel();
        table.set_exit_notifier(Arc::new(move |line| {
            let _ = sent.send(line);
        }));
        // Asks the terminal for the cursor position, then for a line.
        let child = tokio::process::Command::new("sh")
            .args([
                "-c",
                "printf '\\033[6n'; IFS= read -r reply; IFS= read -r name; echo \"hello $name\"; exit 7",
            ])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let id = table
            .start(JobStart {
                child,
                terminal: None,
                keep_stdin: true,
                input: None,
                command: "ask",
                args: &[],
                cwd: None,
                lifetime: MAX_BACKGROUND_LIFETIME,
            })
            .unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        // Without a terminal nothing answers the cursor query: the first
        // line ends that read and the next line is the answer.
        table.write(&id, b"\nworld\n", false).await.unwrap();
        let done = ended(&table, &id).await;
        assert_eq!(done["exit_code"], 7);
        assert!(done["stdout"].as_str().unwrap().ends_with("hello world\n"));
        let note = tokio::time::timeout(Duration::from_secs(5), notes.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(
            note.contains("ask") && note.contains("exit code 7"),
            "{note}"
        );
        assert!(
            table.write(&id, b"x", false).await.is_err(),
            "input closed at the end"
        );

        let closed = table
            .adopt(
                shell("sleep 30"),
                "sleep",
                &[],
                None,
                MAX_BACKGROUND_LIFETIME,
            )
            .unwrap();
        let error = table.write(&closed, b"x", false).await.unwrap_err();
        assert!(error.contains("stdin: true"), "{error}");
        table.kill(&closed).await.unwrap();
        assert!(notes.try_recv().is_err(), "a killed job is not announced");
        assert_eq!(terminal_replies(b"abc"), b"");
    }

    #[tokio::test]
    async fn jobs_are_listed_with_their_output_and_how_they_ended() {
        let table = ProcessTable::default();
        let quick = table
            .adopt(
                shell("echo out; echo err >&2; exit 3"),
                "sh",
                &["-c".into(), "...".into()],
                Some("sub"),
                MAX_BACKGROUND_LIFETIME,
            )
            .unwrap();
        let done = ended(&table, &quick).await;
        assert_eq!(done["status"], "exited");
        assert_eq!(done["exit_code"], 3);
        assert_eq!(done["stdout"], "out\n");
        assert_eq!(done["stderr"], "err\n");
        assert_eq!(done["cwd"], "sub");
        assert!(done["ended_at"].is_string());

        let slow = table
            .adopt(
                shell("echo started; sleep 30"),
                "sh",
                &[],
                None,
                MAX_BACKGROUND_LIFETIME,
            )
            .unwrap();
        assert_ne!(slow, quick);
        tokio::time::sleep(Duration::from_millis(200)).await;
        let listed = table.list(None).unwrap();
        let processes = listed["processes"].as_array().unwrap();
        assert_eq!(processes.len(), 2);
        assert_eq!(processes[1]["status"], "running");
        assert_eq!(processes[1]["stdout"], "started\n");
        let stopped = table.kill(&slow).await.unwrap();
        assert_eq!(stopped["status"], "killed");
        assert!(table
            .kill("p99")
            .await
            .unwrap_err()
            .contains("no background process"));
        assert!(table.list(Some("p99")).is_err());
    }

    #[tokio::test]
    async fn a_job_past_its_lifetime_is_stopped_with_its_children() {
        let table = ProcessTable::default();
        let marker = format!("4242.{}", std::process::id());
        let id = table
            .adopt(
                shell(&format!("sleep {marker} & sleep {marker}")),
                "sh",
                &[],
                None,
                Duration::from_millis(300),
            )
            .unwrap();
        assert_eq!(ended(&table, &id).await["status"], "timed_out");
        tokio::time::sleep(Duration::from_millis(200)).await;
        let survivors = std::process::Command::new("pgrep")
            .args(["-f", &format!("sleep {marker}")])
            .output()
            .map(|output| output.stdout.is_empty())
            .unwrap_or(true);
        assert!(survivors, "a child of the job outlived it");
    }

    #[tokio::test]
    async fn at_most_four_run_at_once_and_destroying_the_table_stops_them() {
        let table = ProcessTable::default();
        let mut ids = Vec::new();
        for _ in 0..MAX_BACKGROUND_PROCESSES {
            assert!(table.has_room());
            ids.push(
                table
                    .adopt(
                        shell("sleep 30"),
                        "sleep",
                        &[],
                        None,
                        MAX_BACKGROUND_LIFETIME,
                    )
                    .unwrap(),
            );
        }
        assert!(!table.has_room());
        let refused = table
            .adopt(
                shell("sleep 30"),
                "sleep",
                &[],
                None,
                MAX_BACKGROUND_LIFETIME,
            )
            .unwrap_err();
        assert!(refused.contains("at most 4"), "{refused}");
        table.kill(&ids[0]).await.unwrap();
        assert!(table.has_room());
        let states: Vec<Arc<Mutex<JobState>>> = table
            .jobs()
            .iter()
            .map(|job| Arc::clone(&job.state))
            .collect();
        drop(table);
        for _ in 0..250 {
            if states
                .iter()
                .all(|state| state.lock().unwrap().ended.is_some())
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(states
            .iter()
            .all(|state| state.lock().unwrap().ended == Some("killed")));
    }

    fn piped(script: &str) -> tokio::process::Child {
        tokio::process::Command::new("sh")
            .args(["-c", script])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .unwrap()
    }

    fn start<'a>(
        child: tokio::process::Child,
        keep_stdin: bool,
        input: Option<&[u8]>,
    ) -> JobStart<'a> {
        JobStart {
            child,
            terminal: None,
            keep_stdin,
            input: input.map(<[u8]>::to_vec),
            command: "sh",
            args: &[],
            cwd: None,
            lifetime: MAX_BACKGROUND_LIFETIME,
        }
    }

    #[tokio::test]
    async fn a_job_takes_input_and_reports_new_output_once() {
        let table = ProcessTable::default();
        let id = table
            .start(start(
                piped("while read line; do echo \"got $line\"; done; echo closed"),
                true,
                Some(b"first\n"),
            ))
            .unwrap();
        let mut seen = String::new();
        for _ in 0..100 {
            seen.push_str(table.poll(&id).unwrap()["stdout"].as_str().unwrap());
            if seen.contains("got first") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(seen, "got first\n");
        // Nothing new: the earlier output is not repeated.
        let waited = table
            .wait(&id, Duration::from_millis(100), false)
            .await
            .unwrap();
        assert_eq!(waited["waited"], "timeout");
        assert_eq!(waited["stdout"], "");
        assert_eq!(waited["status"], "running");
        // With until_output a wait ends at the first new output.
        table.write(&id, b"mid\n", false).await.unwrap();
        let waited = table
            .wait(&id, Duration::from_secs(10), true)
            .await
            .unwrap();
        assert_eq!(waited["waited"], "output");
        assert_eq!(waited["status"], "running");
        assert!(waited["stdout"].as_str().unwrap().starts_with("got mid"));

        let written = table.write(&id, b"second\n", true).await.unwrap();
        assert_eq!(written["written_bytes"], 7);
        assert_eq!(written["stdin"], "closed");
        let done = table
            .wait(&id, Duration::from_secs(10), false)
            .await
            .unwrap();
        assert_eq!(done["waited"], "ended");
        assert_eq!(done["status"], "exited");
        assert_eq!(done["exit_code"], 0);
        assert_eq!(done["stdout"], "got second\nclosed\n");
        assert_eq!(done["output_dropped"], false);
        // The full listing still has everything.
        assert_eq!(
            table.list(Some(&id)).unwrap()["processes"][0]["stdout"],
            "got first\ngot mid\ngot second\nclosed\n"
        );
        assert!(table
            .write(&id, b"x", false)
            .await
            .unwrap_err()
            .contains("has ended"));
        assert!(table.wait("p99", Duration::ZERO, false).await.is_err());
    }

    #[tokio::test]
    async fn a_job_without_open_input_refuses_writes_and_the_limit_can_change() {
        let table = ProcessTable::default();
        let id = table.start(start(piped("sleep 30"), false, None)).unwrap();
        let refused = table.write(&id, b"x", false).await.unwrap_err();
        assert!(refused.contains("stdin: true"), "{refused}");
        table.set_limit(1);
        assert!(!table.has_room());
        let full = table
            .start(start(piped("sleep 30"), false, None))
            .unwrap_err();
        assert!(full.contains("at most 1"), "{full}");
        table.set_limit(0);
        assert!(table.has_room());
        table.kill(&id).await.unwrap();
    }

    #[tokio::test]
    async fn a_job_on_a_pseudo_terminal_sees_a_terminal() {
        let (master, slave) = crate::process_sandbox::terminal::open_pty().unwrap();
        let stdio = || std::process::Stdio::from(slave.try_clone().unwrap());
        let mut command = tokio::process::Command::new("sh");
        command
            .args([
                "-c",
                "test -t 0 && test -t 1 && echo tty; read line; echo \"got $line\"",
            ])
            .stdin(stdio())
            .stdout(stdio())
            .stderr(stdio())
            .process_group(0)
            .kill_on_drop(true);
        let child = command.spawn().unwrap();
        drop(command);
        drop(slave);
        let table = ProcessTable::default();
        let id = table
            .start(JobStart {
                terminal: Some(std::fs::File::from(master)),
                ..start(child, true, None)
            })
            .unwrap();
        table.write(&id, b"hello\n", false).await.unwrap();
        let done = table
            .wait(&id, Duration::from_secs(10), false)
            .await
            .unwrap();
        assert_eq!(done["status"], "exited", "{done}");
        assert_eq!(done["terminal"], true);
        let output = done["stdout"].as_str().unwrap();
        assert!(
            output.contains("tty") && output.contains("got hello"),
            "{output}"
        );
    }

    #[test]
    fn only_the_end_of_the_output_is_kept() {
        let mut buffer = Vec::new();
        append_tail(&mut buffer, &vec![b'a'; BACKGROUND_OUTPUT_BYTES]);
        append_tail(&mut buffer, b"end");
        assert_eq!(buffer.len(), BACKGROUND_OUTPUT_BYTES);
        assert!(buffer.ends_with(b"aend"));
    }
}
