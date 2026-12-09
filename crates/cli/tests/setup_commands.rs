//! `starlings setup`, `starlings model`, `starlings doctor` and the first
//! start, end to end against wiremock providers. The wizard's answers are a
//! script on standard input.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::{json, Value};
use wiremock::matchers::{body_partial_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const STARLINGS: &str = env!("CARGO_BIN_EXE_starlings");
/// A port nothing listens on: the local-server probes find nothing there.
const CLOSED: &str = "127.0.0.1:9";
const KEY_VARIABLES: [&str; 13] = [
    "ANTHROPIC_API_KEY",
    "OPENAI_API_KEY",
    "OPENROUTER_API_KEY",
    "GEMINI_API_KEY",
    "GROQ_API_KEY",
    "DEEPSEEK_API_KEY",
    "HUGGINGFACE_API_KEY",
    "HF_API_KEY",
    "AZURE_OPENAI_API_KEY",
    "VLLM_API_KEY",
    "LMSTUDIO_API_KEY",
    "LLAMACPP_API_KEY",
    "OPENAI_COMPATIBLE_API_KEY",
];

/// Windows resolves the data directory through the shell API, not `APPDATA`,
/// so there every run shares one database: one `starlings` at a time.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// A disposable home directory, removed on drop.
struct Home(PathBuf);

impl Home {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("starlings-setup-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(path.join("project")).unwrap();
        Self(path)
    }

    fn config(&self) -> PathBuf {
        self.0.join("config").join("config.toml")
    }

    fn credentials(&self) -> PathBuf {
        self.0.join("config").join("credentials.json")
    }

    /// `starlings ARGS` in this home with `env`, `stdin` as its input.
    async fn run(&self, args: &[&str], env: &[(&str, String)], stdin: &str) -> Output {
        let (home, config) = (self.0.clone(), self.config());
        let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
        let env: Vec<(String, String)> = env
            .iter()
            .map(|(key, value)| (key.to_string(), value.clone()))
            .collect();
        let stdin = stdin.to_string();
        let _turn = ONE_AT_A_TIME.lock().await;
        tokio::task::spawn_blocking(move || {
            let mut command = Command::new(STARLINGS);
            command
                .args(&args)
                .current_dir(home.join("project"))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            for key in [
                "HOME",
                "XDG_DATA_HOME",
                "XDG_CONFIG_HOME",
                "APPDATA",
                "LOCALAPPDATA",
                "TMPDIR",
            ] {
                command.env(key, &home);
            }
            for key in KEY_VARIABLES.iter().chain(&[
                "STARLINGS_PROVIDER",
                "STARLINGS_MODEL",
                "STARLINGS_SECURITY_MODE",
                "OPENROUTER_BASE_URL",
                "OPENAI_COMPATIBLE_BASE_URL",
                "AZURE_OPENAI_ENDPOINT",
                "HTTPS_PROXY",
                "HTTP_PROXY",
                "https_proxy",
                "http_proxy",
                "ALL_PROXY",
            ]) {
                command.env_remove(key);
            }
            command
                .env("STARLINGS_CONFIG", &config)
                .env("STARLINGS_CREDENTIAL_STORE", "file")
                .env("NO_PROXY", "127.0.0.1,localhost")
                .env("OLLAMA_HOST", CLOSED)
                .env("LMSTUDIO_BASE_URL", format!("http://{CLOSED}/v1"))
                .env("VLLM_BASE_URL", format!("http://{CLOSED}/v1"))
                .env("LLAMACPP_BASE_URL", format!("http://{CLOSED}/v1"))
                .envs(env);
            let mut child = command.spawn().expect("run starlings");
            child
                .stdin
                .take()
                .unwrap()
                .write_all(stdin.as_bytes())
                .unwrap();
            child.wait_with_output().unwrap()
        })
        .await
        .unwrap()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn text(output: &Output) -> (String, String) {
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn sse(content: &str) -> String {
    format!(
        "data: {}\n\ndata: [DONE]\n\n",
        json!({"choices": [{"index": 0, "delta": {"content": content}, "finish_reason": "stop"}]})
    )
}

/// An OpenAI-compatible server listing `models` that answers `answer`.
async fn compatible_server(models: &[&str], answer: &str) -> MockServer {
    let server = MockServer::start().await;
    let data: Vec<Value> = models
        .iter()
        .map(|id| json!({"id": id, "object": "model", "max_model_len": 32_768}))
        .collect();
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": data})))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_partial_json(json!({"stream": true})))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse(answer)),
        )
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{"index": 0, "message": {"role": "assistant", "content": answer}, "finish_reason": "stop"}],
            "usage": {"prompt_tokens": 9, "completion_tokens": 1, "total_tokens": 10}
        })))
        .mount(&server)
        .await;
    server
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[tokio::test]
async fn scripted_setup_finds_a_local_server_and_the_first_answer_follows() {
    let server = compatible_server(&["model-a", "model-b"], "391").await;
    let home = Home::new();
    let vllm = format!("{}/v1", server.uri());
    let env = [("VLLM_BASE_URL", vllm.clone())];
    // Provider: Enter (the detected server), address: Enter, key: Enter
    // (none), model: 2.
    let output = home.run(&["setup"], &env, "\n\n\n2\n").await;
    let (stdout, stderr) = text(&output);
    assert_eq!(output.status.code(), Some(0), "{stdout}\n{stderr}");
    assert!(
        stdout.contains(&format!("vLLM  (running at {vllm} (2 models))")),
        "{stdout}"
    );
    assert!(stdout.contains("vLLM lists 2 models"), "{stdout}");
    assert!(stdout.contains("ok in"), "{stdout}");
    let config = read(&home.config());
    assert!(config.contains("llm_provider = \"vllm\""), "{config}");
    assert!(config.contains("default_model = \"model-b\""), "{config}");
    assert!(
        config.contains(&format!("base_url = \"{vllm}\"")),
        "{config}"
    );
    #[cfg(unix)]
    assert_eq!(mode(&home.config()), 0o600);
    assert!(!home.credentials().exists(), "no key was given");

    // The first useful answer, with the written file and nothing else.
    let output = home.run(&["-c", "What is 17*23?"], &[], "").await;
    let (stdout, stderr) = text(&output);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert_eq!(stdout.trim(), "391", "{stderr}");

    let output = home.run(&["doctor"], &[], "").await;
    let (stdout, _) = text(&output);
    assert_eq!(output.status.code(), Some(0), "{stdout}");
    for line in [
        "ok    configuration",
        "ok    provider        vLLM (vllm), model model-b",
        "ok    reachable",
        "ok    model           model-b is listed, 32768-token context",
        "ok    data directory",
    ] {
        assert!(stdout.contains(line), "{line} missing:\n{stdout}");
    }
}

