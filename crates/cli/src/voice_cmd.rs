//! `/voice`: voice mode of the interactive chat. A spoken message is
//! recorded with the operator's recorder (`[voice] record_command`, else
//! sox, ffmpeg or arecord), transcribed by the `[voice.stt]` provider and
//! sent as a turn; replies are spoken with the `[voice.tts]` provider and
//! played (`[voice] play_command`, else afplay, ffplay, mpv, paplay or
//! aplay). Everything runs as the local operator, outside any agent.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use kernel::drivers::sound::{self, command, wake, Audio, VoiceSettings};
use kernel::drivers::DirectHttp;

/// Usage line of `/voice`.
pub const SLASH_USAGE: &str = "/voice [on|off|status|talk|wake]";

/// The chat's voice mode.
#[derive(Debug, Default)]
pub struct VoiceMode {
    on: AtomicBool,
    /// The turn now running was spoken (for `auto_tts = "voice_only"`).
    spoke: AtomicBool,
}

impl VoiceMode {
    /// Whether voice mode is on.
    pub fn is_on(&self) -> bool {
        self.on.load(Ordering::SeqCst)
    }

    /// Whether the reply of the turn that just ended is spoken; resets the
    /// spoken-input mark.
    pub fn speaks(&self, voice: &VoiceSettings) -> bool {
        let spoke = self.spoke.swap(false, Ordering::SeqCst);
        voice.enabled
            && ((self.is_on() && voice.speak_replies) || sound::speaks_reply(voice, spoke))
    }

    /// Speak `text` in the background when [`Self::speaks`] says so.
    pub fn reply(&self, voice: &VoiceSettings, text: &str) {
        if text.trim().is_empty() || !self.speaks(voice) {
            return;
        }
        let (voice, text) = (voice.clone(), text.to_string());
        tokio::spawn(async move {
            if let Err(error) = say(&voice, &text).await {
                tracing::warn!(%error, "reply not spoken");
            }
        });
    }
}

/// Speak `text` and play it: piece by piece while later pieces are still
/// being made with `[voice.tts] streaming`, else as one file.
pub async fn say(voice: &VoiceSettings, text: &str) -> Result<(), String> {
    let options = sound::SpeakOptions::default();
    if !voice.tts.streaming {
        let (audio, _) = sound::speak(voice, &DirectHttp, text, &options, false).await?;
        return play(voice, &audio).await;
    }
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel::<Audio>();
    let producer = async move {
        let mut sink = |audio: Audio| {
            let _ = sender.send(audio);
        };
        sound::speak_stream(voice, &DirectHttp, text, &options, false, &mut sink).await
    };
    let player = async {
        let mut result = Ok(());
        while let Some(audio) = receiver.recv().await {
            if result.is_ok() {
                result = play(voice, &audio).await;
            }
        }
        result
    };
    let (spoken, played) = tokio::join!(producer, player);
    spoken.map(|_| ())?;
    played
}

fn strings(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| (*part).to_string()).collect()
}

/// The recorder: `[voice] record_command`, else the first one installed.
pub fn recorder(voice: &VoiceSettings) -> Result<Vec<String>, String> {
    if !voice.record_command.is_empty() {
        return Ok(voice.record_command.clone());
    }
    let silence = voice.record_stop != "fixed";
    if command::find_program("rec").is_some() {
        let mut argv = strings(&["rec", "-q", "-c", "1", "-r", "16000", "{output}"]);
        if silence {
            argv.extend(strings(&[
                "silence",
                "1",
                "0.1",
                "1%",
                "1",
                "{silence}",
                "1%",
            ]));
        }
        argv.extend(strings(&["trim", "0", "{seconds}"]));
        return Ok(argv);
    }
    if voice.record_stop == "silence" {
        return Err("stopping at silence needs sox (`rec`), or set [voice] record_command".into());
    }
    if command::find_program("ffmpeg").is_some() {
        let input: &[&str] = if cfg!(target_os = "macos") {
            &["-f", "avfoundation", "-i", ":0"]
        } else {
            &["-f", "pulse", "-i", "default"]
        };
        let mut argv = strings(&["ffmpeg", "-loglevel", "error"]);
        argv.extend(strings(input));
        argv.extend(strings(&[
            "-t",
            "{seconds}",
            "-ac",
            "1",
            "-ar",
            "16000",
            "-y",
            "{output}",
        ]));
        return Ok(argv);
    }
    if command::find_program("arecord").is_some() {
        return Ok(strings(&[
            "arecord",
            "-q",
            "-f",
            "S16_LE",
            "-r",
            "16000",
            "-c",
            "1",
            "-d",
            "{seconds}",
            "{output}",
        ]));
    }
    Err("no recorder found: install sox (`rec`) or ffmpeg, or set [voice] record_command".into())
}

