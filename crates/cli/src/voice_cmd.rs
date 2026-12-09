//! `/voice`: voice mode of the interactive chat. A spoken message is
//! recorded with the operator's recorder (`[voice] record_command`, else
//! sox, ffmpeg or arecord), transcribed by the `[voice.stt]` provider and
//! sent as a turn; replies are spoken with the `[voice.tts]` provider and
//! played (`[voice] play_command`, else afplay, ffplay, mpv, paplay or
//! aplay). Everything runs as the local operator, outside any agent.
//!
//! Realtime (`streaming = "realtime"`): the microphone is streamed to the
//! provider by a recorder that writes raw PCM to its output (`[voice]
//! stream_record_command`, else sox, ffmpeg or arecord) and the words so
//! far are shown while speaking; speech is piped into a player that reads
//! its input as it arrives (`[voice] stream_play_command`, else ffplay or
//! mpv). `starlings voice` shows the setup and fetches wake word models.

use std::io::IsTerminal as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use kernel::drivers::sound::{self, command, wake, Audio, Streaming, VoiceSettings, PCM_RATE};
use kernel::drivers::DirectHttp;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

/// Usage line of `/voice`.
pub const SLASH_USAGE: &str = "/voice [on|off|status|talk|wake]";

/// The chat's voice mode.
#[derive(Debug, Default)]
pub struct VoiceMode {
    on: AtomicBool,
    /// The turn now running was spoken (for `auto_tts = "voice_only"`).
    spoke: AtomicBool,
    /// Where the words heard so far go while recording (the full-screen
    /// chat shows them); unset, they are written over one terminal line.
    partials: Mutex<Option<mpsc::UnboundedSender<String>>>,
    /// A partial line was written to the terminal.
    printed: AtomicBool,
}

impl VoiceMode {
    /// Send the words heard so far to `sender` (`None`: the terminal).
    pub fn show_partials_in(&self, sender: Option<mpsc::UnboundedSender<String>>) {
        *self
            .partials
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = sender;
    }

    fn partial(&self, text: &str) {
        let sender = self
            .partials
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        match sender {
            Some(sender) => {
                let _ = sender.send(text.to_string());
            }
            None if std::io::stderr().is_terminal() => {
                let shown = starlings_tui::chat::sanitize(text);
                eprint!("\r\x1b[2K… {shown}");
                self.printed.store(true, Ordering::SeqCst);
            }
            None => {}
        }
    }

