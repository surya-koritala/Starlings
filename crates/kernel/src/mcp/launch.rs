//! Opening a channel to a configured MCP server. In guarded security mode a
//! stdio server is started only inside the native process sandbox
//! (bubblewrap on Linux, Seatbelt on macOS, an AppContainer and a job on
//! Windows) and an HTTP server is reached only through its egress
//! allow-list; there is no unconfined fallback. In open mode a stdio server
//! is a plain host process and an HTTP server is reached directly.

use std::sync::Arc;
use std::time::Duration;

use super::channel::{BearerSource, HttpChannel, StaticBearer, StreamChannel};
use super::secrets::{McpSecretStore, ENV_KEY_PREFIX};
use super::McpServerConfig;
use crate::netfilter::{EgressPolicy, EgressResolver, SystemResolver};
use crate::process_sandbox::ProcessSandboxSettings;

/// Sandbox paths that a server's own environment allow-list cannot replace.
const RESERVED_VARIABLES: &[&str] = &[
    "PATH",
    "HOME",
    "TMPDIR",
    "LANG",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
];

/// Whether `name` may be copied into a server's environment.
pub(super) fn allowed_variable(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        && !name.as_bytes()[0].is_ascii_digit()
        && !name.starts_with("LD_")
        && !name.starts_with("DYLD_")
        && !RESERVED_VARIABLES.contains(&name)
}

/// The value of variable `name` for `server`: the kernel's environment
/// first, then the value stored with `starlings mcp add --env NAME=VALUE`.
pub(super) fn variable(
    server: &str,
    name: &str,
    secrets: &dyn McpSecretStore,
) -> Option<zeroize::Zeroizing<String>> {
    std::env::var(name)
        .ok()
        .map(zeroize::Zeroizing::new)
        .or_else(|| {
            secrets
                .load(server, &format!("{ENV_KEY_PREFIX}{name}"))
                .ok()
                .flatten()
        })
}

/// The variables a stdio server receives.
fn environment(server: &McpServerConfig, secrets: &dyn McpSecretStore) -> Vec<(String, String)> {
    server
        .env
        .iter()
        .filter(|name| allowed_variable(name))
        .filter_map(|name| {
            variable(&server.name, name, secrets).map(|value| (name.clone(), value.to_string()))
        })
        .collect()
}

pub(super) fn egress_policy(
    server: &McpServerConfig,
    settings: &ProcessSandboxSettings,
) -> EgressPolicy {
    EgressPolicy::new(
        server.allowed_hosts.iter().cloned(),
        settings.denied_network_hosts.iter().cloned(),
        server.allowed_ports.iter().copied(),
    )
}

/// The proxy context of a networked stdio server: its policy, and an audit
/// line per decision.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn proxy_context(
    server: &McpServerConfig,
    policy: EgressPolicy,
) -> crate::netfilter::EgressProxyContext {
    let name = server.name.clone();
    crate::netfilter::EgressProxyContext {
        policy: Arc::new(policy),
        resolver: Arc::new(SystemResolver),
        audit: Arc::new(move |decision| {
            tracing::info!(
                server = %name,
                allowed = decision.denial.is_none(),
                port = decision.port,
                "MCP server egress decision"
            );
        }),
    }
}

/// Fail early, with a useful message, when the command does not exist.
/// `search` is the sandbox's `PATH`.
#[cfg(unix)]
fn check_command(command: &str, search: &str) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let executable = |path: &std::path::Path| {
        std::fs::metadata(path)
            .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
    };
    let path = std::path::Path::new(command);
    if path.is_absolute() {
        return if executable(path) {
            Ok(())
        } else {
            Err(format!(
                "MCP server command {command} does not exist or is not an executable file"
            ))
        };
    }
    if command.contains('/') {
        return Err(format!(
            "MCP server command {command} must be an absolute path or a bare program name"
        ));
    }
    if search
        .split(':')
        .any(|directory| executable(&std::path::Path::new(directory).join(command)))
    {
        Ok(())
    } else {
        Err(format!(
            "MCP server command '{command}' was not found on the sandbox PATH ({search}); give its absolute path in `command` and list the directories it reads (its runtime, its packages) in `readonly_paths`"
        ))
    }
}

