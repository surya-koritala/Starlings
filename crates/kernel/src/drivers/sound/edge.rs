//! The keyless `edge` provider: the read-aloud speech service of the Edge
//! browser, spoken over a WebSocket. It is not a documented public API, so
//! every constant of the exchange is an option of `[voice.providers.edge]`.

use super::audio::Audio;
use super::settings::ProviderSettings;
use super::tts::{AudioSink, TtsProvider, TtsRequest};
use crate::drivers::{DriverHttp, HttpRequest};
use async_tungstenite::tungstenite::client::IntoClientRequest;
use async_tungstenite::tungstenite::http::HeaderValue;
use async_tungstenite::tungstenite::Message;
use futures_util::StreamExt;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};

const ENDPOINT: &str =
    "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1";
const CLIENT_TOKEN: &str = "6A5AA1D4EAFF4E9FB37E23D68491D6F4";
const CLIENT_VERSION: &str = "1-130.0.2849.68";
const ORIGIN: &str = "chrome-extension://jdiccldimpdaibmpdkjnbmckianbfold";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36 Edg/130.0.0.0";
const OUTPUT_FORMAT: &str = "audio-24khz-48kbitrate-mono-mp3";
/// Default voice.
pub(super) const VOICE: &str = "en-US-AriaNeural";

trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

pub(super) struct EdgeTts {
    pub settings: ProviderSettings,
    pub timeout: Duration,
    /// Ask the host through the driver transport before connecting (calls
    /// made for an agent, whose network policy that transport enforces).
    pub preflight: bool,
}

/// The time-windowed request token: SHA-256 of the current five-minute
/// window (in 100 ns ticks since 1601) followed by the client token.
pub(super) fn request_token(unix_seconds: u64, client_token: &str) -> String {
    let seconds = unix_seconds + 11_644_473_600;
    let ticks = (seconds - seconds % 300) * 10_000_000;
    let digest = ring::digest::digest(
        &ring::digest::SHA256,
        format!("{ticks}{client_token}").as_bytes(),
    );
    digest
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect()
}

fn escape(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .map(|c| match c {
            '&' => "&amp;".to_string(),
            '<' => "&lt;".to_string(),
            '>' => "&gt;".to_string(),
            '"' => "&quot;".to_string(),
            '\'' => "&apos;".to_string(),
            other => other.to_string(),
        })
        .collect()
}

/// The speech markup of one request.
pub(super) fn ssml(text: &str, voice: &str, speed_percent: u32) -> String {
    let rate = i64::from(speed_percent.max(1)) - 100;
    let language = voice.split('-').take(2).collect::<Vec<_>>().join("-");
    format!(
        "<speak version='1.0' xmlns='http://www.w3.org/2001/10/synthesis' xml:lang='{}'><voice name='{}'><prosody pitch='+0Hz' rate='{rate:+}%' volume='+0%'>{}</prosody></voice></speak>",
        escape(&language),
        escape(voice),
        escape(text)
    )
}

/// The audio of a binary frame: two bytes of header length, the headers,
/// then the payload. `None` for a frame of another path.
pub(super) fn audio_of(frame: &[u8]) -> Option<&[u8]> {
    let length = usize::from(u16::from_be_bytes([*frame.first()?, *frame.get(1)?]));
    let headers = frame.get(2..2 + length)?;
    String::from_utf8_lossy(headers)
        .contains("Path:audio")
        .then(|| &frame[2 + length..])
}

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
    let host = url.host_str().ok_or("the edge endpoint has no host")?;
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

impl EdgeTts {
    fn option<'a>(&'a self, name: &str, default: &'a str) -> &'a str {
        self.settings.option(name).unwrap_or(default)
    }