/// The player for `format`: `[voice] play_command`, else the first one
/// installed that plays it.
pub fn player(voice: &VoiceSettings, format: &str) -> Result<Vec<String>, String> {
    if !voice.play_command.is_empty() {
        return Ok(voice.play_command.clone());
    }
    let wav = format == "wav";
    let known: [(&str, &[&str], bool); 5] = [
        ("afplay", &["afplay", "{input}"], true),
        (
            "ffplay",
            &[
                "ffplay",
                "-nodisp",
                "-autoexit",
                "-loglevel",
                "quiet",
                "{input}",
            ],
            true,
        ),
        (
            "mpv",
            &["mpv", "--no-video", "--really-quiet", "{input}"],
            true,
        ),
        ("paplay", &["paplay", "{input}"], wav),
        ("aplay", &["aplay", "-q", "{input}"], wav),
    ];
    known
        .iter()
        .find(|(program, _, plays)| *plays && command::find_program(program).is_some())
        .map(|(_, argv, _)| strings(argv))
        .ok_or_else(|| {
            "no audio player found: install ffmpeg (ffplay) or mpv, or set [voice] play_command"
                .into()
        })
}

/// Play `audio` and wait until it has been played.
pub async fn play(voice: &VoiceSettings, audio: &Audio) -> Result<(), String> {
    let template = player(voice, &audio.format)?;
    let scratch = command::Scratch::new()?;
    let input = scratch.file(&format!("speech.{}", audio.extension()));
    tokio::fs::write(&input, &audio.bytes)
        .await
        .map_err(|error| format!("cannot write the audio: {error}"))?;
    let argv = command::expand(&template, &[("input", &input)])?;
    let length = Duration::from_millis(audio.duration_ms().unwrap_or(0));
    command::run(
        &argv,
        None,
        length + Duration::from_secs(voice.command_timeout_seconds.max(1)),
    )
    .await
    .map(|_| ())
}

/// Record from the microphone for at most `seconds`; returns WAV bytes.
pub async fn record(voice: &VoiceSettings, seconds: u64) -> Result<Vec<u8>, String> {
    let template = recorder(voice)?;
    let scratch = command::Scratch::new()?;
    let output = scratch.file("recording.wav");
    let argv = command::expand(
        &template,
        &[
            ("output", &output),
            ("seconds", &seconds.max(1).to_string()),
            ("silence", &voice.silence_seconds.max(1).to_string()),
        ],
    )?;
    command::run(&argv, None, Duration::from_secs(seconds.max(1) + 30)).await?;
    let bytes = tokio::fs::read(&output)
        .await
        .map_err(|_| format!("{} recorded nothing", argv[0]))?;
    if bytes.len() <= 44 {
        return Err("the recording is empty".into());
    }
    Ok(bytes)
}

async fn hear(voice: &VoiceSettings, seconds: u64) -> Result<String, String> {
    let recording = record(voice, seconds).await?;
    let transcript = sound::transcribe(
        voice,
        &DirectHttp,
        &recording,
        "recording.wav",
        &sound::TranscribeOptions::default(),
        None,
    )
    .await?;
    Ok(transcript.text.trim().to_string())
}

/// Wait for the wake word, then return what was said after it (in the same
/// breath, or in a new recording).
async fn wait_for_wake(voice: &VoiceSettings) -> Result<String, String> {
    let mut detector = wake::detector(&voice.wake_word)?;
    let started = Instant::now();
    let limit = Duration::from_secs(voice.wake_word.timeout_seconds);
    let woke = loop {
        if !limit.is_zero() && started.elapsed() > limit {
            return Err("the wake word was not heard in time".into());
        }
        if detector.listens() {
            match detector.wait().await? {
                Some(woke) => break woke,
                None => return Err("the wake word engine stopped".into()),
            }
        }
        let heard = hear(voice, voice.wake_word.window_seconds.max(1)).await;
        if let Some(woke) = heard.ok().and_then(|text| detector.feed(&text)) {
            break woke;
        }
    };
    if !woke.rest.trim().is_empty() {
        return Ok(woke.rest);
    }
    hear(voice, voice.record_seconds).await
}

/// What `/voice` shows and the text to send as a turn, if any.
pub async fn slash(
    mode: &VoiceMode,
    voice: &VoiceSettings,
    argument: &str,
) -> (Vec<String>, Option<String>) {
    let lines = |text: String| (text.lines().map(str::to_string).collect(), None);
    if !voice.enabled {
        return lines("Voice is off: set `[voice] enabled = true` in the configuration.".into());
    }
    let spoken = |result: Result<String, String>| match result {
        Ok(text) if text.is_empty() => lines("Heard nothing.".into()),
        Ok(text) => {
            mode.spoke.store(true, Ordering::SeqCst);
            (vec![format!("Heard: {text}")], Some(text))
        }
        Err(error) => lines(format!("Voice input failed: {error}")),
    };
    match argument.trim() {
        "on" => {
            mode.on.store(true, Ordering::SeqCst);
            lines("Voice mode on: replies are spoken; /voice records a message.".into())
        }
        "off" => {
            mode.on.store(false, Ordering::SeqCst);
            lines("Voice mode off.".into())
        }
        "status" => lines(status(mode, voice)),
        "" | "talk" => spoken(hear(voice, voice.record_seconds).await),
        "wake" => spoken(wait_for_wake(voice).await),
        _ => lines(format!("Use: {SLASH_USAGE}")),
    }
}

