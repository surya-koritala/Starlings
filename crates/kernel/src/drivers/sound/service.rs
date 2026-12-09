//! The speech service of user-space callers that handle voice notes (the
//! messaging gateway): transcribe what arrives, speak what goes out, with
//! the `[voice]` settings and the operator's transport.

use super::VoiceSettings;
use super::{audio, speak, speaks_reply, transcribe, Audio, SpeakOptions, TranscribeOptions};
use crate::drivers::{DirectHttp, DriverHttp};
use std::sync::Arc;

/// Speech to text and text to speech for one client, built from `[voice]`.
#[derive(Clone)]
pub struct SpeechService {
    voice: VoiceSettings,
    http: Arc<dyn DriverHttp>,
}

impl std::fmt::Debug for SpeechService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SpeechService")
            .field("tts", &self.voice.tts.provider)
            .field("stt", &self.voice.stt.provider)
            .finish_non_exhaustive()
    }
}

impl SpeechService {
    /// The service of `voice`, reaching services directly (no sandbox: the
    /// caller is the operator's own process).
    pub fn new(voice: VoiceSettings) -> Self {
        Self::with_http(voice, Arc::new(DirectHttp))
    }

    /// The service of `voice` over `http`.
    pub fn with_http(voice: VoiceSettings, http: Arc<dyn DriverHttp>) -> Self {
        Self { voice, http }
    }

    /// The settings it was built from.
    pub fn settings(&self) -> &VoiceSettings {
        &self.voice
    }

    /// Whether voice notes are transcribed (`[voice] enabled` and
    /// `voice_messages`).
    pub fn transcribes(&self) -> bool {
        self.voice.enabled && self.voice.voice_messages
    }

    /// Whether a reply is also spoken (`[voice] auto_tts`): `person_spoke`
    /// says whether the message it answers was a voice note.
    pub fn speaks(&self, person_spoke: bool) -> bool {
        speaks_reply(&self.voice, person_spoke)
    }

    /// The words of an audio file. `file_name` tells the format; without an
    /// audio extension `mime` does.
    pub async fn transcribe(
        &self,
        bytes: &[u8],
        file_name: &str,
        mime: &str,
    ) -> Result<String, String> {
        if !self.transcribes() {
            return Err("voice notes are not transcribed ([voice] voice_messages = false)".into());
        }
        let name = if super::is_audio_name(file_name) || mime.trim().is_empty() {
            file_name.to_string()
        } else {
            audio::file_name_for(mime)
        };
        let transcript = transcribe(
            &self.voice,
            self.http.as_ref(),
            bytes,
            &name,
            &TranscribeOptions::default(),
            None,
        )
        .await?;
        Ok(transcript.text.trim().to_string())
    }

    /// `text` spoken (markup removed) with the `[voice.tts]` provider.
    pub async fn speak(&self, text: &str) -> Result<Audio, String> {
        if !self.voice.enabled {
            return Err("voice is off ([voice] enabled = false)".into());
        }
        let options = SpeakOptions::default();
        speak(&self.voice, self.http.as_ref(), text, &options, false)
            .await
            .map(|(audio, _)| audio)
    }
}