#[tokio::test]
async fn a_typed_key_is_kept_owner_only_and_never_shown() {
    const KEY: &str = "sk-ant-fixture-key-0123456789";
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("x-api-key", KEY))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{"id": "claude-haiku-5-5", "type": "model", "max_input_tokens": 1_000_000}],
            "has_more": false
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/messages"))
        .and(header("x-api-key", KEY))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "content": [{"type": "text", "text": "ready"}],
            "stop_reason": "end_turn",
            "usage": {"input_tokens": 9, "output_tokens": 1}
        })))
        .mount(&server)
        .await;
    let home = Home::new();
    let base = format!("{}/v1", server.uri());
    // Provider 1 (Anthropic), the key, model 1.
    let output = home
        .run(
            &["setup", "--base-url", &base],
            &[],
            &format!("1\n{KEY}\n1\n"),
        )
        .await;
    let (stdout, stderr) = text(&output);
    assert_eq!(output.status.code(), Some(0), "{stdout}\n{stderr}");
    assert!(stdout.contains("ok in"), "{stdout}");
    assert!(stdout.contains("The key is kept in"), "{stdout}");
    assert!(!stdout.contains(KEY) && !stderr.contains(KEY));
    let config = read(&home.config());
    assert!(config.contains("llm_provider = \"anthropic\""), "{config}");
    assert!(
        !config.contains(KEY),
        "the key is never in the configuration"
    );
    let stored: Value = serde_json::from_str(&read(&home.credentials())).unwrap();
    assert_eq!(stored["anthropic"], KEY);
    #[cfg(unix)]
    assert_eq!(mode(&home.credentials()), 0o600);

    let output = home.run(&["doctor"], &[], "").await;
    let (stdout, stderr) = text(&output);
    assert!(
        stdout.contains("ok    api key         from") && stdout.contains("(not shown)"),
        "{stdout}"
    );
    assert!(
        stdout.contains("ok    model           claude-haiku-5-5 is listed"),
        "{stdout}"
    );
    assert!(!stdout.contains(KEY) && !stderr.contains(KEY));
}

