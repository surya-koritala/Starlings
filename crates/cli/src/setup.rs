//! `starlings setup` and `starlings model`: choose a provider, give its key,
//! pick a model from the provider's own list, make one test call and write
//! the configuration. Every answer can also come from a flag or the
//! environment, so the same steps run without a terminal.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use kernel::config::Config;
use kernel::connector::{LlmRequestOptions, ModelInfo, StandardMessage};
use starlings_i18n::t;

use crate::credentials::{self, KeyLocation};
use crate::providers::{
    key_variable, known_provider, provider_from_config, KnownProvider, KNOWN_PROVIDERS,
};

/// How long a server on this machine has to answer the setup probe.
const PROBE_TIMEOUT: Duration = Duration::from_millis(700);
/// How long the provider has to list its models.
const LISTING_TIMEOUT: Duration = Duration::from_secs(20);
/// Models shown in the menu; any other one can be typed by name.
const MENU_MODELS: usize = 40;

/// What the command line asked for.
#[derive(Debug, Clone, Default)]
pub struct SetupOptions {
    /// `--provider`, else `STARLINGS_PROVIDER`.
    pub provider: Option<String>,
    /// `--model`, else `STARLINGS_MODEL`.
    pub model: Option<String>,
    /// `--base-url`: the server address.
    pub base_url: Option<String>,
    /// `--api-key-stdin`: the key is the first line of standard input.
    pub api_key_stdin: bool,
    /// `--non-interactive` (or `--yes`): never ask; flags, the environment
    /// and what is detected decide.
    pub non_interactive: bool,
    /// `--no-test` skips the test call.
    pub skip_test: bool,
    /// The configuration file to write.
    pub config_path: PathBuf,
    /// `starlings model`: the current provider and its key are kept unless
    /// another provider is asked for.
    pub model_only: bool,
}

/// Questions and answers: a terminal, or a script on standard input.
pub struct Prompter<'a> {
    input: &'a mut dyn BufRead,
    out: &'a mut dyn Write,
    terminal: bool,
}

impl<'a> Prompter<'a> {
    /// `terminal`: the input is a terminal, so a key is read without echo.
    pub fn new(input: &'a mut dyn BufRead, out: &'a mut dyn Write, terminal: bool) -> Self {
        Self {
            input,
            out,
            terminal,
        }
    }

    pub fn say(&mut self, text: impl std::fmt::Display) {
        let _ = writeln!(self.out, "{text}");
    }

    pub fn line(&mut self, question: &str) -> Result<String, String> {
        let _ = write!(self.out, "{question}");
        let _ = self.out.flush();
        let mut line = String::new();
        let read = self
            .input
            .read_line(&mut line)
            .map_err(|error| t!("cannot read the answer: {error}", error = error))?;
        if !self.terminal {
            let _ = writeln!(self.out);
        }
        if read == 0 {
            return Err(t!(
                "no answer to \"{question}\" (end of input); pass the value as a flag (starlings setup --help)",
                question = question.trim().trim_end_matches(':')
            ));
        }
        Ok(line.trim().to_string())
    }

    pub fn ask(&mut self, question: &str, default: &str) -> Result<String, String> {
        let prompt = if default.is_empty() {
            format!("{question}: ")
        } else {
            format!("{question} [{default}]: ")
        };
        let answer = self.line(&prompt)?;
        Ok(if answer.is_empty() {
            default.to_string()
        } else {
            answer
        })
    }

    pub fn confirm(&mut self, question: &str, default: bool) -> Result<bool, String> {
        let hint = if default { "[Y/n]" } else { "[y/N]" };
        loop {
            match self
                .line(&format!("{question} {hint} "))?
                .to_lowercase()
                .as_str()
            {
                "" => return Ok(default),
                "y" | "yes" => return Ok(true),
                "n" | "no" => return Ok(false),
                _ => self.say(t!("Answer y or n.")),
            }
        }
    }

