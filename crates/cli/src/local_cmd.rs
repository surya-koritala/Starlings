//! `starlings local`: model files on this machine. Check the hardware,
//! download a GGUF file from a model hub, list and remove files, and serve
//! one with a local OpenAI-compatible server (`llama-server` by default)
//! that the `llamacpp` provider then uses.

use std::path::{Path, PathBuf};
use std::time::Duration;

use kernel::config::provider_ext::LocalModelSettings;
use kernel::config::Config;
use starlings_i18n::t;
use tokio::io::AsyncWriteExt;

pub const USAGE: &str = "\
Usage:
  starlings local hardware [--json]     Memory, processors and graphics memory, and the
                                        largest model file that fits
  starlings local list [--json]         Downloaded model files
  starlings local download REPO [FILE]  Download a GGUF file of a hub repository (the
                                        Q4_K_M file when FILE is not given)
  starlings local remove NAME           Delete a downloaded file
  starlings local run NAME [--port N] [--detach]
                                        Serve a file with the local server, then use it with
                                        `starlings setup --provider llamacpp`

Files are kept in [local_models] dir (default <data_dir>/models); the hub, the server
command, its port and context size are settings of the same table.";

/// What this machine has.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Hardware {
    pub processors: usize,
    pub memory_bytes: Option<u64>,
    /// Dedicated graphics memory, when a tool reports it.
    pub gpu: Vec<Gpu>,
    /// Graphics and main memory are one pool (Apple silicon).
    pub unified_memory: bool,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Gpu {
    pub name: String,
    pub memory_bytes: u64,
}

/// Total memory from `/proc/meminfo` text.
pub fn parse_meminfo(text: &str) -> Option<u64> {
    let line = text.lines().find(|line| line.starts_with("MemTotal:"))?;
    let kilobytes: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kilobytes * 1024)
}

/// Graphics cards from `nvidia-smi --query-gpu=name,memory.total
/// --format=csv,noheader,nounits` output.
pub fn parse_nvidia_smi(text: &str) -> Vec<Gpu> {
    text.lines()
        .filter_map(|line| {
            let (name, megabytes) = line.rsplit_once(',')?;
            Some(Gpu {
                name: name.trim().to_string(),
                memory_bytes: megabytes.trim().parse::<u64>().ok()? * 1024 * 1024,
            })
        })
        .collect()
}

fn command_output(program: &str, args: &[&str]) -> Option<String> {
    let output = std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Look at this machine.
pub fn hardware() -> Hardware {
    let memory_bytes = if cfg!(target_os = "linux") {
        std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|text| parse_meminfo(&text))
    } else if cfg!(target_os = "macos") {
        command_output("sysctl", &["-n", "hw.memsize"]).and_then(|text| text.trim().parse().ok())
    } else {
        None
    };
    Hardware {
        processors: std::thread::available_parallelism().map_or(1, usize::from),
        memory_bytes,
        gpu: command_output(
            "nvidia-smi",
            &[
                "--query-gpu=name,memory.total",
                "--format=csv,noheader,nounits",
            ],
        )
        .map(|text| parse_nvidia_smi(&text))
        .unwrap_or_default(),
        unified_memory: cfg!(all(target_os = "macos", target_arch = "aarch64")),
    }
}

impl Hardware {
    /// The largest model file that leaves room for its context and the
    /// rest of the system: 80% of dedicated graphics memory when there is
    /// some, else 60% of main memory.
    pub fn largest_model_bytes(&self) -> Option<u64> {
        let gpu: u64 = self.gpu.iter().map(|gpu| gpu.memory_bytes).sum();
        if gpu > 0 {
            return Some(gpu / 10 * 8);
        }
        self.memory_bytes.map(|memory| memory / 10 * 6)
    }
}

fn gigabytes(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1_073_741_824.0)
}

