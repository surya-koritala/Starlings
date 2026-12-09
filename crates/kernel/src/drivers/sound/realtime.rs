//! Realtime voice over the services' streaming interfaces: ElevenLabs'
//! WebSocket stream input (text in, audio out as it is made) and Deepgram
//! (prerecorded over HTTP, live over a WebSocket with partial results).

use super::audio::{normalize_format, wav_from_pcm, Audio};
use super::settings::ProviderSettings;
use super::stt::{PartialSink, PcmStream, SttProvider, SttRequest, Transcript, PCM_RATE};
use super::tts::{send, AudioSink, TtsRequest};
use super::ws;
use crate::drivers::{api_key, has_api_key, Body, DriverHttp, HttpRequest, Method};
use async_tungstenite::tungstenite::Message;
use base64::Engine as _;
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::time::Duration;

fn speed(percent: u32) -> Option<f64> {
    (percent != 0 && percent != 100).then(|| f64::from(percent) / 100.0)
}

/// Speak `request` over ElevenLabs' stream-input socket, handing each
/// audio message to `sink` as it arrives. `defaults` are the model and the
/// voice.
pub(super) async fn elevenlabs_stream(
    settings: &ProviderSettings,
    endpoint: &str,
    key: &str,
    request: &TtsRequest,
    defaults: (&str, &str),
    timeout: Duration,
    sink: AudioSink<'_>,
) -> Result<String, String> {
    // A WAV header cannot be written before the length is known, so
    // realtime audio is mp3 unless a streamable format is asked for.
    let (output, format) =
        match normalize_format(request.format.as_deref().unwrap_or("mp3")).as_str() {
            "opus" => ("opus_48000_64", "opus"),
            _ => ("mp3_44100_128", "mp3"),
        };
    let output = settings.option("stream_output_format").unwrap_or(output);
    let voice = request.voice.as_deref().unwrap_or(defaults.1);
    let model = request.model.as_deref().unwrap_or(defaults.0);
    let mut url = reqwest::Url::parse(&format!(
        "{}/text-to-speech/{voice}/stream-input",
        ws::socket_url(endpoint)
    ))
    .map_err(|_| "the ElevenLabs endpoint is not a URL".to_string())?;
    url.query_pairs_mut()
        .append_pair("model_id", model)
        .append_pair("output_format", output);
    let speak = async {
        let mut socket = ws::open(&url, &[("xi-api-key", key)], &[key]).await?;
        let mut opening = json!({"text": " "});
        if let Some(speed) = speed(request.speed_percent) {
            opening["voice_settings"] = json!({"speed": speed});
        }
        for message in [
            opening,
            json!({"text": format!("{} ", request.text.trim_end()), "flush": true}),
            json!({"text": ""}),
        ] {
            socket
                .send(Message::text(message.to_string()))
                .await
                .map_err(|error| format!("ElevenLabs connection failed: {error}"))?;
        }
        let mut heard = false;
        while let Some(message) = socket.next().await {
            let text = match message.map_err(|error| format!("ElevenLabs: {error}"))? {
                Message::Text(text) => text.to_string(),
                Message::Close(_) => break,
                _ => continue,
            };
            let reply: Value = serde_json::from_str(&text)
                .map_err(|_| "ElevenLabs sent a message that is not JSON".to_string())?;
            if let Some(error) = reply["error"].as_str().or(reply["message"].as_str()) {
                return Err(format!("ElevenLabs refused: {error}"));
            }
            if let Some(data) = reply["audio"].as_str().filter(|data| !data.is_empty()) {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(data)
                    .map_err(|_| "ElevenLabs sent unreadable audio".to_string())?;
                heard = true;
                sink(Audio::new(bytes, format));
            }
            if reply["isFinal"].as_bool() == Some(true) {
                break;
            }
        }
        let _ = socket.close(None).await;
        if heard {
            Ok(format.to_string())
        } else {
            Err("ElevenLabs returned no audio".into())
        }
    };
    tokio::time::timeout(timeout, speak)
        .await
        .map_err(|_| format!("ElevenLabs timed out after {} seconds", timeout.as_secs()))?
}

const DEEPGRAM_ENDPOINT: &str = "https://api.deepgram.com/v1";
const DEEPGRAM_KEYS: &[&str] = &["DEEPGRAM_API_KEY"];
const DEEPGRAM_MODEL: &str = "nova-3";

/// Deepgram: prerecorded audio over HTTP, live audio over a WebSocket.
pub(super) struct Deepgram {
    pub name: String,
    pub settings: ProviderSettings,
    pub timeout: Duration,
}

impl Deepgram {
    fn key(&self) -> Result<String, String> {
        api_key(self.settings.api_key_env.as_deref(), DEEPGRAM_KEYS)
    }

    /// The query of a request: model, language, formatting and the
    /// operator's options.
    fn query(&self, request: &SttRequest, url: &mut reqwest::Url) {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair(
            "model",
            request
                .model
                .as_deref()
                .or(self.settings.stt_model.as_deref())
                .unwrap_or(DEEPGRAM_MODEL),
        );
        pairs.append_pair("smart_format", "true");
        match request.language.as_deref().filter(|code| !code.is_empty()) {
            Some(language) => pairs.append_pair("language", language),
            None => pairs.append_pair("detect_language", "true"),
        };
        for (name, value) in &self.settings.options {
            let text = value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_string);
            pairs.append_pair(name, &text);
        }
    }

    fn transcript(&self, text: String, reply: &Value) -> Transcript {
        let channel = &reply["results"]["channels"][0];
        Transcript {
            text,
            language: channel["detected_language"].as_str().map(str::to_string),
            duration_ms: reply["metadata"]["duration"]
                .as_f64()
                .map(|seconds| (seconds * 1000.0).round() as u64),
            segments: Vec::new(),
            provider: self.name.clone(),
        }
    }
}