    /// One of `count` numbered entries (shown from 1); returns its index.
    fn choose(&mut self, question: &str, count: usize, default: usize) -> Result<usize, String> {
        loop {
            let answer = self.ask(question, &(default + 1).to_string())?;
            match answer.parse::<usize>() {
                Ok(number) if (1..=count).contains(&number) => return Ok(number - 1),
                _ => self.say(t!("Enter a number from 1 to {count}.", count = count)),
            }
        }
    }

    pub fn secret(&mut self, question: &str) -> Result<String, String> {
        if !self.terminal {
            return self.line(&format!("{question}: "));
        }
        set_echo(false);
        let answer = self.line(&format!(
            "{} ",
            t!("{question} (input hidden):", question = question)
        ));
        set_echo(true);
        self.say("");
        answer
    }
}

#[cfg(unix)]
fn set_echo(on: bool) {
    // SAFETY: termios is plain data; failures leave the terminal unchanged.
    unsafe {
        let mut term: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(0, &mut term) == 0 {
            if on {
                term.c_lflag |= libc::ECHO;
            } else {
                term.c_lflag &= !libc::ECHO;
            }
            libc::tcsetattr(0, libc::TCSANOW, &term);
        }
    }
}

#[cfg(not(unix))]
fn set_echo(_on: bool) {}

/// A model server answering on this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalServer {
    pub provider: &'static str,
    pub url: String,
    pub models: Vec<String>,
}

/// The address `known`'s local server is probed at: its environment
/// variable (Ollama's `OLLAMA_HOST`, `<NAME>_BASE_URL`), else its default.
fn local_address(known: &KnownProvider) -> Option<String> {
    let variable = match known.id {
        "local" => "OLLAMA_HOST",
        "lmstudio" => "LMSTUDIO_BASE_URL",
        "vllm" => "VLLM_BASE_URL",
        "llamacpp" => "LLAMACPP_BASE_URL",
        _ => return known.local_url.map(str::to_string),
    };
    match std::env::var(variable)
        .ok()
        .filter(|value| !value.is_empty())
    {
        Some(value) if value.contains("://") => Some(value),
        Some(host) => Some(format!("http://{host}")),
        None => known.local_url.map(str::to_string),
    }
}

/// The model ids `config`'s provider lists, within `timeout`.
async fn listed_models(config: &Config, timeout: Duration) -> Result<Vec<ModelInfo>, String> {
    let adapter = provider_from_config(config).ok_or_else(|| {
        t!(
            "provider '{provider}' could not be set up",
            provider = config.llm_provider
        )
    })?;
    match tokio::time::timeout(timeout, adapter.list_models()).await {
        // An adapter adds the configured model to its list; none is
        // configured yet.
        Ok(Ok(models)) => Ok(models
            .into_iter()
            .filter(|model| !model.id.is_empty())
            .collect()),
        Ok(Err(error)) => Err(error.to_string()),
        Err(_) => Err(t!(
            "no answer within {seconds} s",
            seconds = timeout.as_secs()
        )),
    }
}

/// Ollama, LM Studio, vLLM and llama.cpp servers answering on this machine.
pub async fn detect_local_servers() -> Vec<LocalServer> {
    let probes = KNOWN_PROVIDERS
        .iter()
        .filter_map(|known| Some((known, local_address(known)?)))
        .map(|(known, url)| {
            tokio::spawn(async move {
                let config = Config {
                    llm_provider: known.id.to_string(),
                    provider: kernel::config::ProviderSettings {
                        base_url: Some(url.clone()),
                        ..Default::default()
                    },
                    ..Config::default()
                };
                let models = listed_models(&config, PROBE_TIMEOUT).await.ok()?;
                Some(LocalServer {
                    provider: known.id,
                    url,
                    models: models.into_iter().map(|model| model.id).collect(),
                })
            })
        })
        .collect::<Vec<_>>();
    let mut found = Vec::new();
    for probe in probes {
        if let Ok(Some(server)) = probe.await {
            found.push(server);
        }
    }
    found
}