/// Where model files are kept.
pub fn models_dir(config: &Config) -> PathBuf {
    config
        .local_models
        .dir
        .clone()
        .unwrap_or_else(|| config.data_dir.join("models"))
}

/// Downloaded files: name (relative to the directory) and size.
pub fn list(dir: &Path) -> Vec<(String, u64)> {
    let mut found = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(current) = pending.pop() {
        for entry in std::fs::read_dir(&current).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else if path
                .extension()
                .is_some_and(|extension| extension == "gguf")
            {
                let name = path.strip_prefix(dir).unwrap_or(&path);
                found.push((
                    name.to_string_lossy().replace('\\', "/"),
                    entry.metadata().map_or(0, |metadata| metadata.len()),
                ));
            }
        }
    }
    found.sort();
    found
}

/// The file of `files` to download: `wanted` when given (it must be
/// listed), else the `Q4_K_M` GGUF, else the only GGUF.
pub fn choose_file(files: &[String], wanted: Option<&str>) -> Result<String, String> {
    let gguf: Vec<&String> = files
        .iter()
        .filter(|file| file.ends_with(".gguf"))
        .collect();
    if let Some(wanted) = wanted {
        return files
            .iter()
            .find(|file| file.as_str() == wanted)
            .cloned()
            .ok_or_else(|| t!("the repository has no file '{file}'", file = wanted));
    }
    if let Some(file) = gguf
        .iter()
        .find(|file| file.to_ascii_lowercase().contains("q4_k_m"))
    {
        return Ok(file.to_string());
    }
    match gguf.as_slice() {
        [] => Err(t!("the repository has no GGUF file").into()),
        [only] => Ok(only.to_string()),
        many => Err(format!(
            "{}\n  {}",
            t!("the repository has several GGUF files; name one:"),
            many.iter()
                .map(|file| file.as_str())
                .collect::<Vec<_>>()
                .join("\n  ")
        )),
    }
}

fn valid_repository(repository: &str) -> bool {
    let mut parts = repository.split('/');
    let ok = |part: Option<&str>| {
        part.is_some_and(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        })
    };
    ok(parts.next()) && ok(parts.next()) && parts.next().is_none()
}

/// Download `file` (or the default choice) of `repository` into `dir`.
/// Returns the path written and its size.
pub async fn download(
    settings: &LocalModelSettings,
    dir: &Path,
    repository: &str,
    file: Option<&str>,
    progress: &mut (dyn FnMut(u64, Option<u64>) + Send),
) -> Result<(PathBuf, u64), String> {
    if !valid_repository(repository) {
        return Err(t!(
            "'{repository}' is not a repository name (OWNER/NAME)",
            repository = repository
        ));
    }
    let hub = settings.hub_url.trim_end_matches('/');
    let token = ["HF_TOKEN", "HUGGINGFACE_API_KEY", "HF_API_KEY"]
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()));
    let client = reqwest::Client::new();
    let get = |url: String| {
        let request = client.get(url);
        match &token {
            Some(token) => request.bearer_auth(token),
            None => request,
        }
    };
    let listing = get(format!("{hub}/api/models/{repository}"))
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|error| {
            t!(
                "cannot reach the model hub: {error}",
                error = error.without_url()
            )
        })?;
    if !listing.status().is_success() {
        return Err(t!(
            "the model hub answered HTTP {status} for {name}",
            status = listing.status(),
            name = repository
        ));
    }
    let listing: serde_json::Value = listing.json().await.map_err(|error| error.to_string())?;
    let files: Vec<String> = listing["siblings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|file| file["rfilename"].as_str().map(str::to_string))
        .collect();
    let file = choose_file(&files, file)?;
    if file.split('/').any(|part| part == ".." || part.is_empty()) || file.starts_with('/') {
        return Err(t!(
            "'{file}' is not a file name this command accepts",
            file = file
        ));
    }
    let target = dir.join(repository.replace('/', "__")).join(&file);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let mut response = get(format!("{hub}/{repository}/resolve/main/{file}"))
        .send()
        .await
        .map_err(|error| {
            t!(
                "cannot download {file}: {error}",
                file = file,
                error = error.without_url()
            )
        })?;
    if !response.status().is_success() {
        return Err(t!(
            "the model hub answered HTTP {status} for {name}",
            status = response.status(),
            name = file
        ));
    }
    let total = response.content_length();
    let partial = target.with_extension("gguf.part");
    let mut out = tokio::fs::File::create(&partial).await.map_err(|error| {
        t!(
            "cannot write {path}: {error}",
            path = partial.display(),
            error = error
        )
    })?;
    let mut written = 0u64;
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                out.write_all(&chunk).await.map_err(|error| {
                    t!(
                        "cannot write {path}: {error}",
                        path = partial.display(),
                        error = error
                    )
                })?;
                written += chunk.len() as u64;
                progress(written, total);
            }
            Ok(None) => break,
            Err(error) => {
                let _ = std::fs::remove_file(&partial);
                return Err(t!(
                    "the download stopped: {error}",
                    error = error.without_url()
                ));
            }
        }
    }
    out.flush().await.map_err(|error| error.to_string())?;
    drop(out);
    if total.is_some_and(|total| total != written) {
        let _ = std::fs::remove_file(&partial);
        return Err(t!("the download ended early").into());
    }
    std::fs::rename(&partial, &target).map_err(|error| error.to_string())?;
    Ok((target, written))
}

