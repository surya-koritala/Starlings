//! Text-to-speech providers.

use super::audio::{normalize_format, wav_from_pcm, Audio};
use super::command::{self, Scratch};
use super::settings::ProviderSettings;
use crate::drivers::{api_key, has_api_key, DriverHttp, HttpRequest, HttpResponse};
use base64::Engine as _;
use serde_json::{json, Value};
use std::time::Duration;

/// One synthesis request. Unset fields take the provider's default.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TtsRequest {
    /// The text to speak.
    pub text: String,
    /// Voice name or id.
    pub voice: Option<String>,
    /// Model.
    pub model: Option<String>,
    /// Wanted format; the provider answers with the nearest it can make.
    pub format: Option<String>,
    /// Speed in percent of normal.
    pub speed_percent: u32,
}

/// Receives pieces of audio as a provider produces them. Pieces of one
/// call share a format; joined in order they are the whole audio.
pub type AudioSink<'a> = &'a mut (dyn FnMut(Audio) + Send);

/// A text-to-speech provider.
#[async_trait::async_trait]
pub trait TtsProvider: Send + Sync {
    /// The provider's name.
    fn name(&self) -> &str;
    /// `Ok` when the provider can work here (key set, program found).
    fn ready(&self) -> Result<(), String>;
    /// Longest text of one request, in characters.
    fn max_chars(&self) -> usize {
        4000
    }
    /// Speak `request`.
    async fn synthesize(
        &self,
        http: &dyn DriverHttp,
        request: &TtsRequest,
    ) -> Result<Audio, String>;
    /// Whether [`Self::synthesize_stream`] hands over audio while the
    /// service is still making it (`[voice.tts] streaming = "realtime"`).
    fn streams(&self) -> bool {
        false
    }
    /// Speak `request`, handing audio to `sink` as it arrives. Returns the
    /// format of the pieces. Providers without incremental output hand over
    /// the whole audio at once.
    async fn synthesize_stream(
        &self,
        http: &dyn DriverHttp,
        request: &TtsRequest,
        sink: AudioSink<'_>,
    ) -> Result<String, String> {
        let audio = self.synthesize(http, request).await?;
        let format = audio.format.clone();
        sink(audio);
        Ok(format)
    }
}

/// Send `request`; a reply that is not 2xx is an error with its secrets
/// removed.
pub(super) async fn send(
    http: &dyn DriverHttp,
    request: HttpRequest,
) -> Result<HttpResponse, String> {
    let redactor = request.clone();
    let response = http
        .send(request)
        .await
        .map_err(|error| redactor.redact(&error))?;
    response
        .success()
        .map_err(|error| redactor.redact(&error))?;
    Ok(response)
}

/// Merge the operator's extra fields into a JSON body.
pub(super) fn with_options(mut body: Value, settings: &ProviderSettings, skip: &[&str]) -> Value {
    if let Some(map) = body.as_object_mut() {
        for (name, value) in &settings.options {
            if !skip.contains(&name.as_str()) {
                map.insert(name.clone(), value.clone());
            }
        }
    }
    body
}

fn speed(percent: u32) -> Option<f64> {
    (percent != 0 && percent != 100).then(|| f64::from(percent) / 100.0)
}

/// The cloud services, by request shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Cloud {
    OpenAi,
    DeepInfra,
    Compatible,
    ElevenLabs,
    Gemini,
    Xai,
    Mistral,
    MiniMax,
}

impl Cloud {
    pub(super) fn of(kind: &str) -> Option<Self> {
        Some(match kind {
            "openai" => Self::OpenAi,
            "deepinfra" => Self::DeepInfra,
            "openai-compatible" | "openai_compatible" => Self::Compatible,
            "elevenlabs" => Self::ElevenLabs,
            "gemini" => Self::Gemini,
            "xai" => Self::Xai,
            "mistral" => Self::Mistral,
            "minimax" => Self::MiniMax,
            _ => return None,
        })
    }

