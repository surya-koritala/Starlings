//! Wake word: a phrase heard in transcribed speech, a built-in adapter of
//! a wake word engine (openWakeWord, sherpa-onnx keyword spotting), or any
//! engine program that prints a line when it fires.
//!
//! The built-in engines run the engine's own Python package with a small
//! runner script of ours: the microphone is recorded by the streaming
//! recorder (raw 16 kHz PCM on its standard output) and piped into the
//! runner, which prints `DETECTED <name>` when the engine fires. Nothing of
//! the engines is linked into Starlings; [`checks`] tells what is missing
//! and [`download_steps`] fetches the models.

use super::command;
use super::settings::WakeWordSettings;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, BufReader};

/// The wake word fired.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wake {
    /// The phrase, or the engine's line.
    pub phrase: String,
    /// What was said after the phrase (a command in the same breath).
    pub rest: String,
}

/// Detects the wake word.
#[async_trait::async_trait]
pub trait WakeWordDetector: Send {
    /// The detector's name.
    fn name(&self) -> &str;
    /// Whether the detector listens by itself ([`Self::wait`]) instead of
    /// being fed transcripts ([`Self::feed`]).
    fn listens(&self) -> bool {
        false
    }
    /// Give the detector transcribed speech.
    fn feed(&mut self, _transcript: &str) -> Option<Wake> {
        None
    }
    /// Wait until the engine fires. `Ok(None)`: the engine ended.
    async fn wait(&mut self) -> Result<Option<Wake>, String> {
        Ok(None)
    }
}

fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Hears a configured phrase in transcripts. Works offline with any
/// speech-to-text provider; a phrase split over two transcripts is heard.
pub struct TranscriptDetector {
    phrases: Vec<Vec<String>>,
    tail: Vec<String>,
}

impl TranscriptDetector {
    /// A detector for `phrases`.
    pub fn new(phrases: &[String]) -> Self {
        Self {
            phrases: phrases
                .iter()
                .map(|phrase| words(phrase))
                .filter(|phrase| !phrase.is_empty())
                .collect(),
            tail: Vec::new(),
        }
    }
}

#[async_trait::async_trait]
impl WakeWordDetector for TranscriptDetector {
    fn name(&self) -> &str {
        "phrase"
    }

    fn feed(&mut self, transcript: &str) -> Option<Wake> {
        let carried = self.tail.len();
        let mut heard = std::mem::take(&mut self.tail);
        heard.extend(words(transcript));
        for phrase in &self.phrases {
            if let Some(at) = heard
                .windows(phrase.len())
                .position(|window| window == phrase.as_slice())
            {
                let after = (at + phrase.len()).saturating_sub(carried);
                // The rest keeps the speaker's own words and punctuation.
                let rest = transcript
                    .split_whitespace()
                    .filter(|word| word.chars().any(char::is_alphanumeric))
                    .skip(after)
                    .collect::<Vec<_>>()
                    .join(" ");
                return Some(Wake {
                    phrase: phrase.join(" "),
                    rest,
                });
            }
        }
        let longest = self.phrases.iter().map(Vec::len).max().unwrap_or(1);
        let keep = longest.saturating_sub(1).min(heard.len());
        self.tail = heard.split_off(heard.len() - keep);
        None
    }
}

/// Runs an engine program (openWakeWord, sherpa-onnx, Porcupine and the
/// like, behind a small script) and fires on the lines it prints.
pub struct CommandDetector {
    name: String,
    argv: Vec<String>,
    match_text: String,
    /// The recorder whose output is the engine's input.
    source: Option<Vec<String>>,
    child: Option<(
        tokio::process::Child,
        tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    )>,
    recorder: Option<tokio::process::Child>,
}

impl CommandDetector {
    /// A detector that runs `argv`; a line counts when it contains
    /// `match_text` (any line when that is empty).
    pub fn new(argv: Vec<String>, match_text: &str) -> Self {
        Self {
            name: "command".into(),
            argv,
            match_text: match_text.to_lowercase(),
            source: None,
            child: None,
            recorder: None,
        }
    }