/// Make one short call to `config`'s provider and model. Returns how long
/// it took and the start of the reply.
pub async fn test_call(config: &Config) -> Result<(Duration, String), String> {
    let adapter = provider_from_config(config).ok_or_else(|| {
        t!(
            "provider '{provider}' could not be set up",
            provider = config.llm_provider
        )
    })?;
    let started = Instant::now();
    let session = adapter
        .create_session()
        .await
        .map_err(|error| error.to_string())?;
    let options = LlmRequestOptions {
        max_output_tokens: Some(64),
        timeout: Some(Duration::from_secs(60)),
        ..LlmRequestOptions::default()
    };
    let response = session
        .send_with_options(
            vec![StandardMessage::user("Reply with the single word: ready")],
            &[],
            options,
        )
        .await
        .map_err(|error| error.to_string())?;
    Ok((
        started.elapsed(),
        response.content.trim().chars().take(80).collect(),
    ))
}

/// What setup decided.
#[derive(Debug, Clone)]
pub struct SetupOutcome {
    pub config_path: PathBuf,
    pub provider: String,
    pub model: String,
    /// Where a new key was stored, if one was given.
    pub stored_key: Option<KeyLocation>,
    /// How long the test call took, if one was made and answered.
    pub tested: Option<Duration>,
}

/// The fix for a failed listing or test call, from its error text.
fn fix_for(error: &str, known: &KnownProvider) -> String {
    let lower = error.to_lowercase();
    if lower.contains("401") || lower.contains("403") || lower.contains("unauthorized") {
        t!(
            "the provider refused the key: run `starlings setup --provider {provider}` and enter a valid one",
            provider = known.id
        )
    } else if lower.contains("404") || lower.contains("not_found") || lower.contains("model") {
        t!("the model may not exist for this key: run `starlings model` and pick one from the list")
            .into()
    } else if known.key_optional {
        t!("start the server (or check its address), then run `starlings setup` again").into()
    } else {
        t!("check the network connection and the provider's status, then run `starlings doctor`")
            .into()
    }
}

/// The configuration file text with the provider lines set: comments and
/// every other setting are kept. A new file gets a short header.
pub fn configuration_text(
    existing: Option<&str>,
    provider: &str,
    model: &str,
    base_url: Option<&str>,
) -> Result<String, String> {
    let mut document: toml_edit::DocumentMut = existing
        .unwrap_or(
            "# Starlings configuration (docs/QUICKSTART.md). `starlings setup` and\n\
             # `starlings model` change the provider and model lines; every other\n\
             # setting is yours to edit.\n",
        )
        .parse()
        .map_err(|error| {
            t!(
                "the configuration is not valid TOML: {error}",
                error = error
            )
        })?;
    // `api_key_env` names the previous provider's variable.
    if document.get("llm_provider").and_then(|item| item.as_str()) != Some(provider) {
        if let Some(table) = document
            .get_mut("provider")
            .and_then(|item| item.as_table_like_mut())
        {
            table.remove("api_key_env");
        }
    }
    document["llm_provider"] = toml_edit::value(provider);
    document["default_model"] = toml_edit::value(model);
    if !document.contains_key("data_dir") {
        document["data_dir"] =
            toml_edit::value(Config::default().data_dir.to_string_lossy().into_owned());
    }
    document["setup_complete"] = toml_edit::value(true);
    if !document.contains_key("api_keys") {
        document["api_keys"] = toml_edit::table();
    }
    match base_url {
        Some(url) => {
            if !document.contains_key("provider") {
                document["provider"] = toml_edit::table();
            }
            document["provider"]["base_url"] = toml_edit::value(url);
        }
        None => {
            if let Some(table) = document
                .get_mut("provider")
                .and_then(|item| item.as_table_like_mut())
            {
                table.remove("base_url");
            }
        }
    }
    let text = document.to_string();
    Config::from_toml(&text).map_err(|error| {
        t!(
            "the new configuration does not load: {error}",
            error = error
        )
    })?;
    Ok(text)
}

