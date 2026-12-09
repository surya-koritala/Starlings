//! The gateway's own connections: TLS with the system's roots (IMAP, SMTP,
//! WebSockets) and WebSocket clients. Plain connections are refused unless
//! they go to a loopback address (a local test server or relay).

use std::sync::{Arc, OnceLock};

use async_tungstenite::tokio::TokioAdapter;
use async_tungstenite::WebSocketStream;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;

/// A byte stream: TCP, possibly under TLS.
pub trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

/// A boxed [`Stream`].
pub type BoxStream = Box<dyn Stream>;

/// A WebSocket.
pub type Socket = WebSocketStream<TokioAdapter<BoxStream>>;

fn connector() -> tokio_rustls::TlsConnector {
    static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    let config = CONFIG.get_or_init(|| {
        kernel::crypto::install_default_crypto_provider();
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

/// Whether `host` is a loopback address, where plain connections are
/// allowed.
pub fn loopback(host: &str) -> bool {
    host == "localhost"
        || host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

/// Wrap `stream` in TLS for `host`.
pub async fn tls<S: Stream + 'static>(stream: S, host: &str) -> Result<BoxStream, String> {
    let name = rustls::pki_types::ServerName::try_from(host.to_string())
        .map_err(|error| error.to_string())?;
    let stream = connector()
        .connect(name, stream)
        .await
        .map_err(|error| format!("TLS to {host}: {error}"))?;
    Ok(Box::new(stream))
}

/// Connect to `host:port`, under TLS when `secure`; a plain connection only
/// to a loopback host.
pub async fn connect(host: &str, port: u16, secure: bool) -> Result<BoxStream, String> {
    if !secure && !loopback(host) {
        return Err(format!("a plain connection to {host} is refused: use TLS"));
    }
    let stream = TcpStream::connect((host, port))
        .await
        .map_err(|error| format!("{host}:{port}: {error}"))?;
    if secure {
        tls(stream, host).await
    } else {
        Ok(Box::new(stream))
    }
}

/// Open a WebSocket to `url` (`wss://`, or `ws://` to a loopback host).
pub async fn websocket(url: &str) -> Result<Socket, String> {
    let (secure, rest) = if let Some(rest) = url.strip_prefix("wss://") {
        (true, rest)
    } else if let Some(rest) = url.strip_prefix("ws://") {
        (false, rest)
    } else {
        return Err(format!("'{url}' is not a WebSocket address"));
    };
    let authority = rest.split(['/', '?']).next().unwrap_or_default();
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !host.ends_with(']') || authority.starts_with('[') => (
            host,
            port.parse().map_err(|_| format!("bad port in '{url}'"))?,
        ),
        _ => (authority, if secure { 443 } else { 80 }),
    };
    let stream = connect(host.trim_matches(['[', ']']), port, secure).await?;
    let (socket, _) = async_tungstenite::tokio::client_async(url, stream)
        .await
        .map_err(|error| format!("WebSocket {authority}: {error}"))?;
    Ok(socket)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn plain_connections_go_only_to_loopback_hosts() {
        assert!(
            loopback("127.0.0.1") && loopback("::1") && loopback("[::1]") && loopback("localhost")
        );
        assert!(!loopback("example.com") && !loopback("10.0.0.1"));
        let refused = connect("example.com", 143, false).await.err().unwrap();
        assert!(refused.contains("refused"), "{refused}");
        assert!(websocket("http://example.com").await.is_err());
        assert!(websocket("ws://example.com/socket")
            .await
            .err()
            .unwrap()
            .contains("refused"));
    }
}