/// The command that serves `model` on `port`.
pub fn server_command(settings: &LocalModelSettings, model: &Path, port: u16) -> Vec<String> {
    let mut command = settings.server_command.clone();
    command.extend([
        "-m".to_string(),
        model.display().to_string(),
        "--port".to_string(),
        port.to_string(),
    ]);
    if settings.context_size > 0 {
        command.extend(["-c".to_string(), settings.context_size.to_string()]);
    }
    command
}

fn resolve(dir: &Path, name: &str) -> Result<PathBuf, String> {
    let files = list(dir);
    let matches: Vec<&(String, u64)> = files
        .iter()
        .filter(|(file, _)| {
            file == name || file.ends_with(&format!("/{name}")) || file.contains(name)
        })
        .collect();
    match matches.as_slice() {
        [(file, _)] => Ok(dir.join(file)),
        [] => Err(t!(
            "no downloaded file matches '{name}' (starlings local list)",
            name = name
        )),
        _ => Err(t!(
            "'{name}' matches several files; give more of the name",
            name = name
        )),
    }
}

fn fail(message: impl std::fmt::Display) -> i32 {
    eprintln!("starlings local: {message}");
    1
}

/// `starlings local ...`. Returns the exit status.
pub async fn run(args: &[String]) -> i32 {
    let config = match Config::try_load() {
        Ok(config) => config,
        Err(error) => return fail(error),
    };
    let dir = models_dir(&config);
    let json = args.iter().any(|argument| argument == "--json");
    if json {
        starlings_i18n::use_english();
    }
    let words: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .filter(|argument| *argument != "--json")
        .collect();
    match words.as_slice() {
        ["hardware"] => {
            let found = hardware();
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&found).unwrap_or_default()
                );
                return 0;
            }
            println!("processors  {}", found.processors);
            println!(
                "memory      {}{}",
                found.memory_bytes.map_or(t!("unknown").into(), gigabytes),
                if found.unified_memory {
                    format!(" ({})", t!("shared with graphics"))
                } else {
                    String::new()
                }
            );
            for gpu in &found.gpu {
                println!("graphics    {} ({})", gpu.name, gigabytes(gpu.memory_bytes));
            }
            match found.largest_model_bytes() {
                Some(bytes) => println!(
                    "{}",
                    t!(
                        "A model file up to about {size} fits with room for its context.",
                        size = gigabytes(bytes)
                    )
                ),
                None => println!("{}", t!("The memory of this machine could not be read.")),
            }
            0
        }
        ["list"] => {
            let files = list(&dir);
            if json {
                let value: Vec<_> = files
                    .iter()
                    .map(|(name, bytes)| serde_json::json!({"name": name, "bytes": bytes}))
                    .collect();
                println!(
                    "{}",
                    serde_json::to_string_pretty(&value).unwrap_or_default()
                );
            } else if files.is_empty() {
                println!("{}", t!("No model files in {path}.", path = dir.display()));
            } else {
                for (name, bytes) in files {
                    println!("{:>9}  {name}", gigabytes(bytes));
                }
            }
            0
        }
        ["download", repository, rest @ ..] if rest.len() <= 1 => {
            let mut last = std::time::Instant::now();
            let mut progress = |written: u64, total: Option<u64>| {
                if last.elapsed() >= Duration::from_secs(2) {
                    last = std::time::Instant::now();
                    match total {
                        Some(total) => {
                            eprintln!(
                                "  {}",
                                t!(
                                    "{done} of {total}",
                                    done = gigabytes(written),
                                    total = gigabytes(total)
                                )
                            )
                        }
                        None => eprintln!("  {}", gigabytes(written)),
                    }
                }
            };
            match download(
                &config.local_models,
                &dir,
                repository,
                rest.first().copied(),
                &mut progress,
            )
            .await
            {
                Ok((path, bytes)) => {
                    println!(
                        "{}",
                        t!(
                            "Downloaded {path} ({size}).",
                            path = path.display(),
                            size = gigabytes(bytes)
                        )
                    );
                    if hardware()
                        .largest_model_bytes()
                        .is_some_and(|largest| bytes > largest)
                    {
                        println!(
                            "{}",
                            t!("This file is larger than what fits comfortably in this machine's memory.")
                        );
                    }
                    0
                }
                Err(error) => fail(error),
            }
        }
        ["remove", name] => match resolve(&dir, name) {
            Ok(path) => match std::fs::remove_file(&path) {
                Ok(()) => {
                    println!("{}", t!("Removed {path}.", path = path.display()));
                    0
                }
                Err(error) => fail(error),
            },
            Err(error) => fail(error),
        },
        ["run", name, options @ ..] => {
            let mut port = config.local_models.port;
            let mut detach = false;
            let mut index = 0;
            while index < options.len() {
                match options[index] {
                    "--detach" => detach = true,
                    "--port" => {
                        index += 1;
                        match options.get(index).and_then(|value| value.parse().ok()) {
                            Some(value) => port = value,
                            None => return fail(t!("--port needs a number")),
                        }
                    }
                    other => {
                        return fail(format!(
                            "{}\n\n{USAGE}",
                            t!("unknown option '{option}'", option = other)
                        ))
                    }
                }
                index += 1;
            }
            let model = match resolve(&dir, name) {
                Ok(model) => model,
                Err(error) => return fail(error),
            };
            let command = server_command(&config.local_models, &model, port);
            let Some((program, arguments)) = command.split_first() else {
                return fail(t!("[local_models] server_command is empty"));
            };
            eprintln!(
                "{}\n{}",
                t!(
                    "Serving {model} on http://127.0.0.1:{port}/v1",
                    model = model.display(),
                    port = port
                ),
                t!(
                    "Use it with: starlings setup --provider llamacpp --base-url http://127.0.0.1:{port}/v1",
                    port = port
                )
            );
            let mut child = std::process::Command::new(program);
            child.args(arguments);
            if detach {
                child
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null());
            }
            match child.spawn() {
                Ok(child) if detach => {
                    println!(
                        "{}",
                        t!(
                            "Started {program} (process {id}).",
                            program = program,
                            id = child.id()
                        )
                    );
                    0
                }
                Ok(mut child) => child.wait().map_or(1, |status| status.code().unwrap_or(1)),
                Err(error) => fail(t!(
                    "cannot start {program}: {error}. Install llama.cpp's server, or set [local_models] server_command",
                    program = program,
                    error = error
                )),
            }
        }
        [] | ["-h" | "--help" | "help"] => {
            println!("{USAGE}");
            0
        }
        _ => {
            eprintln!("starlings local: {}\n\n{USAGE}", t!("unknown arguments"));
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn hardware_text_is_parsed_and_sizes_a_model() {
        assert_eq!(
            parse_meminfo("MemTotal:       32658044 kB\nMemFree: 1 kB\n"),
            Some(32_658_044 * 1024)
        );
        let gpu = parse_nvidia_smi("NVIDIA RTX 4080 SUPER, 16376\nTesla T4, 15360\n");
        assert_eq!(gpu.len(), 2);
        assert_eq!(gpu[0].name, "NVIDIA RTX 4080 SUPER");
        let with_gpu = Hardware {
            processors: 8,
            memory_bytes: Some(64 << 30),
            gpu: vec![Gpu {
                name: "card".into(),
                memory_bytes: 10 << 30,
            }],
            unified_memory: false,
        };
        assert_eq!(with_gpu.largest_model_bytes(), Some((10u64 << 30) / 10 * 8));
        let without = Hardware {
            gpu: Vec::new(),
            ..with_gpu
        };
        assert_eq!(without.largest_model_bytes(), Some((64u64 << 30) / 10 * 6));
        assert!(hardware().processors >= 1);
    }

    #[test]
    fn the_default_file_is_the_q4_k_m_one() {
        let files: Vec<String> = ["README.md", "m.Q8_0.gguf", "m.Q4_K_M.gguf"]
            .map(String::from)
            .to_vec();
        assert_eq!(choose_file(&files, None).unwrap(), "m.Q4_K_M.gguf");
        assert_eq!(
            choose_file(&files, Some("m.Q8_0.gguf")).unwrap(),
            "m.Q8_0.gguf"
        );
        assert!(choose_file(&files, Some("other.gguf")).is_err());
        let several: Vec<String> = ["a.gguf", "b.gguf"].map(String::from).to_vec();
        assert!(choose_file(&several, None).unwrap_err().contains("several"));
        assert!(choose_file(&["x.bin".to_string()], None).is_err());
        assert!(valid_repository("org/model-1.5"));
        assert!(!valid_repository("../etc"));
        assert!(!valid_repository("org/model/extra"));
    }

    #[tokio::test]
    async fn a_download_lands_under_the_repository_and_is_listed_and_served() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/models/org/tiny"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "siblings": [{"rfilename": "README.md"}, {"rfilename": "tiny.Q4_K_M.gguf"}]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/org/tiny/resolve/main/tiny.Q4_K_M.gguf"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![7u8; 2048]))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let settings = LocalModelSettings {
            hub_url: server.uri(),
            context_size: 8192,
            ..LocalModelSettings::default()
        };
        let mut seen = 0;
        let (file, bytes) = download(
            &settings,
            dir.path(),
            "org/tiny",
            None,
            &mut |written, _| seen = written,
        )
        .await
        .unwrap();
        assert_eq!(bytes, 2048);
        assert_eq!(seen, 2048);
        assert!(file.ends_with("org__tiny/tiny.Q4_K_M.gguf"));
        assert_eq!(
            list(dir.path()),
            vec![("org__tiny/tiny.Q4_K_M.gguf".to_string(), 2048)]
        );
        assert_eq!(resolve(dir.path(), "tiny").unwrap(), file);
        assert!(resolve(dir.path(), "absent").is_err());
        let command = server_command(&settings, &file, 8088);
        assert_eq!(command[0], "llama-server");
        assert_eq!(&command[3..], ["--port", "8088", "-c", "8192"]);
        assert!(
            download(&settings, dir.path(), "../x", None, &mut |_, _| {})
                .await
                .is_err()
        );
    }
}