/// Write the provider lines into the configuration at `path`, owner-only.
pub fn write_configuration(
    path: &Path,
    provider: &str,
    model: &str,
    base_url: Option<&str>,
) -> Result<(), String> {
    let existing = match std::fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(t!(
                "cannot read {path}: {error}",
                path = path.display(),
                error = error
            ))
        }
    };
    let text = configuration_text(existing.as_deref(), provider, model, base_url)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            t!(
                "cannot create {path}: {error}",
                path = parent.display(),
                error = error
            )
        })?;
    }
    kernel::config::write_owner_only_atomic(path, text.as_bytes()).map_err(|error| {
        t!(
            "cannot write {path}: {error}",
            path = path.display(),
            error = error
        )
    })
}

/// The provider to configure.
fn choose_provider(
    options: &SetupOptions,
    current: &Config,
    local: &[LocalServer],
    io: &mut Prompter<'_>,
) -> Result<&'static KnownProvider, String> {
    if let Some(id) = &options.provider {
        return known_provider(id).ok_or_else(|| {
            let ids: Vec<_> = KNOWN_PROVIDERS.iter().map(|known| known.id).collect();
            t!(
                "unknown provider '{id}'; one of: {ids}",
                id = id,
                ids = ids.join(", ")
            )
        });
    }
    let current_known = known_provider(&current.llm_provider);
    if options.model_only {
        if let Some(known) = current_known {
            return Ok(known);
        }
    }
    let detected = |known: &KnownProvider| {
        (!known.key_optional && key_variable(known).is_some())
            || local.iter().any(|server| server.provider == known.id)
    };
    let menu: Vec<&'static KnownProvider> = KNOWN_PROVIDERS
        .iter()
        .filter(|known| known.listed || Some(*known) == current_known)
        .collect();
    let default = menu
        .iter()
        .position(|known| Some(*known) == current_known)
        .or_else(|| menu.iter().position(|known| detected(known)))
        .unwrap_or(0);
    if options.non_interactive {
        return if current_known.is_some() || menu.iter().any(|known| detected(known)) {
            Ok(menu[default])
        } else {
            Err(t!("no provider was given or found: pass --provider (and its key in the provider's environment variable or with --api-key-stdin)").into())
        };
    }
    io.say(t!("Choose a model provider:"));
    for (index, known) in menu.iter().enumerate() {
        let mut notes = Vec::new();
        if Some(*known) == current_known {
            notes.push(t!("current").to_string());
        }
        if !known.key_optional {
            if let Some(variable) = key_variable(known) {
                notes.push(t!("key found in {variable}", variable = variable));
            }
        }
        if let Some(server) = local.iter().find(|server| server.provider == known.id) {
            notes.push(t!(
                "running at {url} ({count} models)",
                url = server.url,
                count = server.models.len()
            ));
        }
        let notes = if notes.is_empty() {
            String::new()
        } else {
            format!("  ({})", notes.join(", "))
        };
        io.say(format!("  {:>2}) {}{notes}", index + 1, known.name));
    }
    let more: Vec<&'static KnownProvider> = KNOWN_PROVIDERS
        .iter()
        .filter(|known| !menu.contains(known) && known.id != "glyd")
        .collect();
    io.say(format!(
        "  {:>2}) {}",
        menu.len() + 1,
        t!(
            "More: {providers}",
            providers = more
                .iter()
                .map(|known| known.name)
                .collect::<Vec<_>>()
                .join(", ")
        )
    ));
    let index = io.choose(t!("Provider"), menu.len() + 1, default)?;
    if index < menu.len() {
        return Ok(menu[index]);
    }
    for (index, known) in more.iter().enumerate() {
        let note = key_variable(known)
            .filter(|_| !known.key_optional)
            .map(|variable| format!("  ({})", t!("key found in {variable}", variable = variable)))
            .unwrap_or_default();
        io.say(format!("  {:>2}) {}{note}", index + 1, known.name));
    }
    let index = io.choose(t!("Provider"), more.len(), 0)?;
    Ok(more[index])
}

