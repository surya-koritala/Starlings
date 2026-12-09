//! Speech-to-text providers.

use super::command::{self, Scratch};
use super::settings::ProviderSettings;
use super::tts::send;
use crate::drivers::{api_key, has_api_key, Body, DriverHttp, HttpRequest, Method, Part};
use serde_json::Value;
use std::time::Duration;

/// One transcription request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SttRequest {
    /// The audio file's bytes.
    pub audio: Vec<u8>,
    /// Its name; the extension tells the format.
    pub file_name: String,
    /// Its media type.
    pub mime: String,
    /// Model.
    pub model: Option<String>,
    /// Language code.
    pub language: Option<String>,
    /// Text that primes the transcription.
    pub prompt: Option<String>,
}

/// A timed piece of a transcript.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Segment {
    /// Start, in milliseconds.
    pub start_ms: u64,
    /// End, in milliseconds.
    pub end_ms: u64,
    /// The words.
    pub text: String,
}

/// What was said.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Transcript {
    /// The whole text.
    pub text: String,
    /// The language, when the provider tells.
    pub language: Option<String>,
    /// Length of the audio in milliseconds, when the provider tells.
    pub duration_ms: Option<u64>,
    /// Timed pieces, when the provider tells.
    pub segments: Vec<Segment>,
    /// The provider that transcribed.
    pub provider: String,
}

/// Sample rate of realtime audio: raw 16-bit mono PCM at 16 kHz.
pub const PCM_RATE: u32 = 16_000;

/// Realtime audio: pieces of raw PCM ([`PCM_RATE`], 16-bit, mono); the
/// recording ends when the sender is dropped.
pub type PcmStream = tokio::sync::mpsc::Receiver<Vec<u8>>;

/// Hears the text so far of a realtime transcription, partial words
/// included.
pub type PartialSink<'a> = &'a mut (dyn FnMut(&str) + Send);

/// A speech-to-text provider.
#[async_trait::async_trait]
pub trait SttProvider: Send + Sync {
    /// The provider's name.
    fn name(&self) -> &str;
    /// `Ok` when the provider can work here (key set, program found).
    fn ready(&self) -> Result<(), String>;
    /// Transcribe `request`.
    async fn transcribe(
        &self,
        http: &dyn DriverHttp,
        request: &SttRequest,
    ) -> Result<Transcript, String>;
    /// Whether [`Self::transcribe_stream`] reports words while audio is
    /// still arriving.
    fn streams(&self) -> bool {
        false
    }
    /// Transcribe `audio` as it arrives (`request` without audio), telling
    /// `partial` the text so far. Providers without a streaming interface
    /// wait for the whole recording and transcribe it at once.
    async fn transcribe_stream(
        &self,
        http: &dyn DriverHttp,
        request: &SttRequest,
        audio: PcmStream,
        partial: PartialSink<'_>,
    ) -> Result<Transcript, String> {
        let request = SttRequest {
            audio: super::realtime::collect_wav(audio).await,
            file_name: "audio.wav".into(),
            mime: "audio/wav".into(),
            ..request.clone()
        };
        let transcript = self.transcribe(http, &request).await?;
        partial(&transcript.text);
        Ok(transcript)
    }
}

fn millis(seconds: &Value) -> Option<u64> {
    seconds
        .as_f64()
        .filter(|value| *value >= 0.0)
        .map(|value| (value * 1000.0).round() as u64)
}