    /// The same detector fed by `recorder` (argv), whose standard output
    /// becomes the engine's standard input.
    pub fn fed_by(mut self, recorder: Vec<String>) -> Self {
        self.source = Some(recorder);
        self
    }

    fn named(mut self, name: &str) -> Self {
        self.name = name.to_string();
        self
    }

    fn start(&mut self) -> Result<(), String> {
        let program = self
            .argv
            .first()
            .ok_or("[voice.wake_word] command is empty")?;
        let mut engine = tokio::process::Command::new(program);
        engine
            .args(&self.argv[1..])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut feed = None;
        if let Some(source) = &self.source {
            let recorder_program = source.first().ok_or("the recorder command is empty")?;
            let mut recorder = tokio::process::Command::new(recorder_program)
                .args(&source[1..])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .spawn()
                .map_err(|error| format!("cannot run {recorder_program}: {error}"))?;
            feed = recorder.stdout.take();
            self.recorder = Some(recorder);
            engine.stdin(Stdio::piped());
        } else {
            engine.stdin(Stdio::null());
        }
        let mut child = engine
            .spawn()
            .map_err(|error| format!("cannot run {program}: {error}"))?;
        if let (Some(mut audio), Some(mut input)) = (feed, child.stdin.take()) {
            tokio::spawn(async move {
                let _ = tokio::io::copy(&mut audio, &mut input).await;
            });
        }
        let lines = BufReader::new(child.stdout.take().ok_or("the engine has no output")?).lines();
        self.child = Some((child, lines));
        Ok(())
    }
}

#[async_trait::async_trait]
impl WakeWordDetector for CommandDetector {
    fn name(&self) -> &str {
        &self.name
    }

    fn listens(&self) -> bool {
        true
    }

    async fn wait(&mut self) -> Result<Option<Wake>, String> {
        if self.child.is_none() {
            self.start()?;
        }
        let Some((_, lines)) = self.child.as_mut() else {
            return Ok(None);
        };
        while let Some(line) = lines
            .next_line()
            .await
            .map_err(|error| format!("wake word engine: {error}"))?
        {
            let line = line.trim();
            if !line.is_empty()
                && (self.match_text.is_empty() || line.to_lowercase().contains(&self.match_text))
            {
                return Ok(Some(Wake {
                    phrase: line.to_string(),
                    rest: String::new(),
                }));
            }
        }
        self.child = None;
        self.recorder = None;
        Ok(None)
    }
}

/// The built-in engines.
pub const ENGINES: [&str; 4] = ["phrase", "openwakeword", "sherpa", "command"];

/// The pre-trained openWakeWord model used when none is configured.
pub const OPENWAKEWORD_MODEL: &str = "hey_jarvis";

/// Where `starlings voice models --download` fetches the sherpa-onnx
/// keyword-spotting model (an English zipformer trained on GigaSpeech).
pub const SHERPA_MODEL_URL: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/kws-models/sherpa-onnx-kws-zipformer-gigaspeech-3.3M-2024-01-01.tar.bz2";

/// Reads raw 16 kHz PCM on stdin, prints `DETECTED <model> <score>`.
/// Arguments: threshold (0 to 1), then model names or files.
const OPENWAKEWORD_RUNNER: &str = r#"import sys
import numpy as np
from openwakeword.model import Model
threshold = float(sys.argv[1])
names = sys.argv[2:]
try:
    model = Model(wakeword_models=names, inference_framework="onnx")
except TypeError:
    model = Model(wakeword_model_paths=names)
print("ready", flush=True)
frame = 2560
audio = sys.stdin.buffer
while True:
    data = audio.read(frame)
    if len(data) < frame:
        break
    scores = model.predict(np.frombuffer(data, dtype=np.int16))
    fired = [(name, score) for name, score in scores.items() if score >= threshold]
    if fired:
        name, score = max(fired, key=lambda pair: pair[1])
        print(f"DETECTED {name} {score:.2f}", flush=True)
        if hasattr(model, "reset"):
            model.reset()