/// The key to use and whether it is new (to be stored).
fn choose_key(
    options: &SetupOptions,
    known: &KnownProvider,
    current: &Config,
    io: &mut Prompter<'_>,
) -> Result<Option<(String, bool)>, String> {
    if known.key_env.is_empty() {
        return Ok(None);
    }
    if options.api_key_stdin {
        let mut line = String::new();
        io.input.read_line(&mut line).map_err(|error| {
            t!(
                "cannot read the key from standard input: {error}",
                error = error
            )
        })?;
        let key = line.trim().to_string();
        if key.is_empty() {
            return Err(t!("--api-key-stdin: standard input held no key").into());
        }
        return Ok(Some((key, true)));
    }
    let quiet = options.non_interactive || options.model_only;
    if let Some(key) = current.get_api_key(known.id).filter(|key| !key.is_empty()) {
        return Ok(Some((key.to_string(), false)));
    }
    if let Some(variable) = key_variable(known) {
        if quiet || io.confirm(&t!("Use the key in {variable}?", variable = variable), true)? {
            return Ok(std::env::var(variable).ok().map(|key| (key, false)));
        }
    }
    if let Some((key, location)) = credentials::load(known.id) {
        if quiet
            || io.confirm(
                &t!("Use the key stored in {location}?", location = location),
                true,
            )?
        {
            return Ok(Some((key, false)));
        }
    }
    if options.non_interactive {
        return if known.key_optional {
            Ok(None)
        } else {
            Err(t!(
                "no API key for {provider}: export {variable} or pass --api-key-stdin",
                provider = known.name,
                variable = known.key_env[0]
            ))
        };
    }
    loop {
        let question = if known.key_optional {
            t!(
                "API key for {provider} (Enter for none)",
                provider = known.name
            )
        } else {
            t!("API key for {provider}", provider = known.name)
        };
        let key = io.secret(&question)?;
        if !key.is_empty() {
            return Ok(Some((key, true)));
        }
        if known.key_optional {
            return Ok(None);
        }
        io.say(t!("A key is needed for this provider."));
    }
}