/// Read a transcription reply: OpenAI-style (`text`, `language`, `duration`,
/// `segments`), whisper.cpp (`transcription`, offsets in milliseconds) or a
/// word list (`words`, `language_code`).
pub fn parse_transcript(reply: &Value, provider: &str) -> Result<Transcript, String> {
    let mut segments: Vec<Segment> = reply["segments"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|segment| {
            Some(Segment {
                start_ms: millis(&segment["start"])?,
                end_ms: millis(&segment["end"])?,
                text: segment["text"].as_str()?.trim().to_string(),
            })
        })
        .collect();
    if let Some(pieces) = reply["transcription"].as_array() {
        segments = pieces
            .iter()
            .filter_map(|piece| {
                Some(Segment {
                    start_ms: piece["offsets"]["from"].as_u64()?,
                    end_ms: piece["offsets"]["to"].as_u64()?,
                    text: piece["text"].as_str()?.trim().to_string(),
                })
            })
            .collect();
    }
    let text = match reply["text"].as_str() {
        Some(text) => text.trim().to_string(),
        None if !segments.is_empty() => segments
            .iter()
            .map(|segment| segment.text.as_str())
            .collect::<Vec<_>>()
            .join(" "),
        None => {
            let reason = reply["error"]["message"]
                .as_str()
                .or(reply["error"].as_str())
                .or(reply["detail"].as_str())
                .unwrap_or("the reply has no text");
            return Err(format!("transcription failed: {reason}"));
        }
    };
    let language = reply["language"]
        .as_str()
        .or(reply["language_code"].as_str())
        .or(reply["result"]["language"].as_str())
        .map(str::to_string);
    Ok(Transcript {
        text,
        language,
        duration_ms: millis(&reply["duration"])
            .or_else(|| segments.last().map(|segment| segment.end_ms)),
        segments,
        provider: provider.to_string(),
    })
}

/// The cloud services, by request shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Cloud {
    Groq,
    OpenAi,
    DeepInfra,
    Compatible,
    Mistral,
    Xai,
    ElevenLabs,
}

impl Cloud {
    pub(super) fn of(kind: &str) -> Option<Self> {
        Some(match kind {
            "groq" => Self::Groq,
            "openai" => Self::OpenAi,
            "deepinfra" => Self::DeepInfra,
            "openai-compatible" | "openai_compatible" => Self::Compatible,
            "mistral" => Self::Mistral,
            "xai" => Self::Xai,
            "elevenlabs" => Self::ElevenLabs,
            _ => return None,
        })
    }

    /// Default endpoint, key variables and model.
    fn defaults(self) -> (&'static str, &'static [&'static str], &'static str) {
        match self {
            Self::Groq => (
                "https://api.groq.com/openai/v1",
                &["GROQ_API_KEY"],
                "whisper-large-v3-turbo",
            ),
            Self::OpenAi => (
                "https://api.openai.com/v1",
                &["OPENAI_API_KEY"],
                "whisper-1",
            ),
            Self::DeepInfra => (
                "https://api.deepinfra.com/v1/openai",
                &["DEEPINFRA_API_KEY"],
                "openai/whisper-large-v3-turbo",
            ),
            Self::Compatible => ("http://127.0.0.1:8000/v1", &[], "whisper-1"),
            Self::Mistral => (
                "https://api.mistral.ai/v1",
                &["MISTRAL_API_KEY"],
                "voxtral-mini-latest",
            ),
            Self::Xai => (
                "https://api.x.ai/v1",
                &["XAI_API_KEY"],
                "grok-voice-transcribe-2.0",
            ),
            Self::ElevenLabs => (
                "https://api.elevenlabs.io/v1",
                &["ELEVENLABS_API_KEY"],
                "scribe_v2",
            ),
        }
    }
}

/// A cloud speech-to-text service.
pub(super) struct CloudStt {
    pub name: String,
    pub cloud: Cloud,
    pub settings: ProviderSettings,
    pub timeout: Duration,
}

impl CloudStt {
    fn keyless(&self) -> bool {
        self.settings.api_key_env.is_none() && self.cloud.defaults().1.is_empty()
    }
}

#[async_trait::async_trait]
impl SttProvider for CloudStt {
    fn name(&self) -> &str {
        &self.name
    }

