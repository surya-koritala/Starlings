//! Voice providers served by plugins: a plugin with a `[voice]` section
//! answers `starlings/voice/speak` and/or `starlings/voice/transcribe`, and
//! is selected with `[voice.tts] provider = "plugin:<name>"` or `[voice.stt]
//! provider = "plugin:<name>"`. [`register`] makes the enabled ones known
//! to the kernel's sound driver.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use kernel::drivers::sound::{
    self, Audio, SttProvider, SttRequest, Transcript, TtsProvider, TtsRequest,
};
use kernel::drivers::DriverHttp;
use serde_json::{json, Value};

use crate::host::PluginChannel;
use crate::manifest::{PluginManifest, VoiceSpec};

/// Text to speech and speech to text of one plugin's program.
pub struct PluginVoice {
    name: String,
    spec: VoiceSpec,
    channel: Arc<dyn PluginChannel>,
}

impl PluginVoice {
    /// The voice of plugin `manifest` reached through `channel`; `None`
    /// when the manifest has no `[voice]` section.
    pub fn new(manifest: &PluginManifest, channel: Arc<dyn PluginChannel>) -> Option<Self> {
        Some(Self {
            name: format!("{}{}", sound::PLUGIN_PREFIX, manifest.name),
            spec: manifest.voice.clone()?,
            channel,
        })
    }

    async fn request(&self, method: &str, params: Value) -> Result<Value, String> {
        self.channel
            .request(
                method,
                params,
                Some(Duration::from_secs(self.spec.timeout_secs.max(1))),
            )
            .await
            .map_err(|error| format!("{}: {error}", self.name))
    }
}

fn base64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

#[async_trait::async_trait]
impl TtsProvider for PluginVoice {
    fn name(&self) -> &str {
        &self.name
    }

    fn ready(&self) -> Result<(), String> {
        Ok(())
    }

    fn max_chars(&self) -> usize {
        self.spec.max_chars.max(1)
    }

    async fn synthesize(
        &self,
        _http: &dyn DriverHttp,
        request: &TtsRequest,
    ) -> Result<Audio, String> {
        let reply = self
            .request(
                "starlings/voice/speak",
                json!({
                    "text": request.text,
                    "voice": request.voice,
                    "model": request.model,
                    "format": request.format,
                    "speed_percent": request.speed_percent,
                }),
            )
            .await?;
        let bytes = reply["audio"]
            .as_str()
            .and_then(|data| base64().decode(data).ok())
            .filter(|bytes| !bytes.is_empty())
            .ok_or_else(|| format!("{} returned no audio", self.name))?;
        Ok(Audio::new(bytes, reply["format"].as_str().unwrap_or("wav")))
    }
}

#[async_trait::async_trait]
impl SttProvider for PluginVoice {
    fn name(&self) -> &str {
        &self.name
    }

    fn ready(&self) -> Result<(), String> {
        Ok(())
    }

    async fn transcribe(
        &self,
        _http: &dyn DriverHttp,
        request: &SttRequest,
    ) -> Result<Transcript, String> {
        let reply = self
            .request(
                "starlings/voice/transcribe",
                json!({
                    "audio": base64().encode(&request.audio),
                    "file_name": request.file_name,
                    "mime": request.mime,
                    "model": request.model,
                    "language": request.language,
                    "prompt": request.prompt,
                }),
            )
            .await?;
        sound::stt::parse_transcript(&reply, &self.name)
    }
}

/// Make the voice of every plugin among `manifests` selectable as
/// `plugin:<name>`; `channel` opens the channel to a plugin's program.
/// Returns the problems, one line each.
pub fn register<'a>(
    manifests: impl IntoIterator<Item = &'a PluginManifest>,
    channel: impl Fn(&str) -> Result<Arc<dyn PluginChannel>, String>,
) -> Vec<String> {
    let mut problems = Vec::new();
    for manifest in manifests {
        let Some(spec) = &manifest.voice else {
            continue;
        };
        match channel(&manifest.name) {
            Ok(channel) => {
                let Some(voice) = PluginVoice::new(manifest, channel).map(Arc::new) else {
                    continue;
                };
                let tts = spec.tts.then(|| Arc::clone(&voice) as Arc<dyn TtsProvider>);
                let stt = spec.stt.then_some(voice as Arc<dyn SttProvider>);
                sound::register_external(&manifest.name, tts, stt);
            }
            Err(error) => problems.push(format!("voice plugin {}: {error}", manifest.name)),
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::example::LocalChannel;
    use kernel::drivers::sound::VoiceSettings;
    use kernel::drivers::DirectHttp;

    fn manifest(voice: &str) -> PluginManifest {
        PluginManifest::parse(&format!(
            "name = \"speaker\"\nversion = \"1.0.0\"\n[run]\ncommand = \"speaker\"\n[voice]\n{voice}"
        ))
        .unwrap()
    }

    #[tokio::test]
    async fn a_voice_plugin_speaks_and_transcribes_through_its_channel() {
        let problems = register([&manifest("")], |_| {
            Ok(Arc::new(LocalChannel::default()) as Arc<dyn PluginChannel>)
        });
        assert!(problems.is_empty(), "{problems:?}");
        let mut voice = VoiceSettings::default();
        voice.tts.provider = Some("plugin:speaker".into());
        voice.stt.provider = Some("plugin:speaker".into());
        let (audio, provider) = sound::speak(
            &voice,
            &DirectHttp,
            "Hello **there**",
            &sound::SpeakOptions::default(),
            false,
        )
        .await
        .unwrap();
        assert_eq!(provider, "plugin:speaker");
        assert_eq!(audio.format, "wav");
        let transcript = sound::transcribe(
            &voice,
            &DirectHttp,
            &audio.bytes,
            "reply.wav",
            &sound::TranscribeOptions::default(),
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            transcript.text, "Hello there",
            "the example plugin reads its own tone back"
        );
        assert_eq!(transcript.provider, "plugin:speaker");
    }

    #[tokio::test]
    async fn a_voice_plugin_serves_only_what_it_declares() {
        let mut stt_only = manifest("tts = false");
        stt_only.name = "listener".into();
        register([&stt_only], |_| {
            Ok(Arc::new(LocalChannel::default()) as Arc<dyn PluginChannel>)
        });
        let voice = VoiceSettings::default();
        assert!(sound::select_tts(&voice, Some("plugin:listener"), false)
            .err()
            .unwrap()
            .contains("does not serve text to speech"));
        assert!(sound::select_stt(&voice, Some("plugin:listener")).is_ok());
        let failed = register([&manifest("")], |_| Err("not running".into()));
        assert_eq!(failed, ["voice plugin speaker: not running"]);
        assert!(PluginManifest::parse(
            "name = \"x\"\nversion = \"1.0.0\"\n[run]\ncommand = \"x\"\n[voice]\ntts = false\nstt = false\n"
        )
        .is_err());
    }
}