"#;

/// Reads raw 16 kHz PCM on stdin, prints `DETECTED <keyword>`. Arguments:
/// the model directory, the threshold (0 to 1), then the keywords.
const SHERPA_RUNNER: &str = r#"import sys, os, glob, tempfile
import numpy as np
import sherpa_onnx
folder, threshold, phrases = sys.argv[1], float(sys.argv[2]), sys.argv[3:]
def pick(pattern):
    found = sorted(glob.glob(os.path.join(folder, pattern)))
    plain = [path for path in found if ".int8." not in path]
    if not found:
        sys.exit(f"no {pattern} in {folder}")
    return (plain or found)[0]
tokens = os.path.join(folder, "tokens.txt")
keywords = os.path.join(folder, "keywords.txt")
if phrases:
    bpe = os.path.join(folder, "bpe.model")
    kind = "bpe" if os.path.exists(bpe) else "cjkchar"
    texts = [phrase.upper() if kind == "bpe" else phrase for phrase in phrases]
    pieces = sherpa_onnx.text2token(texts, tokens=tokens, tokens_type=kind, bpe_model=bpe if kind == "bpe" else None)
    listing = tempfile.NamedTemporaryFile("w", suffix=".txt", delete=False)
    for phrase, piece in zip(phrases, pieces):
        listing.write(" ".join(piece) + " @" + phrase.replace(" ", "_") + "
")
    listing.close()
    keywords = listing.name
spotter = sherpa_onnx.KeywordSpotter(tokens=tokens, encoder=pick("encoder*.onnx"), decoder=pick("decoder*.onnx"), joiner=pick("joiner*.onnx"), keywords_file=keywords, keywords_threshold=threshold, num_threads=1)
stream = spotter.create_stream()
print("ready", flush=True)
audio = sys.stdin.buffer
while True:
    data = audio.read(3200)
    if not data:
        break
    stream.accept_waveform(16000, np.frombuffer(data, dtype=np.int16).astype(np.float32) / 32768)
    while spotter.is_ready(stream):
        spotter.decode_stream(stream)
        found = spotter.get_result(stream)
        if found:
            print("DETECTED", found, flush=True)
            if hasattr(spotter, "reset_stream"):
                spotter.reset_stream(stream)
"#;

/// The engine of `settings` by its canonical name (`transcript` is
/// `phrase`).
pub fn engine(settings: &WakeWordSettings) -> &str {
    match settings.engine.as_str() {
        "transcript" => "phrase",
        other => other,
    }
}

/// Whether the engine listens to the microphone itself (through the
/// streaming recorder) instead of being fed transcripts.
pub fn uses_microphone(settings: &WakeWordSettings) -> bool {
    matches!(engine(settings), "openwakeword" | "sherpa")
}

fn python(settings: &WakeWordSettings) -> String {
    settings.python.clone().unwrap_or_else(|| "python3".into())
}

/// The sherpa-onnx model directory: `model_dir`, else `voice/sherpa-kws` in
/// `data_dir`.
pub fn sherpa_dir(settings: &WakeWordSettings, data_dir: &Path) -> PathBuf {
    settings
        .model_dir
        .as_ref()
        .map_or_else(|| data_dir.join("voice").join("sherpa-kws"), PathBuf::from)
}

fn threshold(settings: &WakeWordSettings, default: u32) -> String {
    let percent = match settings.threshold_percent {
        0 => default,
        percent => percent.min(100),
    };
    format!("{:.2}", f64::from(percent) / 100.0)
}

/// The engine's runner (argv) of a built-in engine: `command` when set,
/// else the engine's Python package with our runner script.
pub fn engine_argv(settings: &WakeWordSettings, data_dir: &Path) -> Vec<String> {
    if !settings.command.is_empty() {
        return settings.command.clone();
    }
    let mut argv = vec![python(settings), "-u".into(), "-c".into()];
    match engine(settings) {
        "openwakeword" => {
            argv.push(OPENWAKEWORD_RUNNER.into());
            argv.push(threshold(settings, 50));
            if settings.models.is_empty() {
                argv.push(OPENWAKEWORD_MODEL.into());
            }
            argv.extend(settings.models.iter().cloned());
        }
        "sherpa" => {
            argv.push(SHERPA_RUNNER.into());
            argv.push(sherpa_dir(settings, data_dir).display().to_string());
            argv.push(threshold(settings, 25));
            argv.extend(
                settings
                    .phrases
                    .iter()
                    .filter(|phrase| !words(phrase).is_empty())
                    .cloned(),
            );
        }
        _ => return Vec::new(),
    }
    argv
}

/// The detector `[voice.wake_word]` configures. `microphone` is the
/// streaming recorder (argv, expanded) the built-in engines listen
/// through; `data_dir` holds downloaded models.
pub fn detector(
    settings: &WakeWordSettings,
    microphone: Option<Vec<String>>,
    data_dir: &Path,
) -> Result<Box<dyn WakeWordDetector>, String> {
    if !settings.enabled {
        return Err("the wake word is off ([voice.wake_word] enabled = false)".into());
    }
    match engine(settings) {
        "command" if settings.command.is_empty() => {
            Err("[voice.wake_word] engine = \"command\" needs command".into())
        }
        "command" => Ok(Box::new(CommandDetector::new(
            settings.command.clone(),
            &settings.match_text,
        ))),
        "phrase"
            if settings
                .phrases
                .iter()
                .all(|phrase| words(phrase).is_empty()) =>
        {
            Err("[voice.wake_word] needs at least one phrase".into())
        }
        "phrase" => Ok(Box::new(TranscriptDetector::new(&settings.phrases))),
        name @ ("openwakeword" | "sherpa") => {
            let microphone = microphone.ok_or(
                "the wake word engines listen through a streaming recorder: install sox or ffmpeg, or set [voice] stream_record_command",
            )?;
            let match_text = if settings.match_text.is_empty() {
                "DETECTED"
            } else {
                settings.match_text.as_str()
            };
            let argv = engine_argv(settings, data_dir);
            if settings.command.is_empty() {
                if let Some(missing) = checks(settings, data_dir)
                    .into_iter()
                    .find_map(|check| check.problem)
                {
                    return Err(missing);
                }
            }
            Ok(Box::new(
                CommandDetector::new(argv, match_text)
                    .fed_by(microphone)
                    .named(name),
            ))
        }
        other => Err(format!(
            "unknown wake word engine '{other}' ({})",
            ENGINES.join(", ")
        )),
    }
}

/// One thing a wake word engine needs, and what is wrong with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    /// What is checked.
    pub what: String,
    /// `None` when it is in place; else what to do.
    pub problem: Option<String>,
}