    fn end_partials(&self) {
        if self.printed.swap(false, Ordering::SeqCst) {
            eprintln!();
        }
    }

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

/// Speak `text` and play it: as the service sends it with `[voice.tts]
/// streaming = "realtime"` (a provider that streams), piece by piece while
/// later pieces are still being made with `"sentences"`, else as one file.
pub async fn say(voice: &VoiceSettings, text: &str) -> Result<(), String> {
    let options = sound::SpeakOptions::default();
    if voice.tts.streaming == Streaming::Off {
        let (audio, _) = sound::speak(voice, &DirectHttp, text, &options, false).await?;
        return play(voice, &audio).await;
    }
    let live = voice.tts.streaming == Streaming::Realtime
        && sound::select_tts(voice, None, false).is_ok_and(|provider| provider.streams());
    let (sender, mut receiver) = mpsc::unbounded_channel::<Audio>();
    let producer = async move {
        let mut sink = |audio: Audio| {
            let _ = sender.send(audio);
        };
        sound::speak_stream(voice, &DirectHttp, text, &options, false, &mut sink).await
    };
    let player = async {
        if live {
            return play_live(voice, &mut receiver).await;
        }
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

/// Play pieces of one audio stream as they arrive: into a player that
/// reads its input, else (none found) the joined audio at the end.
async fn play_live(
    voice: &VoiceSettings,
    receiver: &mut mpsc::UnboundedReceiver<Audio>,
) -> Result<(), String> {
    let Some(first) = receiver.recv().await else {
        return Ok(());
    };
    let Ok(argv) = stream_player(voice, &first.format) else {
        let mut bytes = first.bytes;
        while let Some(audio) = receiver.recv().await {
            bytes.extend_from_slice(&audio.bytes);
        }
        return play(voice, &Audio::new(bytes, &first.format)).await;
    };
    let mut child = tokio::process::Command::new(&argv[0])
        .args(&argv[1..])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| format!("cannot run {}: {error}", argv[0]))?;
    let mut input = child.stdin.take().ok_or("the player has no input")?;
    let mut piece = Some(first.bytes);
    while let Some(bytes) = piece {
        if input.write_all(&bytes).await.is_err() {
            break;
        }
        piece = receiver.recv().await.map(|audio| audio.bytes);
    }
    // Whatever is still coming is not played; the producer is not stopped.
    while receiver.try_recv().is_ok() {}
    drop(input);
    let limit = Duration::from_secs(voice.command_timeout_seconds.max(1));
    match tokio::time::timeout(limit, child.wait()).await {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(Ok(status)) => Err(format!("{} exited with {status}", argv[0])),
        Ok(Err(error)) => Err(format!("{}: {error}", argv[0])),
        Err(_) => Err(format!("{} timed out", argv[0])),
    }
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

/// The recorder that writes raw 16 kHz, 16-bit, mono PCM to its output:
/// `[voice] stream_record_command`, else the first one installed. With
/// `silence`, a detected recorder that can tell stops at silence.
pub fn stream_recorder(voice: &VoiceSettings, silence: bool) -> Result<Vec<String>, String> {
    if !voice.stream_record_command.is_empty() {
        return Ok(voice.stream_record_command.clone());
    }
    let rate = PCM_RATE.to_string();
    let rate = rate.as_str();
    if command::find_program("rec").is_some() {
        let mut argv = strings(&[
            "rec",
            "-q",
            "-t",
            "raw",
            "-r",
            rate,
            "-e",
            "signed-integer",
            "-b",
            "16",
            "-c",
            "1",
            "-",
        ]);
        if silence && voice.record_stop != "fixed" {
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
            rate,
            "-f",
            "s16le",
            "-",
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
            rate,
            "-c",
            "1",
            "-t",
            "raw",
            "-d",
            "{seconds}",
        ]));
    }
    Err("no streaming recorder found: install sox (`rec`) or ffmpeg, or set [voice] stream_record_command".into())
}

/// The player that plays audio of `format` read from its input as it
/// arrives: `[voice] stream_play_command`, else ffplay or mpv.
pub fn stream_player(voice: &VoiceSettings, format: &str) -> Result<Vec<String>, String> {
    let template = if voice.stream_play_command.is_empty() {
        let known: [(&str, &[&str]); 2] = [
            (
                "ffplay",
                &[
                    "ffplay",
                    "-nodisp",
                    "-autoexit",
                    "-loglevel",
                    "quiet",
                    "-i",
                    "-",
                ],
            ),
            ("mpv", &["mpv", "--no-video", "--really-quiet", "-"]),
        ];
        known
            .iter()
            .find(|(program, _)| command::find_program(program).is_some())
            .map(|(_, argv)| strings(argv))
            .ok_or("no player that reads a stream found: install ffmpeg (ffplay) or mpv, or set [voice] stream_play_command")?
    } else {
        voice.stream_play_command.clone()
    };
    command::expand(&template, &[("format", format)])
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

/// Record and transcribe what is said for at most `seconds`; streamed with
/// the words shown while speaking when `[voice.stt] streaming =
/// "realtime"` and the provider and a streaming recorder can.
async fn hear(mode: &VoiceMode, voice: &VoiceSettings, seconds: u64) -> Result<String, String> {
    let options = sound::TranscribeOptions::default();
    if sound::transcribes_live(voice, &options) {
        if let Ok(template) = stream_recorder(voice, true) {
            let heard = hear_live(mode, voice, &template, seconds).await;
            mode.end_partials();
            return heard;
        }
    }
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

/// Stream the microphone (`template`, a raw PCM recorder) to the
/// speech-to-text provider, showing the words so far.
async fn hear_live(
    mode: &VoiceMode,
    voice: &VoiceSettings,
    template: &[String],
    seconds: u64,
) -> Result<String, String> {
    let argv = command::expand(
        template,
        &[
            ("seconds", &seconds.max(1).to_string()),
            ("silence", &voice.silence_seconds.max(1).to_string()),
        ],
    )?;
    let mut recorder = tokio::process::Command::new(&argv[0])
        .args(&argv[1..])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| format!("cannot run {}: {error}", argv[0]))?;
    let mut output = recorder.stdout.take().ok_or("the recorder has no output")?;
    let (sender, receiver) = mpsc::channel::<Vec<u8>>(64);
    let capture = async move {
        // 100 ms of audio per piece.
        let mut buffer = vec![0u8; PCM_RATE as usize / 5];
        while let Ok(read) = output.read(&mut buffer).await {
            if read == 0 || sender.send(buffer[..read].to_vec()).await.is_err() {
                break;
            }
        }
    };
    let options = sound::TranscribeOptions::default();
    let mut shown = |text: &str| mode.partial(text);
    let transcribe = sound::transcribe_live(voice, &DirectHttp, receiver, &options, &mut shown);
    let limit = Duration::from_secs(seconds.max(1) + 30);
    let (_, transcript) = tokio::time::timeout(limit, async { tokio::join!(capture, transcribe) })
        .await
        .map_err(|_| "the recording did not end in time".to_string())?;
    let _ = recorder.kill().await;
    Ok(transcript?.text.trim().to_string())
}

/// Wait for the wake word, then return what was said after it (in the same
/// breath, or in a new recording).
async fn wait_for_wake(
    mode: &VoiceMode,
    voice: &VoiceSettings,
    data_dir: &Path,
) -> Result<String, String> {
    let microphone = if wake::uses_microphone(&voice.wake_word) {
        let template = stream_recorder(voice, false)?;
        let seconds = match voice.wake_word.timeout_seconds {
            0 => 86_400,
            limit => limit,
        };
        Some(command::expand(
            &template,
            &[
                ("seconds", &seconds.to_string()),
                ("silence", &voice.silence_seconds.max(1).to_string()),
            ],
        )?)
    } else {
        None
    };
    let mut detector = wake::detector(&voice.wake_word, microphone, data_dir)?;
    let started = Instant::now();
    let limit = Duration::from_secs(voice.wake_word.timeout_seconds);
    let woke = loop {
        if !limit.is_zero() && started.elapsed() > limit {
            return Err("the wake word was not heard in time".into());
        }
        if detector.listens() {
            let waited = if limit.is_zero() {
                detector.wait().await
            } else {
                tokio::time::timeout(limit.saturating_sub(started.elapsed()), detector.wait())
                    .await
                    .map_err(|_| "the wake word was not heard in time".to_string())?
            };
            match waited? {
                Some(woke) => break woke,
                None => return Err("the wake word engine stopped".into()),
            }
        }
        let heard = hear(mode, voice, voice.wake_word.window_seconds.max(1)).await;
        if let Some(woke) = heard.ok().and_then(|text| detector.feed(&text)) {
            break woke;
        }
    };
    // The engine and its recorder let go of the microphone.
    drop(detector);
    if !woke.rest.trim().is_empty() {
        return Ok(woke.rest);
    }
    hear(mode, voice, voice.record_seconds).await
}

/// What `/voice` shows and the text to send as a turn, if any.
pub async fn slash(
    mode: &VoiceMode,
    voice: &VoiceSettings,
    data_dir: &Path,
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
        "status" => lines(status(mode, voice, data_dir)),
        "" | "talk" => spoken(hear(mode, voice, voice.record_seconds).await),
        "wake" => spoken(wait_for_wake(mode, voice, data_dir).await),
        _ => lines(format!("Use: {SLASH_USAGE}")),
    }
}

/// Voice mode, providers, devices and the wake word engine.
pub fn status(mode: &VoiceMode, voice: &VoiceSettings, data_dir: &Path) -> String {
    let named = |result: Result<String, String>| result.unwrap_or_else(|reason| reason);
    let program = |argv: Result<Vec<String>, String>| {
        named(argv.map(|argv| argv.first().cloned().unwrap_or_default()))
    };
    let streaming = |setting: Streaming, streams: bool| match setting {
        Streaming::Off => "off",
        Streaming::Chunked => "in pieces",
        Streaming::Realtime if streams => "realtime",
        Streaming::Realtime => "realtime asked, the provider does not stream: in pieces",
    };
    let tts = sound::select_tts(voice, None, false);
    let stt = sound::select_stt(voice, None);
    let mut lines = vec![
        format!("Voice mode: {}", if mode.is_on() { "on" } else { "off" }),
        format!(
            "Speech: {} ({})",
            named(
                tts.as_ref()
                    .map(|p| p.name().to_string())
                    .map_err(Clone::clone)
            ),
            streaming(voice.tts.streaming, tts.as_ref().is_ok_and(|p| p.streams()))
        ),
        format!(
            "Transcription: {} ({})",
            named(
                stt.as_ref()
                    .map(|p| p.name().to_string())
                    .map_err(Clone::clone)
            ),
            streaming(voice.stt.streaming, stt.as_ref().is_ok_and(|p| p.streams()))
        ),
        format!("Recorder: {}", program(recorder(voice))),
        format!(
            "Streaming recorder: {}",
            program(stream_recorder(voice, true))
        ),
        format!("Player: {}", program(player(voice, "mp3"))),
        format!("Streaming player: {}", program(stream_player(voice, "mp3"))),
        format!(
            "Replies spoken: auto_tts = {}, speak_replies = {}",
            voice.auto_tts, voice.speak_replies
        ),
        format!("Wake word engine: {}", wake::engine(&voice.wake_word)),
    ];
    for check in wake::checks(&voice.wake_word, data_dir) {
        lines.push(match check.problem {
            None => format!("  {}: ok", check.what),
            Some(problem) => format!("  {}: {problem}", check.what),
        });
    }
    lines.join("\n")
}

const USAGE: &str = "\
starlings voice [status]           providers, recorders, players and the wake word engine
starlings voice models [--download]
                                   check the wake word engine's package and models; --download fetches them";

/// Run `starlings voice ARGS`; returns the exit status.
pub async fn run(args: &[String]) -> i32 {
    let config = match kernel::config::Config::try_load() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("starlings voice: {error}");
            return 1;
        }
    };
    let voice = &config.voice;
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        [] | ["status"] => {
            println!("{}", status(&VoiceMode::default(), voice, &config.data_dir));
            0
        }
        ["models"] => models(voice, &config.data_dir, false).await,
        ["models", "--download"] => models(voice, &config.data_dir, true).await,
        ["-h" | "--help" | "help"] => {
            println!("{USAGE}");
            0
        }
        _ => {
            eprintln!("starlings voice: unknown arguments\n\n{USAGE}");
            2
        }
    }
}