    fn ready(&self) -> Result<(), String> {
        if self.keyless()
            || has_api_key(
                self.settings.api_key_env.as_deref(),
                self.cloud.defaults().1,
            )
        {
            return Ok(());
        }
        api_key(
            self.settings.api_key_env.as_deref(),
            self.cloud.defaults().1,
        )
        .map(|_| ())
    }

    async fn transcribe(
        &self,
        http: &dyn DriverHttp,
        request: &SttRequest,
    ) -> Result<Transcript, String> {
        let (endpoint, keys, model) = self.cloud.defaults();
        let endpoint = self.settings.endpoint_or(endpoint);
        let model = request.model.as_deref().unwrap_or(model);
        let key = if self.keyless() {
            None
        } else {
            Some(api_key(self.settings.api_key_env.as_deref(), keys)?)
        };
        let mut parts = vec![Part::file(
            "file",
            &request.file_name,
            &request.mime,
            request.audio.clone(),
        )];
        let language = request
            .language
            .as_deref()
            .filter(|language| !language.is_empty());
        let (path, model_field, language_field) = match self.cloud {
            Cloud::Xai => ("stt", "model", "language"),
            Cloud::ElevenLabs => ("speech-to-text", "model_id", "language_code"),
            _ => ("audio/transcriptions", "model", "language"),
        };
        parts.push(Part::text(model_field, model));
        if let Some(language) = language {
            parts.push(Part::text(language_field, language));
        }
        if matches!(
            self.cloud,
            Cloud::Groq | Cloud::OpenAi | Cloud::DeepInfra | Cloud::Compatible
        ) {
            if let Some(prompt) = request
                .prompt
                .as_deref()
                .filter(|prompt| !prompt.is_empty())
            {
                parts.push(Part::text("prompt", prompt));
            }
            // Timed segments where the model has them; the newer
            // transcription models answer only plain JSON.
            let shape = self.settings.option("response_format").unwrap_or(
                if model.contains("transcribe") {
                    "json"
                } else {
                    "verbose_json"
                },
            );
            parts.push(Part::text("response_format", shape));
        }
        for (name, value) in &self.settings.options {
            if name != "response_format" {
                let text = value
                    .as_str()
                    .map_or_else(|| value.to_string(), str::to_string);
                parts.push(Part::text(name, &text));
            }
        }
        let mut outgoing = HttpRequest::new(Method::Post, format!("{endpoint}/{path}"))
            .body(Body::Multipart(parts))
            .timeout(self.timeout);
        if let Some(key) = &key {
            outgoing = if self.cloud == Cloud::ElevenLabs {
                outgoing.secret_header("xi-api-key", key, key)
            } else {
                outgoing.bearer(key)
            };
        }
        let response = send(http, outgoing).await?;
        // `response_format = "text"` answers the bare transcript.
        let reply = response
            .json()
            .unwrap_or_else(|_| serde_json::json!({"text": response.text()}));
        parse_transcript(&reply, &self.name)
    }
}

/// A local program: the `whisper` command, whisper.cpp or any command the
/// operator configured.
pub(super) struct CommandStt {
    pub name: String,
    pub kind: String,
    pub settings: ProviderSettings,
    pub timeout: Duration,
}

impl CommandStt {
    fn strings(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| (*part).to_string()).collect()
    }

    fn template(&self) -> Vec<String> {
        if !self.settings.stt_command.is_empty() {
            return self.settings.stt_command.clone();
        }
        match self.kind.as_str() {
            "whisper" => Self::strings(&[
                self.settings.binary.as_deref().unwrap_or("whisper"),
                "{input}",
                "--model",
                "{model}",
                "--output_format",
                "json",
                "--output_dir",
                "{output_dir}",
                "--language",
                "{language}",
            ]),
            "whisper_cpp" => {
                let binary = self.settings.binary.clone().unwrap_or_else(|| {
                    ["whisper-cli", "whisper-cpp", "main"]
                        .into_iter()
                        .find(|name| command::find_program(name).is_some())
                        .unwrap_or("whisper-cli")
                        .to_string()
                });
                Self::strings(&[
                    &binary,
                    "-m",
                    "{model}",
                    "-f",
                    "{input}",
                    "-oj",
                    "-of",
                    "{output_base}",
                    "-l",
                    "{language}",
                ])
            }
            _ => Vec::new(),
        }
    }
}