    /// Default endpoint, key variables, model and voice.
    fn defaults(
        self,
    ) -> (
        &'static str,
        &'static [&'static str],
        &'static str,
        &'static str,
    ) {
        match self {
            Self::OpenAi => (
                "https://api.openai.com/v1",
                &["OPENAI_API_KEY"],
                "gpt-4o-mini-tts",
                "alloy",
            ),
            Self::DeepInfra => (
                "https://api.deepinfra.com/v1/openai",
                &["DEEPINFRA_API_KEY"],
                "hexgrad/Kokoro-82M",
                "af_bella",
            ),
            Self::Compatible => ("http://127.0.0.1:8000/v1", &[], "tts-1", "alloy"),
            Self::ElevenLabs => (
                "https://api.elevenlabs.io/v1",
                &["ELEVENLABS_API_KEY"],
                "eleven_multilingual_v2",
                "pNInz6obpgDQGcFmaJgB",
            ),
            Self::Gemini => (
                "https://generativelanguage.googleapis.com/v1beta",
                &["GEMINI_API_KEY", "GOOGLE_API_KEY"],
                "gemini-2.5-flash-preview-tts",
                "Kore",
            ),
            Self::Xai => ("https://api.x.ai/v1", &["XAI_API_KEY"], "", "eve"),
            Self::Mistral => (
                "https://api.mistral.ai/v1",
                &["MISTRAL_API_KEY"],
                "voxtral-mini-tts-2603",
                "c69964a6-ab8b-4f8a-9465-ec0925096ec8",
            ),
            Self::MiniMax => (
                "https://api.minimax.io/v1/t2a_v2",
                &["MINIMAX_API_KEY"],
                "speech-02-hd",
                "English_expressive_narrator",
            ),
        }
    }
}

/// A cloud text-to-speech service.
pub(super) struct CloudTts {
    pub name: String,
    pub cloud: Cloud,
    pub settings: ProviderSettings,
    pub timeout: Duration,
}

impl CloudTts {
    /// The `/audio/speech` request of the OpenAI-shaped services.
    fn speech_request(&self, request: &TtsRequest, wanted: &str) -> Result<HttpRequest, String> {
        let (endpoint, _, model, voice) = self.cloud.defaults();
        let endpoint = self.settings.endpoint_or(endpoint);
        let mut body = json!({
            "model": request.model.as_deref().unwrap_or(model),
            "input": request.text,
            "voice": request.voice.as_deref().unwrap_or(voice),
            "response_format": wanted,
        });
        if let Some(speed) = speed(request.speed_percent) {
            body["speed"] = json!(speed);
        }
        let mut outgoing = self.post(
            format!("{endpoint}/audio/speech"),
            with_options(body, &self.settings, &[]),
        );
        if let Some(key) = self.key()? {
            outgoing = outgoing.bearer(&key);
        }
        Ok(outgoing)
    }

    /// The key, or `None` for a compatible endpoint that needs none.
    fn key(&self) -> Result<Option<String>, String> {
        let defaults = self.cloud.defaults().1;
        if self.settings.api_key_env.is_none() && defaults.is_empty() {
            return Ok(None);
        }
        api_key(self.settings.api_key_env.as_deref(), defaults).map(Some)
    }

    fn post(&self, url: String, body: Value) -> HttpRequest {
        HttpRequest::post_json(url, body).timeout(self.timeout)
    }
}

#[async_trait::async_trait]
impl TtsProvider for CloudTts {
    fn name(&self) -> &str {
        &self.name
    }

    fn ready(&self) -> Result<(), String> {
        let defaults = self.cloud.defaults().1;
        if (self.settings.api_key_env.is_none() && defaults.is_empty())
            || has_api_key(self.settings.api_key_env.as_deref(), defaults)
        {
            return Ok(());
        }
        self.key().map(|_| ())
    }

    fn streams(&self) -> bool {
        matches!(
            self.cloud,
            Cloud::OpenAi | Cloud::DeepInfra | Cloud::Compatible | Cloud::ElevenLabs
        )
    }

    async fn synthesize_stream(
        &self,
        http: &dyn DriverHttp,
        request: &TtsRequest,
        sink: AudioSink<'_>,
    ) -> Result<String, String> {
        match self.cloud {
            Cloud::OpenAi | Cloud::DeepInfra | Cloud::Compatible => {
                // The service sends the audio as it is made (chunked). A
                // WAV header needs the length first, and raw pcm carries no
                // rate a player could read, so both are asked for as mp3.
                let wanted =
                    match normalize_format(request.format.as_deref().unwrap_or("mp3")).as_str() {
                        "wav" | "pcm" => "mp3".to_string(),
                        other => other.to_string(),
                    };
                let outgoing = self.speech_request(request, &wanted)?;
                let redactor = outgoing.clone();
                let mut heard = false;
                let response = http
                    .send_streaming(outgoing, &mut |piece| {
                        if !piece.is_empty() {
                            heard = true;
                            sink(Audio::new(piece.to_vec(), &wanted));
                        }
                    })
                    .await
                    .map_err(|error| redactor.redact(&error))?;
                response
                    .success()
                    .map_err(|error| redactor.redact(&error))?;
                if !heard {
                    return Err("the service returned no audio".into());
                }
                Ok(normalize_format(&wanted))
            }
            Cloud::ElevenLabs => {
                let (endpoint, _, model, voice) = self.cloud.defaults();
                let key = self.key()?.unwrap_or_default();
                super::realtime::elevenlabs_stream(
                    &self.settings,
                    &self.settings.endpoint_or(endpoint),
                    &key,
                    request,
                    (model, voice),
                    self.timeout,
                    sink,
                )
                .await
            }
            _ => {
                let audio = self.synthesize(http, request).await?;
                let format = audio.format.clone();
                sink(audio);
                Ok(format)
            }
        }
    }