    async fn speak(
        &self,
        http: &dyn DriverHttp,
        request: &TtsRequest,
        sink: AudioSink<'_>,
    ) -> Result<(), String> {
        let endpoint = self.settings.endpoint_or(ENDPOINT);
        let client_token = self.option("client_token", CLIENT_TOKEN);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        let mut url = reqwest::Url::parse(&endpoint)
            .map_err(|_| "the edge endpoint is not a URL".to_string())?;
        url.query_pairs_mut()
            .append_pair("TrustedClientToken", client_token)
            .append_pair("ConnectionId", &uuid::Uuid::new_v4().simple().to_string())
            .append_pair("Sec-MS-GEC", &request_token(now, client_token))
            .append_pair(
                "Sec-MS-GEC-Version",
                self.option("client_version", CLIENT_VERSION),
            );
        // The socket is not the driver transport, so the same host is first
        // asked through it: a destination the caller's network policy does
        // not admit fails here, before any connection of our own.
        if self.preflight {
            let mut probe = url.clone();
            let scheme = if url.scheme() == "ws" {
                "http"
            } else {
                "https"
            };
            probe
                .set_scheme(scheme)
                .map_err(|()| "the edge endpoint is not a URL".to_string())?;
            probe.set_path("/");
            probe.set_query(None);
            http.send(HttpRequest::get(probe.as_str()).timeout(Duration::from_secs(15)))
                .await?;
        }
        let stream = connect(&url).await?;
        let mut handshake = url
            .as_str()
            .into_client_request()
            .map_err(|error| format!("edge handshake: {error}"))?;
        for (name, value) in [
            ("Origin", self.option("origin", ORIGIN)),
            ("User-Agent", self.option("user_agent", USER_AGENT)),
            ("Pragma", "no-cache"),
            ("Cache-Control", "no-cache"),
            ("Accept-Language", "en-US,en;q=0.9"),
        ] {
            if let Ok(value) = HeaderValue::from_str(value) {
                handshake.headers_mut().insert(name, value);
            }
        }
        let (mut socket, _) = async_tungstenite::tokio::client_async(handshake, stream)
            .await
            .map_err(|error| format!("edge refused the connection: {error}"))?;
        let stamp = chrono::Utc::now()
            .format("%a %b %d %Y %H:%M:%S GMT+0000 (Coordinated Universal Time)")
            .to_string();
        let config = format!(
            "X-Timestamp:{stamp}\r\nContent-Type:application/json; charset=utf-8\r\nPath:speech.config\r\n\r\n{}",
            serde_json::json!({"context": {"synthesis": {"audio": {
                "metadataoptions": {"sentenceBoundaryEnabled": "false", "wordBoundaryEnabled": "false"},
                "outputFormat": self.option("output_format", OUTPUT_FORMAT),
            }}}})
        );
        let voice = request.voice.as_deref().unwrap_or(VOICE);
        let speech = format!(
            "X-RequestId:{}\r\nContent-Type:application/ssml+xml\r\nX-Timestamp:{stamp}Z\r\nPath:ssml\r\n\r\n{}",
            uuid::Uuid::new_v4().simple(),
            ssml(&request.text, voice, request.speed_percent)
        );
        for message in [config, speech] {
            socket
                .send(Message::text(message))
                .await
                .map_err(|error| format!("edge connection failed: {error}"))?;
        }
        let mut heard = false;
        while let Some(message) = socket.next().await {
            match message.map_err(|error| format!("edge connection failed: {error}"))? {
                Message::Binary(frame) => {
                    if let Some(audio) = audio_of(&frame).filter(|audio| !audio.is_empty()) {
                        heard = true;
                        sink(audio.to_vec());
                    }
                }
                Message::Text(text) if text.as_str().contains("Path:turn.end") => break,
                Message::Close(_) => break,
                _ => {}
            }
        }
        let _ = socket.close(None).await;
        if heard {
            Ok(())
        } else {
            Err("edge returned no audio (the voice may not exist)".into())
        }
    }
}

#[async_trait::async_trait]
impl TtsProvider for EdgeTts {
    fn name(&self) -> &str {
        "edge"
    }

    fn ready(&self) -> Result<(), String> {
        Ok(())
    }

    fn max_chars(&self) -> usize {
        1000
    }

    async fn synthesize(
        &self,
        http: &dyn DriverHttp,
        request: &TtsRequest,
    ) -> Result<Audio, String> {
        let mut bytes = Vec::new();
        self.synthesize_stream(http, request, &mut |piece| bytes.extend_from_slice(&piece))
            .await?;
        Ok(Audio::new(bytes, "mp3"))
    }

    async fn synthesize_stream(
        &self,
        http: &dyn DriverHttp,
        request: &TtsRequest,
        sink: AudioSink<'_>,
    ) -> Result<String, String> {
        tokio::time::timeout(self.timeout, self.speak(http, request, sink))
            .await
            .map_err(|_| format!("edge timed out after {} seconds", self.timeout.as_secs()))??;
        Ok("mp3".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_token_is_stable_inside_a_window_and_markup_is_escaped() {
        let token = request_token(1_700_000_000, CLIENT_TOKEN);
        assert_eq!(token.len(), 64);
        assert!(token
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_lowercase()));
        assert_eq!(token, request_token(1_700_000_099, CLIENT_TOKEN));
        assert_ne!(token, request_token(1_700_000_400, CLIENT_TOKEN));
        let markup = ssml("a < b & \"c\"", "en-GB-SoniaNeural", 125);
        assert!(markup.contains("a &lt; b &amp; &quot;c&quot;"), "{markup}");
        assert!(
            markup.contains("xml:lang='en-GB'") && markup.contains("rate='+25%'"),
            "{markup}"
        );
        assert!(ssml("x", VOICE, 80).contains("rate='-20%'"));
    }

    #[test]
    fn only_audio_frames_carry_audio() {
        let headers = b"X-RequestId:1\r\nContent-Type:audio/mpeg\r\nPath:audio\r\n";
        let mut frame = (headers.len() as u16).to_be_bytes().to_vec();
        frame.extend_from_slice(headers);
        frame.extend_from_slice(b"MP3");
        assert_eq!(audio_of(&frame), Some(&b"MP3"[..]));
        let other = b"Path:other\r\n";
        let mut frame = (other.len() as u16).to_be_bytes().to_vec();
        frame.extend_from_slice(other);
        assert_eq!(audio_of(&frame), None);
        assert_eq!(audio_of(&[0, 200, 1]), None);
    }
}
