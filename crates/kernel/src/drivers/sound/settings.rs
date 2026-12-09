//! `[voice]`: every setting of text to speech, speech to text, voice mode
//! and the wake word.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// `[voice]` table of `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VoiceSettings {
    /// Offer the voice tools and voice mode.
    pub enabled: bool,
    /// When a reply is also spoken: `off`, `voice_only` (when the person
    /// spoke) or `always`.
    pub auto_tts: String,
    /// Speak replies in the chat client's voice mode.
    pub speak_replies: bool,
    /// Transcribe voice messages that arrive through the messaging
    /// gateway and hand the text to the agent.
    pub voice_messages: bool,
    /// Command that records from the microphone (argv; `{output}`,
    /// `{seconds}`, `{silence}`). Empty: detected.
    pub record_command: Vec<String>,
    /// Command that plays an audio file (argv; `{input}`). Empty: detected.
    pub play_command: Vec<String>,
    /// How a detected recorder ends a recording: `auto` (at silence where
    /// the recorder can tell, else after `record_seconds`), `silence` or
    /// `fixed` (always `record_seconds`).
    pub record_stop: String,
    /// Longest recording, in seconds.
    pub record_seconds: u64,
    /// Seconds of silence that end a recording (recorders that support it).
    pub silence_seconds: u64,
    /// Longest a local voice command may run, in seconds.
    pub command_timeout_seconds: u64,
    /// Longest one request to a voice service may take, in seconds.
    pub request_timeout_seconds: u64,
    /// `[voice.tts]`.
    pub tts: TtsSettings,
    /// `[voice.stt]`.
    pub stt: SttSettings,
    /// `[voice.wake_word]`.
    pub wake_word: WakeWordSettings,
    /// `[voice.providers.<name>]`: overrides of a built-in provider, or a
    /// new provider of some `kind`.
    pub providers: BTreeMap<String, ProviderSettings>,
}

impl Default for VoiceSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            auto_tts: "voice_only".into(),
            speak_replies: true,
            voice_messages: true,
            record_command: Vec::new(),
            play_command: Vec::new(),
            record_stop: "auto".into(),
            record_seconds: 120,
            silence_seconds: 2,
            command_timeout_seconds: 300,
            request_timeout_seconds: 120,
            tts: TtsSettings::default(),
            stt: SttSettings::default(),
            wake_word: WakeWordSettings::default(),
            providers: BTreeMap::new(),
        }
    }
}

impl VoiceSettings {
    /// Whether nothing is set (the table is then left out when saving).
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }

    /// The table of provider `name` (defaults when there is none).
    pub fn provider(&self, name: &str) -> ProviderSettings {
        self.providers.get(name).cloned().unwrap_or_default()
    }

    /// The kind of provider `name`: its table's `kind`, else the name.
    pub fn kind(&self, name: &str) -> String {
        self.providers
            .get(name)
            .and_then(|table| table.kind.clone())
            .unwrap_or_else(|| name.to_string())
    }
}

/// `[voice.tts]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TtsSettings {
    /// Provider name. Unset: the first that can work.
    pub provider: Option<String>,
    /// Voice name or id.
    pub voice: Option<String>,
    /// Model.
    pub model: Option<String>,
    /// Audio format: `mp3`, `wav`, `opus`, `flac`, `aac` or `pcm`.
    pub format: Option<String>,
    /// Speaking speed in percent of normal.
    pub speed_percent: u32,
    /// Synthesize sentence by sentence and deliver audio as it is ready.
    pub streaming: bool,
    /// Longest text spoken, in characters; the rest is cut. 0: no limit.
    pub max_text_length: usize,
    /// Longest text of one request, in characters. 0: the provider's.
    pub chunk_chars: usize,
    /// Longest text of one streamed piece, in characters.
    pub stream_chunk_chars: usize,
}

impl Default for TtsSettings {
    fn default() -> Self {
        Self {
            provider: None,
            voice: None,
            model: None,
            format: None,
            speed_percent: 100,
            streaming: true,
            max_text_length: 0,
            chunk_chars: 0,
            stream_chunk_chars: 400,
        }
    }
}