/// `starlings voice models`: what the wake word engine needs; with
/// `download`, fetch its models first.
pub async fn models(voice: &VoiceSettings, data_dir: &Path, download: bool) -> i32 {
    let settings = &voice.wake_word;
    let engine = wake::engine(settings);
    if !wake::uses_microphone(settings) {
        println!("Wake word engine: {engine} (needs no models; set [voice.wake_word] engine = \"openwakeword\" or \"sherpa\" for a wake word engine)");
        return 0;
    }
    if download {
        for step in wake::download_steps(settings, data_dir) {
            match wake::fetch(&step, &DirectHttp).await {
                Ok(done) if !done.is_empty() => println!("{done}"),
                Ok(_) => {}
                Err(error) => {
                    eprintln!("download failed: {error}");
                    return 1;
                }
            }
        }
    }
    println!("Wake word engine: {engine}");
    let mut missing = false;
    for check in wake::checks(settings, data_dir) {
        match check.problem {
            None => println!("  ok       {}", check.what),
            Some(problem) => {
                missing = true;
                println!("  missing  {}: {problem}", check.what);
            }
        }
    }
    i32::from(missing)
}

/// `/voice` and `/wake` of the chat ([`crate::slash`]), on the chat's voice
/// mode.
pub struct VoiceExtension {
    pub mode: std::sync::Arc<VoiceMode>,
    pub voice: VoiceSettings,
    /// Where downloaded wake word models are.
    pub data_dir: PathBuf,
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
        let (lines, turn) = slash(&self.mode, &self.voice, &self.data_dir, argument).await;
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
        let here = Path::new(".");
        let (lines, turn) = slash(&mode, &voice, here, "talk").await;
        assert_eq!(
            turn.as_deref(),
            Some("hey starlings what time is it"),
            "{lines:?}"
        );
        assert!(mode.spoke.load(Ordering::SeqCst));
        let (_, turn) = slash(&mode, &voice, here, "wake").await;
        assert_eq!(turn.as_deref(), Some("what time is it"));
        assert!(slash(&mode, &voice, here, "on").await.1.is_none() && mode.is_on());
        assert!(status(&mode, &voice, here).contains("Transcription: ears"));
        voice.enabled = false;
        assert!(slash(&mode, &voice, here, "talk").await.0[0].contains("off"));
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