/// The words of one Deepgram result.
fn words_of(reply: &Value) -> &str {
    reply["channel"]["alternatives"][0]["transcript"]
        .as_str()
        .or(reply["results"]["channels"][0]["alternatives"][0]["transcript"].as_str())
        .unwrap_or_default()
        .trim()
}

#[async_trait::async_trait]
impl SttProvider for Deepgram {
    fn name(&self) -> &str {
        &self.name
    }

    fn ready(&self) -> Result<(), String> {
        if has_api_key(self.settings.api_key_env.as_deref(), DEEPGRAM_KEYS) {
            return Ok(());
        }
        self.key().map(|_| ())
    }

    fn streams(&self) -> bool {
        true
    }

    async fn transcribe(
        &self,
        http: &dyn DriverHttp,
        request: &SttRequest,
    ) -> Result<Transcript, String> {
        let key = self.key()?;
        let mut url = reqwest::Url::parse(&format!(
            "{}/listen",
            self.settings.endpoint_or(DEEPGRAM_ENDPOINT)
        ))
        .map_err(|_| "the Deepgram endpoint is not a URL".to_string())?;
        self.query(request, &mut url);
        let outgoing = HttpRequest::new(Method::Post, url.as_str())
            .body(Body::Bytes {
                content_type: request.mime.clone(),
                data: request.audio.clone(),
            })
            .secret_header("Authorization", &format!("Token {key}"), &key)
            .timeout(self.timeout);
        let reply = send(http, outgoing).await?.json()?;
        Ok(self.transcript(words_of(&reply).to_string(), &reply))
    }

    async fn transcribe_stream(
        &self,
        http: &dyn DriverHttp,
        request: &SttRequest,
        mut audio: PcmStream,
        partial: PartialSink<'_>,
    ) -> Result<Transcript, String> {
        let _ = http;
        let key = self.key()?;
        let mut url = reqwest::Url::parse(&format!(
            "{}/listen",
            ws::socket_url(&self.settings.endpoint_or(DEEPGRAM_ENDPOINT))
        ))
        .map_err(|_| "the Deepgram endpoint is not a URL".to_string())?;
        url.query_pairs_mut()
            .append_pair("encoding", "linear16")
            .append_pair("sample_rate", &PCM_RATE.to_string())
            .append_pair("channels", "1")
            .append_pair("interim_results", "true");
        let mut live = request.clone();
        // Live transcription has no language detection; unset is English.
        if live.language.as_deref().is_none_or(str::is_empty) {
            live.language = Some(
                self.settings
                    .language
                    .clone()
                    .unwrap_or_else(|| "en".into()),
            );
        }
        self.query(&live, &mut url);
        let header = format!("Token {key}");
        let socket = ws::open(&url, &[("Authorization", &header)], &[&key]).await?;
        let (mut sender, mut receiver) = socket.split();
        let feed = async move {
            while let Some(piece) = audio.recv().await {
                if sender.send(Message::binary(piece)).await.is_err() {
                    return;
                }
            }
            let _ = sender
                .send(Message::text(json!({"type": "CloseStream"}).to_string()))
                .await;
        };
        let listen = async {
            let mut finals: Vec<String> = Vec::new();
            let mut last = Value::Null;
            while let Some(message) = receiver.next().await {
                let text = match message.map_err(|error| format!("Deepgram: {error}"))? {
                    Message::Text(text) => text.to_string(),
                    Message::Close(_) => break,
                    _ => continue,
                };
                let Ok(reply) = serde_json::from_str::<Value>(&text) else {
                    continue;
                };
                if reply["type"] == "Error" || reply["err_msg"].is_string() {
                    let reason = reply["description"]
                        .as_str()
                        .or(reply["err_msg"].as_str())
                        .unwrap_or("error");
                    return Err(format!("Deepgram refused: {reason}"));
                }
                if reply["type"] != "Results" {
                    continue;
                }
                let words = words_of(&reply);
                let is_final = reply["is_final"].as_bool() == Some(true);
                if is_final && !words.is_empty() {
                    finals.push(words.to_string());
                }
                let mut shown = finals.clone();
                if !is_final && !words.is_empty() {
                    shown.push(words.to_string());
                }
                if !shown.is_empty() {
                    partial(&shown.join(" "));
                }
                last = reply;
            }
            Ok::<_, String>((finals.join(" "), last))
        };
        let (_, heard) = tokio::join!(feed, listen);
        let (text, last) = heard?;
        Ok(Transcript {
            text,
            language: live.language,
            duration_ms: last["start"]
                .as_f64()
                .zip(last["duration"].as_f64())
                .map(|(start, length)| ((start + length) * 1000.0).round() as u64),
            segments: Vec::new(),
            provider: self.name.clone(),
        })
    }
}

/// Collect a PCM stream into one WAV recording.
pub(super) async fn collect_wav(mut audio: PcmStream) -> Vec<u8> {
    let mut pcm = Vec::new();
    while let Some(piece) = audio.recv().await {
        pcm.extend_from_slice(&piece);
    }
    wav_from_pcm(&pcm, PCM_RATE, 1, 16)
}