    async fn synthesize(
        &self,
        http: &dyn DriverHttp,
        request: &TtsRequest,
    ) -> Result<Audio, String> {
        let (endpoint, _, model, voice) = self.cloud.defaults();
        let endpoint = self.settings.endpoint_or(endpoint);
        let model = request.model.as_deref().unwrap_or(model);
        let voice = request.voice.as_deref().unwrap_or(voice);
        let wanted = normalize_format(request.format.as_deref().unwrap_or("mp3"));
        let key = self.key()?;
        let settings = &self.settings;
        match self.cloud {
            Cloud::OpenAi | Cloud::DeepInfra | Cloud::Compatible => {
                let outgoing = self.speech_request(request, &wanted)?;
                Ok(Audio::new(send(http, outgoing).await?.body, &wanted))
            }
            Cloud::ElevenLabs => {
                let (output, format) = match wanted.as_str() {
                    "opus" => ("opus_48000_64", "opus"),
                    "wav" | "pcm" => ("pcm_24000", "wav"),
                    _ => ("mp3_44100_128", "mp3"),
                };
                let output = settings.option("output_format").unwrap_or(output);
                let mut body = json!({"text": request.text, "model_id": model});
                if let Some(speed) = speed(request.speed_percent) {
                    body["voice_settings"] = json!({"speed": speed});
                }
                let key = key.unwrap_or_default();
                let outgoing = self
                    .post(
                        format!("{endpoint}/text-to-speech/{voice}?output_format={output}"),
                        with_options(body, settings, &["output_format"]),
                    )
                    .secret_header("xi-api-key", &key, &key);
                let bytes = send(http, outgoing).await?.body;
                Ok(if let Some(rate) = output.strip_prefix("pcm_") {
                    let rate = rate.parse().unwrap_or(24000);
                    Audio::new(wav_from_pcm(&bytes, rate, 1, 16), "wav")
                } else {
                    Audio::new(bytes, format)
                })
            }
            Cloud::Gemini => {
                let body = json!({
                    "contents": [{"parts": [{"text": request.text}]}],
                    "generationConfig": {
                        "responseModalities": ["AUDIO"],
                        "speechConfig": {"voiceConfig": {"prebuiltVoiceConfig": {"voiceName": voice}}},
                    },
                });
                let key = key.unwrap_or_default();
                let outgoing = self
                    .post(format!("{endpoint}/models/{model}:generateContent"), body)
                    .secret_header("x-goog-api-key", &key, &key);
                let reply = send(http, outgoing).await?.json()?;
                let data = reply["candidates"][0]["content"]["parts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find_map(|part| {
                        part.get("inlineData")
                            .or_else(|| part.get("inline_data"))
                            .and_then(|inline| inline["data"].as_str())
                    })
                    .ok_or("the service returned no audio")?;
                let pcm = base64::engine::general_purpose::STANDARD
                    .decode(data)
                    .map_err(|_| "the service returned unreadable audio".to_string())?;
                Ok(Audio::new(wav_from_pcm(&pcm, 24000, 1, 16), "wav"))
            }
            Cloud::Xai => {
                let codec = if wanted == "wav" { "wav" } else { "mp3" };
                let mut body = json!({
                    "text": request.text,
                    "voice_id": voice,
                    "language": settings.language.as_deref().unwrap_or("en"),
                });
                if codec != "mp3" {
                    body["output_format"] = json!({"codec": codec});
                }
                if let Some(speed) = speed(request.speed_percent) {
                    body["speed"] = json!(speed);
                }
                let outgoing = self
                    .post(format!("{endpoint}/tts"), with_options(body, settings, &[]))
                    .bearer(&key.unwrap_or_default());
                Ok(Audio::new(send(http, outgoing).await?.body, codec))
            }
            Cloud::Mistral => {
                let format = if wanted == "aac" {
                    "mp3"
                } else {
                    wanted.as_str()
                };
                let body = json!({
                    "model": model, "input": request.text, "voice_id": voice, "response_format": format,
                });
                let outgoing = self
                    .post(
                        format!("{endpoint}/audio/speech"),
                        with_options(body, settings, &[]),
                    )
                    .bearer(&key.unwrap_or_default());
                let reply = send(http, outgoing).await?.json()?;
                let data = reply["audio_data"]
                    .as_str()
                    .ok_or("the service returned no audio")?;
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(data)
                    .map_err(|_| "the service returned unreadable audio".to_string())?;
                Ok(Audio::new(bytes, format))
            }
            Cloud::MiniMax => {
                let format = match wanted.as_str() {
                    "wav" | "flac" => wanted.as_str(),
                    _ => "mp3",
                };
                let number = |name: &str, default: Value| {
                    settings.options.get(name).cloned().unwrap_or(default)
                };
                let body = json!({
                    "model": model,
                    "text": request.text,
                    "voice_setting": {
                        "voice_id": voice,
                        "speed": speed(request.speed_percent).unwrap_or(1.0),
                        "vol": number("vol", json!(1.0)),
                        "pitch": number("pitch", json!(0)),
                    },
                    "audio_setting": {
                        "sample_rate": number("sample_rate", json!(32000)),
                        "bitrate": number("bitrate", json!(128000)),
                        "format": format,
                        "channel": 1,
                    },
                });
                let url = match settings.option("group_id") {
                    Some(group) if !endpoint.contains("GroupId=") => {
                        format!(
                            "{endpoint}{}GroupId={group}",
                            if endpoint.contains('?') { '&' } else { '?' }
                        )
                    }
                    _ => endpoint,
                };
                let outgoing = self.post(url, body).bearer(&key.unwrap_or_default());
                let reply = send(http, outgoing).await?.json()?;
                let status = &reply["base_resp"];
                if status["status_code"].as_i64().unwrap_or(0) != 0 {
                    return Err(format!(
                        "the service refused: {}",
                        status["status_msg"].as_str().unwrap_or("unknown error")
                    ));
                }
                let hex = reply["data"]["audio"].as_str().unwrap_or_default();
                let bytes = from_hex(hex)
                    .filter(|bytes| !bytes.is_empty())
                    .ok_or("the service returned no audio")?;
                Ok(Audio::new(bytes, format))
            }
        }
    }
}