/// The read-only paths of a stdio server (the sandbox's and its own):
/// existing absolute paths that neither contain nor lie inside Starlings'
/// own data (the database, the credential store, other servers'
/// directories).
fn readonly_paths(
    server: &McpServerConfig,
    settings: &ProcessSandboxSettings,
    state_dir: &std::path::Path,
) -> Result<Vec<std::path::PathBuf>, String> {
    let protected: Vec<std::path::PathBuf> = settings
        .protected_host_paths
        .iter()
        .cloned()
        .chain(state_dir.parent().map(std::path::Path::to_path_buf))
        .filter_map(|path| std::fs::canonicalize(path).ok())
        .collect();
    let paths: Vec<std::path::PathBuf> = settings
        .readonly_paths
        .iter()
        .chain(&server.readonly_paths)
        .cloned()
        .collect();
    for path in &paths {
        let canonical = std::fs::canonicalize(path)
            .ok()
            .filter(|_| path.is_absolute())
            .ok_or_else(|| {
                format!(
                    "MCP read-only path {} must be an existing absolute path",
                    path.display()
                )
            })?;
        if let Some(clash) = protected
            .iter()
            .find(|protected| canonical.starts_with(protected) || protected.starts_with(&canonical))
        {
            return Err(format!(
                "MCP read-only path {} would expose Starlings' own data ({}); list narrower paths",
                path.display(),
                clash.display()
            ));
        }
    }
    Ok(paths)
}

/// Start a stdio server in its own bubblewrap sandbox.
#[cfg(target_os = "linux")]
pub(super) async fn launch_stdio(
    server: &McpServerConfig,
    settings: &ProcessSandboxSettings,
    state_dir: &std::path::Path,
    secrets: &dyn McpSecretStore,
) -> Result<StreamChannel, String> {
    use crate::process_sandbox as native;
    use std::path::{Path, PathBuf};

    let bwrap = native::availability(settings)?;
    let command = server
        .command
        .as_deref()
        .ok_or("a stdio MCP server needs a command")?;
    check_command(
        command,
        "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
    )?;
    let mut readonly_paths = readonly_paths(server, settings, state_dir)?;
    if Path::new(command).is_absolute() {
        // Only the executable itself becomes visible, read-only.
        readonly_paths.push(PathBuf::from(command));
    }
    let environment = environment(server, secrets);
    let policy = egress_policy(server, settings);
    let mut proxy_guard: Option<(
        crate::netfilter::EgressProxy,
        crate::sandbox::PrivateDirectory,
    )> = None;
    let forwarder = native::forwarder_path(settings);
    if !policy.is_empty() {
        if forwarder.is_none() {
            return Err("MCP server network needs starlings-sandbox-forwarder, which was not found; the server is not started".into());
        }
        let directory = crate::sandbox::PrivateDirectory::create()
            .map_err(|error| format!("egress proxy directory could not be created: {error}"))?;
        let proxy = crate::netfilter::EgressProxy::bind_unix(
            &directory.path().join("proxy.sock"),
            proxy_context(server, policy),
        )
        .map_err(|error| format!("egress proxy could not be started: {error}"))?;
        proxy_guard = Some((proxy, directory));
    }
    let network = match (&proxy_guard, &forwarder) {
        (Some((_, directory)), Some(forwarder)) => Some(native::NetworkBinding {
            socket_dir: directory.path(),
            forwarder,
        }),
        _ => None,
    };
    let memory = server.memory_mb.unwrap_or(super::DEFAULT_MEMORY_MB) * 1024 * 1024;
    let mut child = native::spawn_service(
        native::LaunchSpec {
            bwrap: &bwrap,
            workspace: state_dir,
            working_dir: None,
            program: command,
            arguments: &server.args,
            limits: native::ProcessLimits::for_sandbox(Some(memory), None),
            readonly_paths: &readonly_paths,
            writable_paths: &[],
            network,
        },
        &environment,
    )?;
    let stdin = child.stdin.take().ok_or("MCP server stdin unavailable")?;
    let stdout = child.stdout.take().ok_or("MCP server stdout unavailable")?;
    let stderr = child.stderr.take().map(|stderr| Box::new(stderr) as _);
    Ok(StreamChannel::new(
        stdout,
        stdin,
        stderr,
        Some(Box::new((child, proxy_guard))),
    ))
}