#[async_trait::async_trait]
impl SttProvider for CommandStt {
    fn name(&self) -> &str {
        &self.name
    }

    fn ready(&self) -> Result<(), String> {
        let mut template = self.template();
        if template.is_empty() {
            template.clone_from(&self.settings.stt_stream_command);
        }
        let program = template
            .first()
            .ok_or_else(|| format!("[voice.providers.{}] has no stt_command", self.name))?;
        command::find_program(program)
            .ok_or_else(|| format!("program '{program}' was not found"))?;
        if self.kind == "whisper_cpp" && self.settings.stt_command.is_empty() {
            let model = self.settings.model_path.as_deref().ok_or_else(|| {
                format!(
                    "[voice.providers.{}] needs model_path (a ggml model file)",
                    self.name
                )
            })?;
            if !std::path::Path::new(model).is_file() {
                return Err(format!("model file {model} was not found"));
            }
        }
        Ok(())
    }

    fn streams(&self) -> bool {
        !self.settings.stt_stream_command.is_empty()
    }

    async fn transcribe_stream(
        &self,
        http: &dyn DriverHttp,
        request: &SttRequest,
        mut audio: PcmStream,
        partial: PartialSink<'_>,
    ) -> Result<Transcript, String> {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        if !self.streams() {
            let request = SttRequest {
                audio: super::realtime::collect_wav(audio).await,
                file_name: "audio.wav".into(),
                mime: "audio/wav".into(),
                ..request.clone()
            };
            let transcript = self.transcribe(http, &request).await?;
            partial(&transcript.text);
            return Ok(transcript);
        }
        let model = request
            .model
            .clone()
            .or_else(|| self.settings.model_path.clone())
            .or_else(|| self.settings.stt_model.clone())
            .unwrap_or_default();
        let argv = command::expand(
            &self.settings.stt_stream_command,
            &[
                ("model", &model),
                ("language", request.language.as_deref().unwrap_or_default()),
            ],
        )?;
        let mut child = tokio::process::Command::new(&argv[0])
            .args(&argv[1..])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| format!("cannot run {}: {error}", argv[0]))?;
        let mut stdin = child.stdin.take().ok_or("the engine has no input")?;
        let stdout = child.stdout.take().ok_or("the engine has no output")?;
        let feed = async move {
            while let Some(piece) = audio.recv().await {
                if stdin.write_all(&piece).await.is_err() {
                    return;
                }
            }
            let _ = stdin.shutdown().await;
        };
        let listen = async {
            let mut lines = tokio::io::BufReader::new(stdout).lines();
            let mut finals: Vec<String> = Vec::new();
            while let Some(line) = lines
                .next_line()
                .await
                .map_err(|error| format!("{}: {error}", argv[0]))?
            {
                let line = line.trim();
                let mut shown = finals.clone();
                match line.strip_prefix("partial:") {
                    Some(words) if !words.trim().is_empty() => shown.push(words.trim().into()),
                    Some(_) => continue,
                    None if line.is_empty() => continue,
                    None => {
                        finals.push(line.to_string());
                        shown = finals.clone();
                    }
                }
                partial(&shown.join(" "));
            }
            Ok::<_, String>(finals.join(" "))
        };
        let run = async {
            let (_, text) = tokio::join!(feed, listen);
            let text = text?;
            let status = child
                .wait()
                .await
                .map_err(|error| format!("{}: {error}", argv[0]))?;
            if !status.success() && text.is_empty() {
                return Err(format!("{} failed ({status})", argv[0]));
            }
            Ok(text)
        };
        let text = tokio::time::timeout(self.timeout, run)
            .await
            .map_err(|_| format!("{} timed out", argv[0]))??;
        Ok(Transcript {
            text,
            language: request.language.clone(),
            provider: self.name.clone(),
            ..Transcript::default()
        })
    }

    async fn transcribe(
        &self,
        _http: &dyn DriverHttp,
        request: &SttRequest,
    ) -> Result<Transcript, String> {
        self.ready()?;
        let scratch = Scratch::new()?;
        let extension = request
            .file_name
            .rsplit('.')
            .next()
            .filter(|e| e.len() <= 5)
            .unwrap_or("wav");
        let mut input = scratch.file(&format!("audio.{extension}"));
        tokio::fs::write(&input, &request.audio)
            .await
            .map_err(|error| format!("cannot write the audio: {error}"))?;
        if !self.settings.convert_command.is_empty() {
            let converted = scratch.file("converted.wav");
            let argv = command::expand(
                &self.settings.convert_command,
                &[("input", &input), ("output", &converted)],
            )?;
            command::run(&argv, None, self.timeout).await?;
            input = converted;
        }
        let output_dir = scratch.file("out");
        tokio::fs::create_dir_all(&output_dir)
            .await
            .map_err(|error| format!("cannot create the output directory: {error}"))?;
        let output_base = format!("{output_dir}/transcript");
        let model = request
            .model
            .clone()
            .or_else(|| self.settings.model_path.clone())
            .or_else(|| self.settings.stt_model.clone())
            .unwrap_or_else(|| {
                if self.kind == "whisper" {
                    "base".into()
                } else {
                    String::new()
                }
            });
        let argv = command::expand(
            &self.template(),
            &[
                ("input", &input),
                ("output_dir", &output_dir),
                ("output_base", &output_base),
                ("model", &model),
                ("language", request.language.as_deref().unwrap_or_default()),
                ("prompt", request.prompt.as_deref().unwrap_or_default()),
            ],
        )?;
        let ran = command::run(&argv, None, self.timeout).await?;
        // A result file wins (JSON before text); otherwise what was printed.
        let mut files: Vec<_> = std::fs::read_dir(&output_dir)
            .map(|entries| entries.flatten().map(|entry| entry.path()).collect())
            .unwrap_or_default();
        files.sort_by_key(|path| path.extension().is_none_or(|extension| extension != "json"));
        let written = files
            .iter()
            .find(|path| path.extension().is_some_and(|e| e == "json" || e == "txt"))
            .and_then(|path| std::fs::read(path).ok());
        let raw = written.unwrap_or(ran.stdout);
        let text = String::from_utf8_lossy(&raw);
        match serde_json::from_str::<Value>(text.trim()) {
            Ok(reply) if reply.is_object() => parse_transcript(&reply, &self.name),
            _ if text.trim().is_empty() => Err(format!("{} wrote no transcript", argv[0])),
            _ => Ok(Transcript {
                text: text.trim().to_string(),
                language: request.language.clone(),
                provider: self.name.clone(),
                ..Transcript::default()
            }),
        }
    }
}

/// A shared provider (a voice plugin's) is a provider.
#[async_trait::async_trait]
impl SttProvider for std::sync::Arc<dyn SttProvider> {
    fn name(&self) -> &str {
        (**self).name()
    }

    fn ready(&self) -> Result<(), String> {
        (**self).ready()
    }

    fn streams(&self) -> bool {
        (**self).streams()
    }

    async fn transcribe(
        &self,
        http: &dyn DriverHttp,
        request: &SttRequest,
    ) -> Result<Transcript, String> {
        (**self).transcribe(http, request).await
    }

    async fn transcribe_stream(
        &self,
        http: &dyn DriverHttp,
        request: &SttRequest,
        audio: PcmStream,
        partial: PartialSink<'_>,
    ) -> Result<Transcript, String> {
        (**self)
            .transcribe_stream(http, request, audio, partial)
            .await
    }
}
