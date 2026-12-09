//! Wake word: a phrase heard in transcribed speech, or an external engine
//! program that prints a line when it fires.

use super::settings::WakeWordSettings;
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
        "transcript"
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
    argv: Vec<String>,
    match_text: String,
    child: Option<(
        tokio::process::Child,
        tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    )>,
}

impl CommandDetector {
    /// A detector that runs `argv`; a line counts when it contains
    /// `match_text` (any line when that is empty).
    pub fn new(argv: Vec<String>, match_text: &str) -> Self {
        Self {
            argv,
            match_text: match_text.to_lowercase(),
            child: None,
        }
    }
}

#[async_trait::async_trait]
impl WakeWordDetector for CommandDetector {
    fn name(&self) -> &str {
        "command"
    }

    fn listens(&self) -> bool {
        true
    }

    async fn wait(&mut self) -> Result<Option<Wake>, String> {
        if self.child.is_none() {
            let program = self
                .argv
                .first()
                .ok_or("[voice.wake_word] command is empty")?;
            let mut child = tokio::process::Command::new(program)
                .args(&self.argv[1..])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .spawn()
                .map_err(|error| format!("cannot run {program}: {error}"))?;
            let lines =
                BufReader::new(child.stdout.take().ok_or("the engine has no output")?).lines();
            self.child = Some((child, lines));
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
        Ok(None)
    }
}

/// The detector `[voice.wake_word]` configures.
pub fn detector(settings: &WakeWordSettings) -> Result<Box<dyn WakeWordDetector>, String> {
    if !settings.enabled {
        return Err("the wake word is off ([voice.wake_word] enabled = false)".into());
    }
    match settings.engine.as_str() {
        "command" if settings.command.is_empty() => {
            Err("[voice.wake_word] engine = \"command\" needs command".into())
        }
        "command" => Ok(Box::new(CommandDetector::new(
            settings.command.clone(),
            &settings.match_text,
        ))),
        "transcript"
            if settings
                .phrases
                .iter()
                .all(|phrase| words(phrase).is_empty()) =>
        {
            Err("[voice.wake_word] needs at least one phrase".into())
        }
        "transcript" => Ok(Box::new(TranscriptDetector::new(&settings.phrases))),
        other => Err(format!(
            "unknown wake word engine '{other}' (transcript, command)"
        )),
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
        let mut settings = WakeWordSettings::default();
        assert_eq!(detector(&settings).unwrap().name(), "transcript");
        settings.engine = "command".into();
        assert!(detector(&settings).err().unwrap().contains("needs command"));
        settings.command = vec!["engine".into()];
        assert!(detector(&settings).unwrap().listens());
        settings.engine = "magic".into();
        assert!(detector(&settings).is_err());
        settings.enabled = false;
        assert!(detector(&settings).err().unwrap().contains("off"));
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
}