/// Start a stdio server under its own Seatbelt profile, applied and policed
/// by `starlings-sandbox-supervisor`.
#[cfg(target_os = "macos")]
pub(super) async fn launch_stdio(
    server: &McpServerConfig,
    settings: &ProcessSandboxSettings,
    state_dir: &std::path::Path,
    secrets: &dyn McpSecretStore,
) -> Result<StreamChannel, String> {
    use crate::process_sandbox::{self as native, seatbelt};
    use std::path::{Path, PathBuf};

    let supervisor = native::availability(settings)?;
    let command = server
        .command
        .as_deref()
        .ok_or("a stdio MCP server needs a command")?;
    check_command(command, seatbelt::SANDBOX_PATH)?;
    let mut readonly_paths = readonly_paths(server, settings, state_dir)?;
    if Path::new(command).is_absolute() {
        readonly_paths.push(PathBuf::from(command));
    }
    let policy = egress_policy(server, settings);
    let proxy = if policy.is_empty() {
        None
    } else {
        Some(
            crate::netfilter::LoopbackEgressProxy::bind(proxy_context(server, policy))
                .await
                .map_err(|error| format!("egress proxy could not be started: {error}"))?,
        )
    };
    let memory = server.memory_mb.unwrap_or(super::DEFAULT_MEMORY_MB) * 1024 * 1024;
    let (mut child, service) = seatbelt::spawn_service(seatbelt::ServiceSpec {
        supervisor: &supervisor,
        workspace: state_dir,
        program: command,
        arguments: &server.args,
        limits: native::ProcessLimits::for_sandbox(Some(memory), None),
        readonly_paths: &readonly_paths,
        environment: &environment(server, secrets),
        proxy_port: proxy.as_ref().map(|proxy| proxy.address().port()),
    })?;
    let stdin = child.stdin.take().ok_or("MCP server stdin unavailable")?;
    let stdout = child.stdout.take().ok_or("MCP server stdout unavailable")?;
    let stderr = child.stderr.take().map(|stderr| Box::new(stderr) as _);
    Ok(StreamChannel::new(
        stdout,
        stdin,
        stderr,
        Some(Box::new((child, service, proxy))),
    ))
}

/// Start a stdio server in its own AppContainer (granted only its state
/// directory, the command and `readonly_paths`) and job.
#[cfg(windows)]
pub(super) async fn launch_stdio(
    server: &McpServerConfig,
    settings: &ProcessSandboxSettings,
    state_dir: &std::path::Path,
    secrets: &dyn McpSecretStore,
) -> Result<StreamChannel, String> {
    use crate::process_sandbox as native;

    if !egress_policy(server, settings).is_empty() {
        return Err(format!(
            "MCP server '{}' was not started: network for stdio MCP servers (allowed_hosts) needs the Linux or macOS process sandbox; an AppContainer cannot limit egress to an allow-list. Remove allowed_hosts or run the server elsewhere and connect over HTTP",
            server.name
        ));
    }
    native::availability(settings)?;
    let command = server
        .command
        .as_deref()
        .ok_or("a stdio MCP server needs a command")?;
    let readonly_paths = readonly_paths(server, settings, state_dir)?;
    let memory = server.memory_mb.unwrap_or(super::DEFAULT_MEMORY_MB) * 1024 * 1024;
    let (service, stdin, stdout, stderr) = native::spawn_service(native::ServiceSpec {
        workspace: state_dir,
        program: command,
        arguments: &server.args,
        limits: native::ProcessLimits::for_sandbox(Some(memory), None),
        readonly_paths: &readonly_paths,
        environment: &environment(server, secrets),
    })?;
    // Blocking pipe ends, driven on the blocking pool.
    let file = |handle: std::os::windows::io::OwnedHandle| {
        tokio::fs::File::from_std(std::fs::File::from(handle))
    };
    Ok(StreamChannel::new(
        file(stdout.into()),
        file(stdin.into()),
        Some(Box::new(file(stderr.into()))),
        Some(Box::new(service)),
    ))
}