#[tokio::test]
async fn setup_runs_from_flags_and_the_environment() {
    let server = compatible_server(&["model-a"], "ready").await;
    let base = format!("{}/v1", server.uri());
    let home = Home::new();
    let output = home
        .run(
            &[
                "setup",
                "--provider",
                "openrouter",
                "--model",
                "model-a",
                "--base-url",
                &base,
                "--non-interactive",
            ],
            &[("OPENROUTER_API_KEY", "sk-or-from-env".into())],
            "",
        )
        .await;
    let (stdout, stderr) = text(&output);
    assert_eq!(output.status.code(), Some(0), "{stdout}\n{stderr}");
    assert!(stdout.contains("ok in"), "{stdout}");
    let config = read(&home.config());
    assert!(config.contains("llm_provider = \"openrouter\""), "{config}");
    // A key from the environment stays there.
    assert!(!home.credentials().exists());

    // The key on standard input is stored.
    let output = home
        .run(
            &[
                "setup",
                "--provider",
                "openai-compatible",
                "--base-url",
                &base,
                "--api-key-stdin",
                "--no-test",
                "--yes",
            ],
            &[],
            "sk-compat-from-stdin\n",
        )
        .await;
    let (stdout, stderr) = text(&output);
    assert_eq!(output.status.code(), Some(0), "{stdout}\n{stderr}");
    let config = read(&home.config());
    assert!(config.contains("default_model = \"model-a\""), "{config}");
    let stored: Value = serde_json::from_str(&read(&home.credentials())).unwrap();
    assert_eq!(stored["openai-compatible"], "sk-compat-from-stdin");

    // `starlings model` changes the model line and keeps the rest.
    let edited = format!("# my note\n{config}\n[budgets]\nmax_steps = 9\n");
    std::fs::write(home.config(), edited).unwrap();
    let output = home.run(&["model", "model-z", "--no-test"], &[], "").await;
    let (stdout, stderr) = text(&output);
    assert_eq!(output.status.code(), Some(0), "{stdout}\n{stderr}");
    assert!(stdout.contains("does not list model-z"), "{stdout}");
    let config = read(&home.config());
    assert!(config.starts_with("# my note\n"), "{config}");
    assert!(config.contains("default_model = \"model-z\""), "{config}");
    assert!(config.contains("max_steps = 9"), "{config}");
    assert!(
        config.contains("llm_provider = \"openai-compatible\""),
        "{config}"
    );
}

#[tokio::test]
async fn setup_without_answers_stops_and_writes_nothing() {
    let home = Home::new();
    let output = home.run(&["setup"], &[], "").await;
    let (_, stderr) = text(&output);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("no answer to \"Provider"), "{stderr}");
    assert!(!home.config().exists());

    // A provider that needs a key, with none anywhere.
    let output = home
        .run(
            &["setup", "--provider", "anthropic", "--non-interactive"],
            &[],
            "",
        )
        .await;
    let (_, stderr) = text(&output);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("export ANTHROPIC_API_KEY"), "{stderr}");
    assert!(!home.config().exists());
}

#[tokio::test]
async fn a_first_start_without_configuration_uses_a_key_from_the_environment() {
    let server = compatible_server(&["model-a"], "391").await;
    let home = Home::new();
    let output = home
        .run(
            &["-c", "What is 17*23?"],
            &[
                ("OPENROUTER_API_KEY", "sk-or-from-env".into()),
                ("OPENROUTER_BASE_URL", format!("{}/v1", server.uri())),
                ("STARLINGS_MODEL", "model-a".into()),
            ],
            "",
        )
        .await;
    let (stdout, stderr) = text(&output);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert_eq!(stdout.trim(), "391");
    assert!(
        stderr.contains("Using OpenRouter (model-a) from OPENROUTER_API_KEY"),
        "{stderr}"
    );
    assert!(!home.config().exists(), "nothing is written for the user");
}

#[tokio::test]
async fn doctor_without_configuration_names_setup_as_the_fix() {
    let home = Home::new();
    let output = home.run(&["doctor"], &[], "").await;
    let (stdout, _) = text(&output);
    assert_eq!(output.status.code(), Some(1), "{stdout}");
    assert!(stdout.contains("FAIL  configuration"), "{stdout}");
    assert!(stdout.contains("fix: run `starlings setup`"), "{stdout}");

    let output = home.run(&["doctor", "--json"], &[], "").await;
    let checks: Vec<Value> = serde_json::from_slice(&output.stdout).unwrap();
    assert!(checks
        .iter()
        .any(|check| check["name"] == "configuration" && check["status"] == "fail"));
    let entries: Vec<_> = std::fs::read_dir(&home.0)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(entries, ["project"], "doctor creates nothing");
}

#[tokio::test]
async fn doctor_names_the_security_mode_and_where_it_came_from() {
    let home = Home::new();
    let mode_line = |output: &Output| {
        text(output)
            .0
            .lines()
            .find(|line| line.contains("security mode"))
            .unwrap_or_default()
            .to_string()
    };
    let output = home.run(&["doctor"], &[], "").await;
    let line = mode_line(&output);
    assert!(
        line.contains("info  security mode   open (default)"),
        "{line}"
    );
    let output = home.run(&["--guarded", "doctor"], &[], "").await;
    assert!(
        mode_line(&output).contains("guarded (command-line flag)"),
        "{}",
        mode_line(&output)
    );
    let env = [("STARLINGS_SECURITY_MODE", "guarded".to_string())];
    let output = home.run(&["doctor"], &env, "").await;
    assert!(
        mode_line(&output).contains("guarded (STARLINGS_SECURITY_MODE)"),
        "{}",
        mode_line(&output)
    );
    // The flag wins over the environment.
    let output = home.run(&["doctor", "--open"], &env, "").await;
    assert!(mode_line(&output).contains("open (command-line flag)"));
    let env = [("STARLINGS_SECURITY_MODE", "loose".to_string())];
    let output = home.run(&["doctor"], &env, "").await;
    assert_eq!(output.status.code(), Some(2));
    assert!(text(&output).1.contains("invalid security mode"));
    let output = home.run(&["--open", "--guarded", "doctor"], &[], "").await;
    assert_eq!(output.status.code(), Some(2));
}