fn check(what: impl Into<String>, problem: Option<String>) -> Check {
    Check {
        what: what.into(),
        problem,
    }
}

/// Whether `python` can import `module`.
fn imports(python: &str, module: &str) -> bool {
    std::process::Command::new(python)
        .args(["-c", &format!("import {module}")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// What the configured engine needs (program, package, model files), each
/// with its problem if any. Engines without needs answer nothing.
pub fn checks(settings: &WakeWordSettings, data_dir: &Path) -> Vec<Check> {
    let (module, package) = match engine(settings) {
        "openwakeword" => ("openwakeword", "openwakeword"),
        "sherpa" => ("sherpa_onnx", "sherpa-onnx"),
        _ => return Vec::new(),
    };
    let python = python(settings);
    if command::find_program(&python).is_none() {
        return vec![check(
            format!("Python ({python})"),
            Some(format!(
                "{python} was not found: install Python 3 or set [voice.wake_word] python"
            )),
        )];
    }
    let mut found = vec![check(format!("Python ({python})"), None)];
    let installed = imports(&python, module) && imports(&python, "numpy");
    found.push(check(
        format!("Python package {package}"),
        (!installed).then(|| format!("run: {python} -m pip install {package} numpy")),
    ));
    if engine(settings) == "sherpa" {
        let folder = sherpa_dir(settings, data_dir);
        let missing: Vec<&str> = [
            "encoder*.onnx",
            "decoder*.onnx",
            "joiner*.onnx",
            "tokens.txt",
        ]
        .into_iter()
        .filter(|pattern| !has_file(&folder, pattern))
        .collect();
        found.push(check(
            format!("keyword-spotting model in {}", folder.display()),
            (!missing.is_empty()).then(|| {
                format!(
                    "missing {}: run `starlings voice models --download`",
                    missing.join(", ")
                )
            }),
        ));
    } else {
        // Model names are fetched by the package; files must exist.
        for model in &settings.models {
            if model.contains('/') || model.ends_with(".onnx") || model.ends_with(".tflite") {
                found.push(check(
                    format!("model {model}"),
                    (!Path::new(model).is_file()).then(|| format!("{model} was not found")),
                ));
            }
        }
    }
    found
}

/// Whether `folder` holds a file matching `pattern` (one `*` at most).
fn has_file(folder: &Path, pattern: &str) -> bool {
    let (head, tail) = pattern.split_once('*').unwrap_or((pattern, ""));
    std::fs::read_dir(folder).is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            name.len() >= head.len() + tail.len() && name.starts_with(head) && name.ends_with(tail)
        })
    })
}