/// Start a stdio server as a plain host process, in open security mode:
/// the user's permissions, environment (plus the server's `env` values from
/// the credential store), network and working directory. It leads its own
/// process group, which is stopped when the channel closes.
pub(super) fn launch_host_stdio(
    server: &McpServerConfig,
    secrets: &dyn McpSecretStore,
) -> Result<StreamChannel, String> {
    let command = server
        .command
        .as_deref()
        .ok_or("a stdio MCP server needs a command")?;
    let mut process = tokio::process::Command::new(command);
    process
        .args(&server.args)
        .envs(environment(server, secrets))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    process.process_group(0);
    let mut child = process.spawn().map_err(|error| {
        format!(
            "MCP server '{}' could not start '{command}': {error}",
            server.name
        )
    })?;
    let stdin = child.stdin.take().ok_or("MCP server stdin unavailable")?;
    let stdout = child.stdout.take().ok_or("MCP server stdout unavailable")?;
    let stderr = child.stderr.take().map(|stderr| Box::new(stderr) as _);
    Ok(StreamChannel::new(
        stdout,
        stdin,
        stderr,
        Some(Box::new(child)),
    ))
}

/// Without a native process sandbox a stdio server cannot be isolated, so
/// it is never started.
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub(super) async fn launch_stdio(
    server: &McpServerConfig,
    _settings: &ProcessSandboxSettings,
    _state_dir: &std::path::Path,
    _secrets: &dyn McpSecretStore,
) -> Result<StreamChannel, String> {
    Err(format!(
        "MCP server '{}' was not started: this platform has no native process sandbox. MCP servers are never launched as plain host processes",
        server.name
    ))
}

/// A client for `url` that reaches only the addresses `policy` admits for
/// its host and port, pinned for the life of the client, with redirects and
/// ambient proxies off.
pub(super) async fn pinned_client(
    url: &reqwest::Url,
    policy: &EgressPolicy,
) -> Result<reqwest::Client, String> {
    let host = url
        .host_str()
        .ok_or("the URL has no host")?
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    let port = url.port_or_known_default().ok_or("the URL has no port")?;
    let refused = |denial| format!("{host} refused by the egress policy: {denial}");
    let host = policy.check_target(&host, port).map_err(refused)?;
    let addresses = SystemResolver
        .resolve(&host, port)
        .await
        .map_err(|_| format!("{host} did not resolve"))?;
    let addresses = policy
        .check_resolved(&host, &addresses)
        .map_err(|denial| format!("{host} refused by the egress policy: {denial}"))?;
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .connect_timeout(Duration::from_secs(10));
    if host.parse::<std::net::IpAddr>().is_err() {
        // Pin the admitted answer set: a later DNS change cannot move the
        // connection to another address.
        builder = builder.resolve_to_addrs(&host, &addresses);
    }
    builder
        .build()
        .map_err(|_| "HTTP client unavailable".to_string())
}

