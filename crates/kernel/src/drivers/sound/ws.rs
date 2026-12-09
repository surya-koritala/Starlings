//! WebSocket connections of the voice services (`edge`, ElevenLabs'
//! stream input, Deepgram's live transcription). TLS for `wss`; a plain
//! `ws` connection only to a loopback address (local services and tests).

use crate::drivers::{DriverHttp, HttpRequest};
use async_tungstenite::tungstenite::client::IntoClientRequest;
use async_tungstenite::tungstenite::http::{HeaderName, HeaderValue};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};

/// A byte stream a socket runs on.
pub(super) trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

/// An open WebSocket.
pub(super) type Socket =
    async_tungstenite::WebSocketStream<async_tungstenite::tokio::TokioAdapter<Box<dyn Stream>>>;

fn tls() -> tokio_rustls::TlsConnector {
    static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    let config = CONFIG.get_or_init(|| {
        crate::crypto::install_default_crypto_provider();
        let mut roots = rustls::RootCertStore::empty();
        for certificate in rustls_native_certs::load_native_certs().certs {
            let _ = roots.add(certificate);
        }
        Arc::new(
            rustls::ClientConfig::builder()
                .with_root_certificates(roots)
                .with_no_client_auth(),
        )
    });
    tokio_rustls::TlsConnector::from(Arc::clone(config))
}

async fn connect(url: &reqwest::Url) -> Result<Box<dyn Stream>, String> {
    let host = url.host_str().ok_or("the socket address has no host")?;
    let secure = match url.scheme() {
        "wss" => true,
        "ws" => false,
        other => return Err(format!("'{other}' is not a WebSocket scheme")),
    };
    let bare = host.trim_matches(['[', ']']);
    let loopback = bare == "localhost"
        || bare
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    if !secure && !loopback {
        return Err(format!("a plain connection to {host} is refused: use wss"));
    }
    let port = url
        .port_or_known_default()
        .unwrap_or(if secure { 443 } else { 80 });
    let stream = tokio::net::TcpStream::connect((bare, port))
        .await
        .map_err(|error| format!("cannot reach {host}: {error}"))?;
    if !secure {
        return Ok(Box::new(stream));
    }
    let name = rustls::pki_types::ServerName::try_from(bare.to_string())
        .map_err(|error| error.to_string())?;
    let stream = tls()
        .connect(name, stream)
        .await
        .map_err(|error| format!("TLS to {host}: {error}"))?;
    Ok(Box::new(stream))
}

/// The socket address of a service whose HTTP address is `endpoint`
/// (`https` becomes `wss`, `http` becomes `ws`).
pub(super) fn socket_url(endpoint: &str) -> String {
    if let Some(rest) = endpoint.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = endpoint.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        endpoint.to_string()
    }
}

/// Ask the socket's host through `http` first: the socket is not the
/// driver transport, so a destination the caller's network policy does not
/// admit fails here, before any connection of our own.
pub(super) async fn preflight(http: &dyn DriverHttp, url: &reqwest::Url) -> Result<(), String> {
    let mut probe = url.clone();
    let scheme = if url.scheme() == "ws" {
        "http"
    } else {
        "https"
    };
    probe
        .set_scheme(scheme)
        .map_err(|()| "the socket address is not a URL".to_string())?;
    probe.set_path("/");
    probe.set_query(None);
    http.send(HttpRequest::get(probe.as_str()).timeout(Duration::from_secs(15)))
        .await
        .map(|_| ())
}

/// Open a WebSocket to `url` with `headers`. Errors never contain
/// `secrets`.
pub(super) async fn open(
    url: &reqwest::Url,
    headers: &[(&str, &str)],
    secrets: &[&str],
) -> Result<Socket, String> {
    let redact = |text: String| {
        secrets
            .iter()
            .filter(|secret| !secret.is_empty())
            .fold(text, |text, secret| text.replace(secret, "[redacted]"))
    };
    let stream = connect(url).await?;
    let mut handshake = url
        .as_str()
        .into_client_request()
        .map_err(|error| redact(format!("handshake: {error}")))?;
    for (name, value) in headers {
        if let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        ) {
            handshake.headers_mut().insert(name, value);
        }
    }
    let (socket, _) = async_tungstenite::tokio::client_async(handshake, stream)
        .await
        .map_err(|error| redact(format!("the service refused the connection: {error}")))?;
    Ok(socket)
}