/// One step of fetching an engine's models.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadStep {
    /// Run a program (argv).
    Run(Vec<String>),
    /// Fetch an archive from a URL and unpack it into a directory (its top
    /// directory removed).
    Unpack {
        /// Where the archive is.
        url: String,
        /// Where its files go.
        into: PathBuf,
    },
}

/// The steps that fetch the configured engine's models.
pub fn download_steps(settings: &WakeWordSettings, data_dir: &Path) -> Vec<DownloadStep> {
    match engine(settings) {
        "openwakeword" => {
            let names: Vec<String> = if settings.models.is_empty() {
                vec![OPENWAKEWORD_MODEL.into()]
            } else {
                settings
                    .models
                    .iter()
                    .filter(|model| !model.contains('/') && !model.contains('.'))
                    .cloned()
                    .collect()
            };
            let list = names
                .iter()
                .map(|name| format!("{name:?}"))
                .collect::<Vec<_>>()
                .join(", ");
            vec![DownloadStep::Run(vec![
                python(settings),
                "-c".into(),
                format!(
                    "import openwakeword.utils as u; u.download_models(model_names=[{list}]); print('openWakeWord models are in place')"
                ),
            ])]
        }
        "sherpa" => vec![DownloadStep::Unpack {
            url: settings
                .model_url
                .clone()
                .unwrap_or_else(|| SHERPA_MODEL_URL.into()),
            into: sherpa_dir(settings, data_dir),
        }],
        _ => Vec::new(),
    }
}