fn from_hex(hex: &str) -> Option<Vec<u8>> {
    let hex = hex.trim().as_bytes();
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    hex.chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
        .collect()
}

/// A local program that writes an audio file: Piper, KittenTTS, NeuTTS or
/// any command the operator configured.
pub(super) struct CommandTts {
    pub name: String,
    pub kind: String,
    pub settings: ProviderSettings,
    pub timeout: Duration,
}

const KITTEN_SCRIPT: &str = "import sys, soundfile\nfrom kittentts import KittenTTS\ntext = open(sys.argv[1], encoding='utf-8').read()\nmodel = KittenTTS(sys.argv[4])\nsoundfile.write(sys.argv[2], model.generate(text, voice=sys.argv[3]), 24000)\n";
const NEU_SCRIPT: &str = "import sys, soundfile\nfrom neuttsair.neutts import NeuTTSAir\ntext = open(sys.argv[1], encoding='utf-8').read()\ntts = NeuTTSAir(backbone_repo=sys.argv[4], backbone_device='cpu', codec_repo='neuphonic/neucodec', codec_device='cpu')\nreference = tts.encode_reference(sys.argv[3])\nreference_text = open(sys.argv[5], encoding='utf-8').read().strip()\nsoundfile.write(sys.argv[2], tts.infer(text, reference, reference_text), 24000)\n";

impl CommandTts {
    fn strings(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| (*part).to_string()).collect()
    }

    /// The argv template and whether the text goes to standard input.
    fn template(&self) -> Vec<String> {
        if !self.settings.tts_command.is_empty() {
            return self.settings.tts_command.clone();
        }
        let python = self.settings.binary.as_deref().unwrap_or("python3");
        match self.kind.as_str() {
            "piper" => Self::strings(&[
                self.settings.binary.as_deref().unwrap_or("piper"),
                "--model",
                "{model}",
                "--output_file",
                "{output}",
            ]),
            "kittentts" => Self::strings(&[
                python,
                "-c",
                KITTEN_SCRIPT,
                "{text_file}",
                "{output}",
                "{voice}",
                "{model}",
            ]),
            "neutts" => Self::strings(&[
                python,
                "-c",
                NEU_SCRIPT,
                "{text_file}",
                "{output}",
                "{voice}",
                "{model}",
                "{reference_text}",
            ]),
            _ => Vec::new(),
        }
    }

    fn default_model(&self) -> &str {
        match self.kind.as_str() {
            "kittentts" => "KittenML/kitten-tts-nano-0.2",
            "neutts" => "neuphonic/neutts-air-q4-gguf",
            _ => "",
        }
    }

    fn default_voice(&self) -> &str {
        match self.kind.as_str() {
            "kittentts" => "expr-voice-2-f",
            _ => "",
        }
    }
}