/// Voice mode, providers and devices.
pub fn status(mode: &VoiceMode, voice: &VoiceSettings) -> String {
    let named = |result: Result<String, String>| result.unwrap_or_else(|reason| reason);
    let program = |argv: Result<Vec<String>, String>| {
        named(argv.map(|argv| argv.first().cloned().unwrap_or_default()))
    };
    format!(
        "Voice mode: {}\nSpeech: {}\nTranscription: {}\nRecorder: {}\nPlayer: {}\nReplies spoken: auto_tts = {}, speak_replies = {}",
        if mode.is_on() { "on" } else { "off" },
        named(sound::select_tts(voice, None, false).map(|provider| provider.name().to_string())),
        named(sound::select_stt(voice, None).map(|provider| provider.name().to_string())),
        program(recorder(voice)),
        program(player(voice, "mp3")),
        voice.auto_tts,
        voice.speak_replies,
    )
}

/// `/voice` and `/wake` of the chat ([`crate::slash`]), on the chat's voice
/// mode.
pub struct VoiceExtension {
    pub mode: std::sync::Arc<VoiceMode>,
    pub voice: VoiceSettings,
}

#[async_trait::async_trait]
impl crate::slash::ext::Extension for VoiceExtension {
    async fn run(
        &self,
        request: crate::slash::ext::Request<'_>,
    ) -> Option<crate::slash::ext::Reply> {
        let argument = match (request.command, request.argument.trim()) {
            ("/voice", "tts") => "on",
            ("/voice", word) => word,
            ("/wake", "" | "on") => "wake",
            ("/wake", "status") => "status",
            ("/wake", "off") => {
                return Some(crate::slash::ext::Reply::text(
                    "The wake word is only listened for while /wake waits.",
                ))
            }
            _ => return None,
        };
        let (lines, turn) = slash(&self.mode, &self.voice, argument).await;
        Some(crate::slash::ext::Reply { lines, turn })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_are_spoken_in_voice_mode_or_after_a_spoken_message() {
        let mode = VoiceMode::default();
        let voice = VoiceSettings::default();
        assert!(!mode.speaks(&voice));
        mode.spoke.store(true, Ordering::SeqCst);
        assert!(mode.speaks(&voice), "auto_tts = voice_only");
        assert!(!mode.speaks(&voice), "the mark is used once");
        mode.on.store(true, Ordering::SeqCst);
        assert!(mode.speaks(&voice));
        let mut quiet = voice.clone();
        quiet.speak_replies = false;
        assert!(!mode.speaks(&quiet));
        quiet.enabled = false;
        mode.spoke.store(true, Ordering::SeqCst);
        assert!(!mode.speaks(&quiet));
    }

    #[test]
    fn configured_commands_win_over_detected_ones() {
        let voice = VoiceSettings {
            record_command: strings(&["my-rec", "{output}"]),
            play_command: strings(&["my-play", "{input}"]),
            ..VoiceSettings::default()
        };
        assert_eq!(recorder(&voice).unwrap()[0], "my-rec");
        assert_eq!(player(&voice, "opus").unwrap()[0], "my-play");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn talk_records_transcribes_and_sends_the_words() {
        let mut voice = VoiceSettings::default();
        let wav = sound::audio::wav_from_pcm(&[0u8; 3200], 16000, 1, 16);
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.wav");
        std::fs::write(&source, wav).unwrap();
        voice.record_command = strings(&["cp", source.to_str().unwrap(), "{output}"]);
        voice.providers.insert(
            "ears".into(),
            sound::ProviderSettings {
                kind: Some("command".into()),
                stt_command: strings(&["sh", "-c", "echo hey starlings what time is it"]),
                ..Default::default()
            },
        );
        voice.stt.provider = Some("ears".into());
        let mode = VoiceMode::default();
        let (lines, turn) = slash(&mode, &voice, "talk").await;
        assert_eq!(
            turn.as_deref(),
            Some("hey starlings what time is it"),
            "{lines:?}"
        );
        assert!(mode.spoke.load(Ordering::SeqCst));
        let (_, turn) = slash(&mode, &voice, "wake").await;
        assert_eq!(turn.as_deref(), Some("what time is it"));
        assert!(slash(&mode, &voice, "on").await.1.is_none() && mode.is_on());
        assert!(status(&mode, &voice).contains("Transcription: ears"));
        voice.enabled = false;
        assert!(slash(&mode, &voice, "talk").await.0[0].contains("off"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn spoken_replies_are_played_piece_by_piece() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("played");
        let mut voice = VoiceSettings {
            play_command: strings(&[
                "sh",
                "-c",
                "cat \"$1\" >> \"$2\"",
                "sh",
                "{input}",
                log.to_str().unwrap(),
            ]),
            ..VoiceSettings::default()
        };
        voice.providers.insert(
            "mouth".into(),
            sound::ProviderSettings {
                kind: Some("command".into()),
                tts_command: strings(&["sh", "-c", "cat > \"$1\"", "sh", "{output}"]),
                ..Default::default()
            },
        );
        voice.tts.provider = Some("mouth".into());
        say(&voice, "First. Second one.").await.unwrap();
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "First.Second one.");
    }
}