/// The pinned client, checked URL and credentials of a remote server. A
/// bearer token is read now (from the environment or the credential store)
/// and kept only in memory; an OAuth sign-in is refreshed as needed.
async fn remote_parts(
    server: &McpServerConfig,
    settings: &ProcessSandboxSettings,
    secrets: Arc<dyn McpSecretStore>,
) -> Result<(reqwest::Client, reqwest::Url, Option<Arc<dyn BearerSource>>), String> {
    debug_assert!(server.transport.is_remote());
    let url = server
        .url
        .as_deref()
        .ok_or("an HTTP MCP server needs a url")?;
    let url = super::oauth::checked_url(url, "MCP server url")?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(
            "MCP server url must not carry credentials; use bearer_token_env or oauth".into(),
        );
    }
    // Open security mode reaches the server like any program of the user's
    // would; guarded mode only through its egress allow-list.
    let client = if settings.host {
        reqwest::Client::builder()
            .build()
            .map_err(|error| format!("MCP server url: {error}"))?
    } else {
        pinned_client(&url, &egress_policy(server, settings))
            .await
            .map_err(|error| format!("MCP server url: {error}"))?
    };
    let auth: Option<Arc<dyn BearerSource>> = match (&server.bearer_token_env, &server.oauth) {
        (Some(name), _) => Some(Arc::new(StaticBearer(
            variable(&server.name, name, secrets.as_ref()).ok_or_else(|| {
                format!("MCP server credential variable {name} is not set (and no value is stored for it)")
            })?,
        ))),
        (None, Some(_)) => Some(Arc::new(super::oauth::OAuthBearer::load(
            server, secrets, settings,
        )?)),
        (None, None) => None,
    };
    Ok((client, url, auth))
}

/// Connect to a Streamable HTTP server through its egress allow-list.
pub(super) async fn connect_http(
    server: &McpServerConfig,
    settings: &ProcessSandboxSettings,
    secrets: Arc<dyn McpSecretStore>,
) -> Result<HttpChannel, String> {
    let (client, url, auth) = remote_parts(server, settings, secrets).await?;
    Ok(HttpChannel::new(client, url, auth, server.event_stream))
}

/// Connect to a server of the older HTTP+SSE transport through its egress
/// allow-list.
pub(super) async fn connect_sse(
    server: &McpServerConfig,
    settings: &ProcessSandboxSettings,
    secrets: Arc<dyn McpSecretStore>,
) -> Result<super::channel::StreamChannel, String> {
    let (client, url, auth) = remote_parts(server, settings, secrets).await?;
    super::sse::connect(client, url, auth)
        .await
        .map_err(|error| format!("MCP server event stream: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_paths_cannot_expose_starlings_data_or_other_servers() {
        let data = std::env::temp_dir().join(format!("starlings-ro-{}", uuid::Uuid::new_v4()));
        let state_dir = data.join("mcp").join("files");
        let tools = data.join("tools");
        for directory in [&state_dir, &tools, &data.join("mcp").join("other")] {
            std::fs::create_dir_all(directory).unwrap();
        }
        let settings = ProcessSandboxSettings::default().resolved(&data);
        let with = |path: &std::path::Path| McpServerConfig {
            name: "files".into(),
            command: Some("/bin/true".into()),
            readonly_paths: vec![path.to_path_buf()],
            ..Default::default()
        };
        assert!(readonly_paths(
            &with(&tools),
            &ProcessSandboxSettings::default(),
            &state_dir
        )
        .is_ok());
        for exposing in [
            data.clone(),
            data.join("mcp"),
            data.join("mcp").join("other"),
            data.parent().unwrap().to_path_buf(),
        ] {
            let error = readonly_paths(&with(&exposing), &settings, &state_dir).unwrap_err();
            assert!(error.contains("Starlings' own data"), "{error}");
        }
        // Without the kernel's protected paths, the state root still is.
        let error = readonly_paths(
            &with(&data.join("mcp")),
            &ProcessSandboxSettings::default(),
            &state_dir,
        )
        .unwrap_err();
        assert!(error.contains("own data"), "{error}");
        assert!(readonly_paths(
            &with(std::path::Path::new("relative")),
            &settings,
            &state_dir
        )
        .is_err());
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn the_environment_allow_list_cannot_replace_sandbox_variables() {
        for name in ["LOG_LEVEL", "API_TOKEN", "_X"] {
            assert!(allowed_variable(name), "{name}");
        }
        for name in [
            "PATH",
            "HOME",
            "HTTPS_PROXY",
            "no_proxy",
            "LD_PRELOAD",
            "1X",
            "A-B",
            "",
        ] {
            assert!(!allowed_variable(name), "{name}");
        }
    }
}