#[async_trait::async_trait]
impl TtsProvider for CommandTts {
    fn name(&self) -> &str {
        &self.name
    }

    fn max_chars(&self) -> usize {
        usize::MAX
    }

    fn ready(&self) -> Result<(), String> {
        let template = self.template();
        let program = template
            .first()
            .ok_or_else(|| format!("[voice.providers.{}] has no tts_command", self.name))?;
        command::find_program(program)
            .ok_or_else(|| format!("program '{program}' was not found"))?;
        if self.kind == "piper"
            && self.settings.tts_command.is_empty()
            && self.settings.model_path.is_none()
        {
            return Err(format!(
                "[voice.providers.{}] needs model_path (a Piper voice file)",
                self.name
            ));
        }
        if self.kind == "neutts"
            && self.settings.tts_command.is_empty()
            && (self.settings.voice.is_none() || self.settings.option("reference_text").is_none())
        {
            return Err(format!(
                "[voice.providers.{}] needs voice (a reference recording) and options.reference_text (a file with its words)",
                self.name
            ));
        }
        Ok(())
    }

    async fn synthesize(
        &self,
        _http: &dyn DriverHttp,
        request: &TtsRequest,
    ) -> Result<Audio, String> {
        self.ready()?;
        let template = self.template();
        let format = normalize_format(self.settings.format.as_deref().unwrap_or("wav"));
        let scratch = Scratch::new()?;
        let text_file = scratch.file("text.txt");
        let output = scratch.file(&format!("speech.{}", super::audio::extension_of(&format)));
        tokio::fs::write(&text_file, &request.text)
            .await
            .map_err(|error| format!("cannot write the text: {error}"))?;
        let model = request
            .model
            .clone()
            .or_else(|| self.settings.model_path.clone())
            .unwrap_or_else(|| self.default_model().to_string());
        let voice = request
            .voice
            .clone()
            .unwrap_or_else(|| self.default_voice().to_string());
        let speed = request.speed_percent.max(1).to_string();
        let argv = command::expand(
            &template,
            &[
                ("text_file", &text_file),
                ("text", &request.text),
                ("output", &output),
                ("voice", &voice),
                ("model", &model),
                ("format", &format),
                ("speed", &speed),
                (
                    "reference_text",
                    self.settings.option("reference_text").unwrap_or_default(),
                ),
            ],
        )?;
        // A command that names no text placeholder reads the text on stdin.
        let stdin = (!command::uses(&template, "text_file") && !command::uses(&template, "text"))
            .then_some(request.text.as_bytes());
        let ran = command::run(&argv, stdin, self.timeout).await?;
        let bytes = match tokio::fs::read(&output).await {
            Ok(bytes) if !bytes.is_empty() => bytes,
            // A command without `{output}` writes the audio to stdout.
            _ if !command::uses(&template, "output") && !ran.stdout.is_empty() => ran.stdout,
            _ => return Err(format!("{} wrote no audio", argv[0])),
        };
        Ok(Audio::new(bytes, &format))
    }
}

/// A shared provider (a voice plugin's) is a provider.
#[async_trait::async_trait]
impl TtsProvider for std::sync::Arc<dyn TtsProvider> {
    fn name(&self) -> &str {
        (**self).name()
    }

    fn ready(&self) -> Result<(), String> {
        (**self).ready()
    }

    fn max_chars(&self) -> usize {
        (**self).max_chars()
    }

    fn streams(&self) -> bool {
        (**self).streams()
    }

    async fn synthesize(
        &self,
        http: &dyn DriverHttp,
        request: &TtsRequest,
    ) -> Result<Audio, String> {
        (**self).synthesize(http, request).await
    }

    async fn synthesize_stream(
        &self,
        http: &dyn DriverHttp,
        request: &TtsRequest,
        sink: AudioSink<'_>,
    ) -> Result<String, String> {
        (**self).synthesize_stream(http, request, sink).await
    }
}