    #[cfg(unix)]
    #[tokio::test]
    async fn realtime_talk_streams_the_microphone_and_shows_the_words_so_far() {
        let mut voice = VoiceSettings {
            stream_record_command: strings(&["sh", "-c", "printf abcdefgh"]),
            ..VoiceSettings::default()
        };
        voice.providers.insert(
            "live".into(),
            sound::ProviderSettings {
                kind: Some("command".into()),
                stt_stream_command: strings(&[
                    "sh",
                    "-c",
                    "cat >/dev/null; echo 'partial: open'; echo open the door",
                ]),
                ..Default::default()
            },
        );
        voice.stt.provider = Some("live".into());
        voice.stt.streaming = Streaming::Realtime;
        let mode = VoiceMode::default();
        let (sender, mut shown) = mpsc::unbounded_channel();
        mode.show_partials_in(Some(sender));
        let (lines, turn) = slash(&mode, &voice, Path::new("."), "talk").await;
        assert_eq!(turn.as_deref(), Some("open the door"), "{lines:?}");
        let mut partials = Vec::new();
        while let Ok(text) = shown.try_recv() {
            partials.push(text);
        }
        assert_eq!(partials, ["open", "open the door"]);
        assert!(status(&mode, &voice, Path::new(".")).contains("Transcription: live (realtime)"));
    }