/// Run one download step. `http` fetches archives. Returns what was done.
pub async fn fetch(
    step: &DownloadStep,
    http: &dyn crate::drivers::DriverHttp,
) -> Result<String, String> {
    match step {
        DownloadStep::Run(argv) => {
            let ran = command::run(argv, None, std::time::Duration::from_secs(1800)).await?;
            Ok(String::from_utf8_lossy(&ran.stdout).trim().to_string())
        }
        DownloadStep::Unpack { url, into } => {
            let mut request = crate::drivers::HttpRequest::get(url.as_str())
                .timeout(std::time::Duration::from_secs(1800));
            request.max_bytes = Some(512 * 1024 * 1024);
            let mut response = http.send(request).await?;
            // Release downloads redirect to their storage host.
            for _ in 0..5 {
                let Some(next) = response
                    .header("location")
                    .filter(|_| (300..400).contains(&response.status))
                    .map(str::to_string)
                else {
                    break;
                };
                let mut request = crate::drivers::HttpRequest::get(next)
                    .timeout(std::time::Duration::from_secs(1800));
                request.max_bytes = Some(512 * 1024 * 1024);
                response = http.send(request).await?;
            }
            response.success()?;
            let digest = ring::digest::digest(&ring::digest::SHA256, &response.body);
            let digest: String = digest
                .as_ref()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            let scratch = command::Scratch::new()?;
            let archive = scratch.file("model.tar");
            tokio::fs::write(&archive, &response.body)
                .await
                .map_err(|error| format!("cannot write the archive: {error}"))?;
            tokio::fs::create_dir_all(into)
                .await
                .map_err(|error| format!("cannot create {}: {error}", into.display()))?;
            let into_text = into.display().to_string();
            let argv: Vec<String> = [
                "tar",
                "-xf",
                archive.as_str(),
                "-C",
                into_text.as_str(),
                "--strip-components=1",
            ]
            .map(String::from)
            .to_vec();
            command::run(&argv, None, std::time::Duration::from_secs(600)).await?;
            Ok(format!(
                "unpacked {} bytes (sha256 {digest}) into {into_text}",
                response.body.len()
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phrase_is_heard_whatever_its_case_punctuation_or_split() {
        let mut detector = TranscriptDetector::new(&["Hey Starlings".to_string()]);
        assert_eq!(detector.feed("nothing to hear"), None);
        let wake = detector
            .feed("So, HEY, starlings! What's the time?")
            .unwrap();
        assert_eq!(
            (wake.phrase.as_str(), wake.rest.as_str()),
            ("hey starlings", "What's the time?")
        );
        assert_eq!(detector.feed("and then hey"), None);
        let wake = detector.feed("Starlings open the door").unwrap();
        assert_eq!(wake.rest, "open the door");
        assert_eq!(detector.feed("hey you, starlings"), None);
    }

    #[test]
    fn settings_choose_the_detector() {
        let here = Path::new(".");
        let pick = |settings: &WakeWordSettings| detector(settings, None, here);
        let mut settings = WakeWordSettings::default();
        assert_eq!(pick(&settings).unwrap().name(), "phrase");
        settings.engine = "transcript".into();
        assert!(!pick(&settings).unwrap().listens());
        settings.engine = "command".into();
        assert!(pick(&settings).err().unwrap().contains("needs command"));
        settings.command = vec!["engine".into()];
        assert!(pick(&settings).unwrap().listens());
        settings.engine = "openwakeword".into();
        assert!(pick(&settings)
            .err()
            .unwrap()
            .contains("streaming recorder"));
        let fed = detector(&settings, Some(vec!["rec".into()]), here).unwrap();
        assert_eq!(fed.name(), "openwakeword");
        settings.engine = "magic".into();
        assert!(pick(&settings).is_err());
        settings.enabled = false;
        assert!(pick(&settings).err().unwrap().contains("off"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_engine_fires_on_its_matching_lines_and_ends() {
        let script = "echo loading; echo 'DETECTED hey_jarvis 0.93'; echo detected again";
        let argv = vec!["sh".to_string(), "-c".to_string(), script.to_string()];
        let mut detector = CommandDetector::new(argv, "detected");
        assert_eq!(
            detector.wait().await.unwrap().unwrap().phrase,
            "DETECTED hey_jarvis 0.93"
        );
        assert_eq!(
            detector.wait().await.unwrap().unwrap().phrase,
            "detected again"
        );
        assert_eq!(detector.wait().await.unwrap(), None);
        let mut missing = CommandDetector::new(vec!["/nonexistent/engine".into()], "");
        assert!(missing.wait().await.is_err());
    }

    /// A stand-in for `python3`: answers imports, and as the runner prints
    /// a detection once audio arrives on its input.
    #[cfg(unix)]
    fn fake_python(dir: &Path) -> String {
        let path = dir.join("python3");
        command::tests::write_program(
            &path,
            "#!/bin/sh\ncase \"$2\" in import*) exit 0;; esac\nhead -c 4 >/dev/null\necho ready\necho \"DETECTED $5 0.91 threshold $4\"\n",
        );
        path.display().to_string()
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_built_in_engine_hears_the_microphone_through_its_runner() {
        let dir = tempfile::tempdir().unwrap();
        let settings = WakeWordSettings {
            engine: "openwakeword".into(),
            python: Some(fake_python(dir.path())),
            ..WakeWordSettings::default()
        };
        assert!(checks(&settings, dir.path())
            .iter()
            .all(|check| check.problem.is_none()));
        let microphone = vec!["sh".to_string(), "-c".into(), "printf abcdefgh".into()];
        let mut detector = detector(&settings, Some(microphone), dir.path()).unwrap();
        let wake = detector.wait().await.unwrap().unwrap();
        assert_eq!(wake.phrase, "DETECTED hey_jarvis 0.91 threshold 0.50");
        assert_eq!(detector.wait().await.unwrap(), None, "the runner ended");
    }

    #[cfg(unix)]
    #[test]
    fn sherpa_needs_its_model_files_and_downloads_them_into_the_data_directory() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = WakeWordSettings {
            engine: "sherpa".into(),
            python: Some(fake_python(dir.path())),
            phrases: vec!["hey starlings".into()],
            ..WakeWordSettings::default()
        };
        let folder = dir.path().join("voice").join("sherpa-kws");
        let problem = checks(&settings, dir.path())
            .into_iter()
            .find_map(|check| check.problem)
            .unwrap();
        assert!(
            problem.contains("starlings voice models --download"),
            "{problem}"
        );
        let microphone = Some(vec!["true".to_string()]);
        assert!(detector(&settings, microphone.clone(), dir.path()).is_err());
        std::fs::create_dir_all(&folder).unwrap();
        for name in [
            "encoder-epoch-12-avg-2-chunk-16-left-64.onnx",
            "decoder-epoch-12-avg-2-chunk-16-left-64.onnx",
            "joiner-epoch-12-avg-2-chunk-16-left-64.onnx",
            "tokens.txt",
        ] {
            std::fs::write(folder.join(name), "x").unwrap();
        }
        assert!(checks(&settings, dir.path())
            .iter()
            .all(|check| check.problem.is_none()));
        let argv = engine_argv(&settings, dir.path());
        assert_eq!(
            argv[4..],
            [
                folder.display().to_string(),
                "0.25".into(),
                "hey starlings".into()
            ]
        );
        assert_eq!(
            download_steps(&settings, dir.path()),
            [DownloadStep::Unpack {
                url: SHERPA_MODEL_URL.into(),
                into: folder,
            }]
        );
        settings.engine = "openwakeword".into();
        settings.models = vec!["alexa".into(), "/models/mine.onnx".into()];
        settings.threshold_percent = 70;
        match &download_steps(&settings, dir.path())[0] {
            DownloadStep::Run(argv) => assert!(argv[2].contains("[\"alexa\"]"), "{argv:?}"),
            other => panic!("{other:?}"),
        }
        assert!(checks(&settings, dir.path())
            .iter()
            .any(|check| check.problem.as_deref() == Some("/models/mine.onnx was not found")));
        assert_eq!(engine_argv(&settings, dir.path())[4], "0.70");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_model_archive_is_fetched_and_unpacked_without_its_top_directory() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("kws-model");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("tokens.txt"), "a 1").unwrap();
        let archive = dir.path().join("kws.tar.gz");
        let packed = std::process::Command::new("tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(dir.path())
            .arg("kws-model")
            .status()
            .unwrap();
        assert!(packed.success());
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(200).set_body_bytes(std::fs::read(&archive).unwrap()),
            )
            .mount(&server)
            .await;
        let into = dir.path().join("models");
        let done = fetch(
            &DownloadStep::Unpack {
                url: format!("{}/kws.tar.gz", server.uri()),
                into: into.clone(),
            },
            &crate::drivers::DirectHttp,
        )
        .await
        .unwrap();
        assert!(done.contains("sha256"), "{done}");
        assert_eq!(
            std::fs::read_to_string(into.join("tokens.txt")).unwrap(),
            "a 1"
        );
        let said = fetch(
            &DownloadStep::Run(vec!["echo".into(), "fetched".into()]),
            &crate::drivers::DirectHttp,
        )
        .await
        .unwrap();
        assert_eq!(said, "fetched");
    }
}