/// `[voice.stt]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SttSettings {
    /// Provider name. Unset: the first that can work.
    pub provider: Option<String>,
    /// Model.
    pub model: Option<String>,
    /// Language code (`en`, `de` …). Unset: detected.
    pub language: Option<String>,
    /// Text that primes the transcription (names, jargon).
    pub prompt: Option<String>,
    /// Transcribe long audio in segments and report partial text.
    pub streaming: bool,
    /// Length of one segment, in seconds.
    pub segment_seconds: u64,
    /// Largest audio file taken, in bytes. 0: no limit.
    pub max_file_bytes: usize,
}

impl Default for SttSettings {
    fn default() -> Self {
        Self {
            provider: None,
            model: None,
            language: None,
            prompt: None,
            streaming: true,
            segment_seconds: 30,
            max_file_bytes: 0,
        }
    }
}

/// `[voice.wake_word]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WakeWordSettings {
    /// Allow waiting for the wake word (`/voice wake`).
    pub enabled: bool,
    /// `transcript` (a phrase heard in transcribed speech) or `command`
    /// (an engine program that prints a line when it fires).
    pub engine: String,
    /// Phrases that wake the agent (transcript engine).
    pub phrases: Vec<String>,
    /// The engine program (argv).
    pub command: Vec<String>,
    /// Text a line of the engine must contain to count. Empty: any line.
    pub match_text: String,
    /// Length of one listening window of the transcript engine, in seconds.
    pub window_seconds: u64,
    /// Longest wait for the wake word, in seconds. 0: no limit.
    pub timeout_seconds: u64,
}

impl Default for WakeWordSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            engine: "transcript".into(),
            phrases: vec!["hey starlings".into()],
            command: Vec::new(),
            match_text: String::new(),
            window_seconds: 3,
            timeout_seconds: 0,
        }
    }
}

/// `[voice.providers.<name>]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProviderSettings {
    /// Whether the provider may be used.
    pub enabled: bool,
    /// What the provider speaks: a built-in name (`openai`, `elevenlabs`,
    /// `command` …). Unset: the table's own name.
    pub kind: Option<String>,
    /// Service address.
    pub endpoint: Option<String>,
    /// Environment variable that holds the API key.
    pub api_key_env: Option<String>,
    /// Text-to-speech model.
    pub model: Option<String>,
    /// Voice name or id.
    pub voice: Option<String>,
    /// Audio format the provider produces.
    pub format: Option<String>,
    /// Speech-to-text model.
    pub stt_model: Option<String>,
    /// Language code.
    pub language: Option<String>,
    /// Program of a local provider.
    pub binary: Option<String>,
    /// Model file of a local provider.
    pub model_path: Option<String>,
    /// Text-to-speech command (argv).
    pub tts_command: Vec<String>,
    /// Speech-to-text command (argv).
    pub stt_command: Vec<String>,
    /// Command that converts audio before a local transcription (argv;
    /// `{input}`, `{output}`).
    pub convert_command: Vec<String>,
    /// Extra request fields or provider options.
    pub options: BTreeMap<String, Value>,
}

impl Default for ProviderSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            kind: None,
            endpoint: None,
            api_key_env: None,
            model: None,
            voice: None,
            format: None,
            stt_model: None,
            language: None,
            binary: None,
            model_path: None,
            tts_command: Vec::new(),
            stt_command: Vec::new(),
            convert_command: Vec::new(),
            options: BTreeMap::new(),
        }
    }
}

impl ProviderSettings {
    /// A text option.
    pub fn option(&self, name: &str) -> Option<&str> {
        self.options.get(name).and_then(Value::as_str)
    }

    /// The service address without a trailing slash, or `default`.
    pub fn endpoint_or(&self, default: &str) -> String {
        self.endpoint
            .as_deref()
            .filter(|endpoint| !endpoint.trim().is_empty())
            .unwrap_or(default)
            .trim()
            .trim_end_matches('/')
            .to_string()
    }
}