/// Run setup: the answers come from `options` first, then `io`.
pub async fn run(options: SetupOptions, io: &mut Prompter<'_>) -> Result<SetupOutcome, String> {
    let path = options.config_path.clone();
    let current = Config::try_load_from(&path).map_err(|error| {
        format!(
            "{error}\n  {}",
            t!("fix: correct the file, or move it aside and run `starlings setup` again")
        )
    })?;
    if !options.model_only {
        io.say(format!(
            "{}\n{}\n",
            t!("Starlings setup"),
            t!(
                "Configuration: {path} ({state})",
                path = path.display(),
                state = if path.exists() {
                    t!("existing; only the provider lines change")
                } else {
                    t!("new")
                }
            )
        ));
    }
    let local = if options.provider.is_none() && !options.model_only {
        detect_local_servers().await
    } else {
        Vec::new()
    };
    let known = choose_provider(&options, &current, &local, io)?;
    let same_provider = current.llm_provider == known.id;

    let detected_url = local
        .iter()
        .find(|server| server.provider == known.id)
        .map(|server| server.url.clone());
    let current_url = same_provider
        .then(|| current.provider.base_url.clone())
        .flatten();
    let base_url = match (&options.base_url, known.key_optional) {
        (Some(url), _) => Some(url.clone()),
        // Hosted services with their own credentials (Bedrock, Vertex)
        // have a default model and no address to ask for.
        (None, optional) if !optional || !known.default_model.is_empty() => current_url,
        (None, _) => {
            let default = current_url
                .or(detected_url)
                .or_else(|| local_address(known))
                .unwrap_or_default();
            if options.non_interactive || options.model_only && !default.is_empty() {
                Some(default).filter(|url| !url.is_empty())
            } else {
                Some(io.ask(&t!("{provider} address", provider = known.name), &default)?)
                    .filter(|url| !url.is_empty())
            }
        }
    };
    if known.id == "openai-compatible" && base_url.is_none() {
        return Err(t!("an OpenAI-compatible server needs its address: pass --base-url").into());
    }

    let key = choose_key(&options, known, &current, io)?;
    let mut probe = Config {
        llm_provider: known.id.to_string(),
        default_model: String::new(),
        ..current.clone()
    };
    probe.provider.base_url = base_url.clone();
    if !same_provider {
        probe.provider.capabilities = kernel::connector::CapabilityOverrides::default();
        probe.provider.api_key_env = None;
    }
    if let Some((key, _)) = &key {
        probe.set_api_key(known.id, key.clone());
    }

    let preferred = options
        .model
        .clone()
        .or_else(|| {
            (same_provider && !current.default_model.is_empty())
                .then(|| current.default_model.clone())
        })
        .unwrap_or_else(|| known.default_model.to_string());
    let listing = listed_models(&probe, LISTING_TIMEOUT).await;
    let model = match &listing {
        Ok(models) if !models.is_empty() => {
            let default = models
                .iter()
                .position(|model| model.id == preferred)
                .unwrap_or(0);
            if options.non_interactive || options.model.is_some() {
                if !models.iter().any(|model| model.id == preferred) && !preferred.is_empty() {
                    io.say(t!(
                        "Note: {provider} does not list {model}; it is used as given.",
                        provider = known.name,
                        model = preferred
                    ));
                }
                if preferred.is_empty() {
                    models[default].id.clone()
                } else {
                    preferred.clone()
                }
            } else {
                io.say(format!(
                    "\n{}",
                    t!(
                        "{provider} lists {count} models:",
                        provider = known.name,
                        count = models.len()
                    )
                ));
                for (index, model) in models.iter().take(MENU_MODELS).enumerate() {
                    let context = model
                        .context_window
                        .map(|window| format!("  {}", t!("{window} tokens", window = window)))
                        .unwrap_or_default();
                    io.say(format!("  {:>2}) {}{context}", index + 1, model.id));
                }
                if models.len() > MENU_MODELS {
                    io.say(format!(
                        "  {}",
                        t!(
                            "... {count} more; type a model id to use one of them",
                            count = models.len() - MENU_MODELS
                        )
                    ));
                }
                let answer = io.ask(t!("Model (number or id)"), &models[default].id)?;
                match answer.parse::<usize>() {
                    Ok(number) if (1..=models.len().min(MENU_MODELS)).contains(&number) => {
                        models[number - 1].id.clone()
                    }
                    _ => answer,
                }
            }
        }
        result => {
            if let Err(error) = result {
                io.say(format!(
                    "{}\n  {}",
                    t!(
                        "Could not list {provider}'s models: {error}",
                        provider = known.name,
                        error = error
                    ),
                    t!("fix: {fix}", fix = fix_for(error, known))
                ));
            }
            if options.non_interactive || options.model.is_some() {
                if preferred.is_empty() {
                    return Err(t!(
                        "no model given for {provider}: pass --model",
                        provider = known.name
                    ));
                }
                preferred.clone()
            } else {
                io.ask(t!("Model id"), &preferred)?
            }
        }
    };
    if model.is_empty() {
        return Err(t!("no model was chosen").into());
    }
    probe.default_model = model.clone();

    let mut tested = None;
    if !options.skip_test {
        io.say(t!(
            "Testing {provider} with {model} ...",
            provider = known.name,
            model = model
        ));
        match test_call(&probe).await {
            Ok((elapsed, reply)) => {
                io.say(format!(
                    "  {}{}",
                    t!(
                        "ok in {seconds} s",
                        seconds = format!("{:.1}", elapsed.as_secs_f64())
                    ),
                    if reply.is_empty() {
                        String::new()
                    } else {
                        format!(": {reply}")
                    }
                ));
                tested = Some(elapsed);
            }
            Err(error) => {
                io.say(format!(
                    "  {}\n  {}",
                    t!("failed: {error}", error = error),
                    t!("fix: {fix}", fix = fix_for(&error, known))
                ));
                if options.non_interactive
                    || !io.confirm(t!("Save the configuration anyway?"), false)?
                {
                    return Err(t!("the test call failed: {error}", error = error));
                }
            }
        }
    }

    let stored_key = match key {
        Some((key, true)) => Some(credentials::store(known.id, &key)?),
        _ => None,
    };
    write_configuration(&path, known.id, &model, base_url.as_deref())?;
    io.say(format!(
        "\n{}",
        t!(
            "Saved {path}: {provider} with {model}.",
            path = path.display(),
            provider = known.name,
            model = model
        )
    ));
    if let Some(location) = &stored_key {
        io.say(t!("The key is kept in {location}.", location = location));
    }
    if !same_provider
        && current.provider.capabilities != kernel::connector::CapabilityOverrides::default()
    {
        io.say(t!(
            "Note: [provider.capabilities] in the configuration now applies to this model."
        ));
    }
    if !options.model_only {
        if let Ok(saved) = kernel::config::Config::try_load_from(&path) {
            io.say(t!(
                "Security mode: {mode}. Change it with [security] mode in the configuration, --open / --guarded, or STARLINGS_SECURITY_MODE (docs/SECURITY_MODES.md).",
                mode = crate::security_mode::describe(&saved)
            ));
        }
        io.say(t!(
            "Next: `starlings` for a session, `starlings -c \"...\"` for one answer, `starlings doctor` to check everything."
        ));
    }
    Ok(SetupOutcome {
        config_path: path,
        provider: known.id.to_string(),
        model,
        stored_key,
        tested,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_provider_lines_change_and_everything_else_is_kept() {
        let existing = "# mine\nllm_provider = \"openai-compatible\"\ndefault_model = \"old\"\n\
                        data_dir = \"/tmp/x\"\n\n[api_keys]\n\n[provider]\nbase_url = \"http://127.0.0.1:9/v1\"\n\
                        api_key_env = \"GATEWAY_KEY\"\ntool_mode = \"auto\"\n\n[budgets]\nmax_steps = 7\n";
        let text =
            configuration_text(Some(existing), "anthropic", "claude-haiku-5-5", None).unwrap();
        assert!(text.starts_with("# mine\n"), "{text}");
        let config = Config::from_toml(&text).unwrap();
        assert_eq!(config.llm_provider, "anthropic");
        assert_eq!(config.default_model, "claude-haiku-5-5");
        assert_eq!(config.provider.base_url, None);
        assert_eq!(config.provider.api_key_env, None);
        assert_eq!(config.budgets.max_steps, 7);
        assert!(config.setup_complete);

        let text =
            configuration_text(None, "local", "qwen3:8b", Some("http://localhost:11434")).unwrap();
        let config = Config::from_toml(&text).unwrap();
        assert_eq!(config.llm_provider, "local");
        assert_eq!(
            config.provider.base_url.as_deref(),
            Some("http://localhost:11434")
        );
        assert_eq!(config.data_dir, Config::default().data_dir);
        assert!(!text.contains("sk-"));
    }

    #[test]
    fn an_invalid_result_is_refused_before_anything_is_written() {
        let error = configuration_text(Some("[budgets]\nmax_usd = -1.0\n"), "anthropic", "m", None)
            .unwrap_err();
        assert!(error.contains("does not load"), "{error}");
    }
}