    struct Streamer;

    #[async_trait::async_trait]
    impl sound::TtsProvider for Streamer {
        fn name(&self) -> &str {
            "plugin:streamer"
        }

        fn ready(&self) -> Result<(), String> {
            Ok(())
        }

        fn streams(&self) -> bool {
            true
        }

        async fn synthesize(
            &self,
            _http: &dyn kernel::drivers::DriverHttp,
            _request: &sound::TtsRequest,
        ) -> Result<Audio, String> {
            Err("only streams".into())
        }

        async fn synthesize_stream(
            &self,
            _http: &dyn kernel::drivers::DriverHttp,
            _request: &sound::TtsRequest,
            sink: sound::tts::AudioSink<'_>,
        ) -> Result<String, String> {
            sink(Audio::new(b"ID3-one,".to_vec(), "mp3"));
            sink(Audio::new(b"two".to_vec(), "mp3"));
            Ok("mp3".into())
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn realtime_speech_is_piped_into_one_player_as_it_arrives() {
        sound::register_external("streamer", Some(std::sync::Arc::new(Streamer)), None);
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("played");
        let mut voice = VoiceSettings {
            stream_play_command: strings(&[
                "sh",
                "-c",
                "echo \"$1\" >> \"$2\"; cat >> \"$2\"",
                "sh",
                "{format}",
                log.to_str().unwrap(),
            ]),
            ..VoiceSettings::default()
        };
        voice.tts.provider = Some("plugin:streamer".into());
        voice.tts.streaming = Streaming::Realtime;
        say(&voice, "Hello.").await.unwrap();
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "mp3\nID3-one,two",
            "one player for the whole stream"
        );
    }
}
