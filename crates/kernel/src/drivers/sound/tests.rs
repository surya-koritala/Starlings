use super::*;
use crate::drivers::DirectHttp;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

static KEYS: AtomicUsize = AtomicUsize::new(0);

/// Settings whose provider `name` is `kind`, at `server`, with a key in a
/// variable of its own.
fn with_provider(name: &str, kind: &str, endpoint: &str) -> VoiceSettings {
    let variable = format!(
        "STARLINGS_VOICE_TEST_KEY_{}",
        KEYS.fetch_add(1, Ordering::SeqCst)
    );
    std::env::set_var(&variable, "sk-test-secret");
    let mut voice = VoiceSettings::default();
    voice.providers.insert(
        name.into(),
        ProviderSettings {
            kind: Some(kind.into()),
            endpoint: Some(endpoint.into()),
            api_key_env: Some(variable),
            ..ProviderSettings::default()
        },
    );
    voice.tts.provider = Some(name.into());
    voice.stt.provider = Some(name.into());
    voice
}

fn options() -> SpeakOptions {
    SpeakOptions::default()
}

#[tokio::test]
async fn openai_style_services_speak_with_a_bearer_key() {
    for kind in ["openai", "deepinfra", "openai-compatible"] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/audio/speech"))
            .and(header("authorization", "Bearer sk-test-secret"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"MP3DATA".to_vec()))
            .expect(1)
            .mount(&server)
            .await;
        let voice = with_provider("speaker", kind, &server.uri());
        let (audio, provider) = speak(&voice, &DirectHttp, "**Hello** there", &options(), false)
            .await
            .unwrap();
        assert_eq!(
            (audio.bytes.as_slice(), provider.as_str()),
            (&b"MP3DATA"[..], "speaker")
        );
        let body: Value = server.received_requests().await.unwrap()[0]
            .body_json()
            .unwrap();
        assert_eq!(body["input"], "Hello there", "markup is not spoken");
    }
}

#[tokio::test]
async fn every_cloud_tts_service_is_spoken_to_in_its_own_shape() {
    use base64::Engine as _;
    let pcm = base64::engine::general_purpose::STANDARD.encode([0u8, 0, 1, 0]);
    let cases: Vec<(&str, &str, Value, &str)> = vec![
        (
            "elevenlabs",
            "/text-to-speech/pNInz6obpgDQGcFmaJgB",
            Value::Null,
            "mp3",
        ),
        (
            "gemini",
            "/models/gemini-2.5-flash-preview-tts:generateContent",
            json!({"candidates": [{"content": {"parts": [{"inlineData": {"data": pcm}}]}}]}),
            "wav",
        ),
        ("xai", "/tts", Value::Null, "mp3"),
        (
            "mistral",
            "/audio/speech",
            json!({"audio_data": base64::engine::general_purpose::STANDARD.encode(b"MP3")}),
            "mp3",
        ),
        (
            "minimax",
            "/",
            json!({"base_resp": {"status_code": 0}, "data": {"audio": "4d5033"}}),
            "mp3",
        ),
    ];
    for (kind, route, reply, format) in cases {
        let server = MockServer::start().await;
        let response = if reply.is_null() {
            ResponseTemplate::new(200).set_body_bytes(b"MP3".to_vec())
        } else {
            ResponseTemplate::new(200).set_body_json(reply)
        };
        Mock::given(method("POST"))
            .and(path(route))
            .respond_with(response)
            .expect(1)
            .mount(&server)
            .await;
        let voice = with_provider(kind, kind, &server.uri());
        let (audio, _) = speak(&voice, &DirectHttp, "Hi.", &options(), false)
            .await
            .unwrap_or_else(|error| panic!("{kind}: {error}"));
        assert_eq!(audio.format, format, "{kind}");
        assert!(!audio.bytes.is_empty(), "{kind}");
        let request = &server.received_requests().await.unwrap()[0];
        let secret_seen = request.headers.values().any(|value| {
            value
                .to_str()
                .unwrap_or_default()
                .contains("sk-test-secret")
        });
        assert!(secret_seen, "{kind} sends its key");
    }
}

#[tokio::test]
async fn a_refused_request_never_shows_the_key() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(401).set_body_string("bad key sk-test-secret"))
        .mount(&server)
        .await;
    let voice = with_provider("speaker", "openai", &server.uri());
    let error = speak(&voice, &DirectHttp, "Hi", &options(), false)
        .await
        .unwrap_err();
    assert!(
        error.contains("401") && !error.contains("sk-test-secret"),
        "{error}"
    );
}

#[tokio::test]
async fn long_text_goes_in_pieces_and_streams_sentence_by_sentence() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"AB".to_vec()))
        .mount(&server)
        .await;
    let mut voice = with_provider("speaker", "openai", &server.uri());
    voice.tts.chunk_chars = 20;
    voice.tts.stream_chunk_chars = 20;
    let text = "One two three. Four five six. Seven eight nine.";
    let (audio, _) = speak(&voice, &DirectHttp, text, &options(), false)
        .await
        .unwrap();
    assert_eq!(audio.bytes, b"ABABAB");
    let mut pieces = Vec::new();
    speak_stream(&voice, &DirectHttp, text, &options(), false, &mut |audio| {
        pieces.push(audio.bytes)
    })
    .await
    .unwrap();
    assert_eq!(pieces.len(), 3);
    assert!(
        speak(&voice, &DirectHttp, "```\ncode\n```", &options(), false)
            .await
            .unwrap_err()
            .contains("nothing")
    );
}

#[tokio::test]
async fn every_cloud_stt_service_transcribes() {
    let cases = [
        ("groq", "/audio/transcriptions"),
        ("openai", "/audio/transcriptions"),
        ("deepinfra", "/audio/transcriptions"),
        ("mistral", "/audio/transcriptions"),
        ("xai", "/stt"),
        ("elevenlabs", "/speech-to-text"),
    ];
    for (kind, route) in cases {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path(route))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "text": " hello world ",
                "language": "en",
                "segments": [{"start": 0.0, "end": 1.5, "text": "hello world"}],
            })))
            .expect(1)
            .mount(&server)
            .await;
        let voice = with_provider(kind, kind, &server.uri());
        let transcript = transcribe(
            &voice,
            &DirectHttp,
            b"OggS....",
            "note.ogg",
            &TranscribeOptions::default(),
            None,
        )
        .await
        .unwrap_or_else(|error| panic!("{kind}: {error}"));
        assert_eq!(transcript.text, "hello world", "{kind}");
        assert_eq!(transcript.segments[0].end_ms, 1500);
        let request = &server.received_requests().await.unwrap()[0];
        let body = String::from_utf8_lossy(&request.body);
        assert!(body.contains("filename=\"note.ogg\""), "{kind}");
    }
}

#[tokio::test]
async fn long_wav_recordings_are_transcribed_in_segments_with_partial_text() {
    let server = MockServer::start().await;
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&calls);
    Mock::given(method("POST"))
        .respond_with(move |_: &Request| {
            let n = counter.fetch_add(1, Ordering::SeqCst);
            ResponseTemplate::new(200).set_body_json(json!({
                "text": format!("part{n}"),
                "segments": [{"start": 0.1, "end": 0.9, "text": format!("part{n}")}],
            }))
        })
        .mount(&server)
        .await;
    let mut voice = with_provider("ears", "groq", &server.uri());
    voice.stt.segment_seconds = 1;
    let wav = audio::wav_from_pcm(&vec![0u8; 16000 * 2 * 3], 16000, 1, 16);
    let mut heard = Vec::new();
    let transcript = transcribe(
        &voice,
        &DirectHttp,
        &wav,
        "talk.wav",
        &TranscribeOptions::default(),
        Some(&mut |text: &str| heard.push(text.to_string())),
    )
    .await
    .unwrap();
    assert_eq!(transcript.text, "part0 part1 part2");
    assert_eq!(heard, ["part0", "part0 part1", "part0 part1 part2"]);
    assert_eq!(transcript.segments[2].start_ms, 2100);
    voice.stt.max_file_bytes = 10;
    assert!(transcribe(
        &voice,
        &DirectHttp,
        &wav,
        "a.wav",
        &TranscribeOptions::default(),
        None
    )
    .await
    .unwrap_err()
    .contains("max_file_bytes"));
}

#[cfg(unix)]
fn fake_program(dir: &std::path::Path, name: &str, script: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path.to_string_lossy().into_owned()
}

#[cfg(unix)]
#[tokio::test]
async fn local_engines_run_their_argv_templates() {
    let dir = tempfile::tempdir().unwrap();
    // Piper: `--model M --output_file F`, text on stdin.
    let piper = fake_program(
        dir.path(),
        "piper",
        r#"[ "$1" = --model ] && [ "$2" = /voices/en.onnx ] || exit 9; { printf 'RIFF:'; cat; } > "$4""#,
    );
    let mut voice = VoiceSettings::default();
    voice.providers.insert(
        "piper".into(),
        ProviderSettings {
            binary: Some(piper),
            model_path: Some("/voices/en.onnx".into()),
            ..ProviderSettings::default()
        },
    );
    voice.tts.provider = Some("piper".into());
    let (audio, provider) = speak(&voice, &DirectHttp, "Hi there", &options(), false)
        .await
        .unwrap();
    assert_eq!(
        (audio.bytes.as_slice(), provider.as_str()),
        (&b"RIFF:Hi there"[..], "piper")
    );
    // Any command: the text as one argument, never through a shell.
    voice.providers.insert(
        "mine".into(),
        ProviderSettings {
            kind: Some("command".into()),
            tts_command: vec![
                "sh".into(),
                "-c".into(),
                "printf %s \"$1\" > \"$2\"".into(),
                "sh".into(),
                "{text}".into(),
                "{output}".into(),
            ],
            ..ProviderSettings::default()
        },
    );
    let spoken = SpeakOptions {
        provider: Some("mine".into()),
        ..SpeakOptions::default()
    };
    let (audio, _) = speak(&voice, &DirectHttp, "a; rm -rf $HOME", &spoken, false)
        .await
        .unwrap();
    assert_eq!(audio.bytes, b"a; rm -rf $HOME");
    // KittenTTS and NeuTTS run their engines through Python.
    let python = fake_program(dir.path(), "python3", r#"printf 'x' > "$4""#);
    for kind in ["kittentts", "neutts"] {
        let mut settings = ProviderSettings {
            binary: Some(python.clone()),
            voice: Some("ref.wav".into()),
            ..ProviderSettings::default()
        };
        settings
            .options
            .insert("reference_text".into(), json!("ref.txt"));
        voice.providers.insert(kind.into(), settings);
        let chosen = SpeakOptions {
            provider: Some(kind.into()),
            ..SpeakOptions::default()
        };
        let (audio, _) = speak(&voice, &DirectHttp, "Hi", &chosen, false)
            .await
            .unwrap_or_else(|error| panic!("{kind}: {error}"));
        assert_eq!(audio.bytes, b"x", "{kind}");
    }
    // Whisper writes a JSON transcript into the output directory.
    let whisper = fake_program(
        dir.path(),
        "whisper",
        r#"while [ $# -gt 0 ]; do [ "$1" = --output_dir ] && out=$2; shift; done; printf '{"text":"local words","language":"en"}' > "$out/a.json""#,
    );
    voice.providers.insert(
        "whisper".into(),
        ProviderSettings {
            binary: Some(whisper),
            ..ProviderSettings::default()
        },
    );
    voice.stt.provider = Some("whisper".into());
    let transcript = transcribe(
        &voice,
        &DirectHttp,
        b"RIFF",
        "a.wav",
        &TranscribeOptions::default(),
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        (transcript.text.as_str(), transcript.provider.as_str()),
        ("local words", "whisper")
    );
    // whisper.cpp needs its model file; a command prints plain text.
    let model = dir.path().join("ggml.bin");
    std::fs::write(&model, b"m").unwrap();
    let cpp = fake_program(dir.path(), "whisper-cli", r#"echo "cpp words""#);
    voice.providers.insert(
        "whisper_cpp".into(),
        ProviderSettings {
            binary: Some(cpp),
            model_path: Some(model.to_string_lossy().into_owned()),
            ..ProviderSettings::default()
        },
    );
    let cpp_options = TranscribeOptions {
        provider: Some("whisper_cpp".into()),
        ..TranscribeOptions::default()
    };
    let transcript = transcribe(&voice, &DirectHttp, b"RIFF", "a.wav", &cpp_options, None)
        .await
        .unwrap();
    assert_eq!(transcript.text, "cpp words");
}

#[test]
fn providers_are_chosen_by_name_and_refused_when_off_or_unknown() {
    let mut voice = VoiceSettings::default();
    for name in TTS_PROVIDERS {
        assert!(tts_provider(&voice, name, false).is_ok(), "{name}");
    }
    for name in STT_PROVIDERS {
        assert!(stt_provider(&voice, name).is_ok(), "{name}");
    }
    assert!(tts_provider(&voice, "nope", false).is_err());
    assert!(stt_provider(&voice, "edge").is_err());
    voice.providers.insert(
        "edge".into(),
        ProviderSettings {
            enabled: false,
            ..ProviderSettings::default()
        },
    );
    assert!(select_tts(&voice, Some("edge"), false)
        .err()
        .unwrap()
        .contains("off"));
    voice.providers.clear();
    voice.tts.provider = Some("edge".into());
    assert_eq!(select_tts(&voice, None, false).unwrap().name(), "edge");
    // A named provider that cannot work says why, rather than another one.
    voice.stt.provider = Some("whisper_cpp".into());
    assert!(select_stt(&voice, None).is_err());
}

#[test]
fn replies_are_spoken_as_auto_tts_says_and_audio_is_recognised() {
    let mut voice = VoiceSettings::default();
    assert!(speaks_reply(&voice, true) && !speaks_reply(&voice, false));
    voice.auto_tts = "always".into();
    assert!(speaks_reply(&voice, false));
    voice.auto_tts = "off".into();
    assert!(!speaks_reply(&voice, true));
    voice.auto_tts = "always".into();
    voice.enabled = false;
    assert!(!speaks_reply(&voice, true));
    assert!(is_audio_name("voice.OGG") && is_audio_name("a.m4a") && !is_audio_name("a.pdf"));
}

#[tokio::test]
async fn the_tools_save_speech_and_transcribe_files() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/audio/speech"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"MP3".to_vec()))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/audio/transcriptions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"text": "heard"})))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let settings = DriverSettings {
        voice: with_provider("svc", "openai", &server.uri()),
        data_dir: dir.path().to_path_buf(),
        ..DriverSettings::default()
    };
    assert!(available(TTS_TOOL, &settings) && available(STT_TOOL, &settings));
    let context = DriverContext::operator(Arc::new(settings.clone()));
    let out = dir.path().join("hello.mp3");
    let spoken = call(
        TTS_TOOL,
        json!({"text": "Hello", "output_path": out.to_string_lossy()}),
        &context,
    )
    .await
    .unwrap();
    assert_eq!(spoken["provider"], "svc");
    assert_eq!(std::fs::read(&out).unwrap(), b"MP3");
    let heard = call(STT_TOOL, json!({"path": out.to_string_lossy()}), &context)
        .await
        .unwrap();
    assert_eq!(heard["text"], "heard");
    assert!(heard["trust"].as_str().unwrap().contains("untrusted"));
    let mut off = settings;
    off.voice.enabled = false;
    assert!(!available(TTS_TOOL, &off));
    let context = DriverContext::operator(Arc::new(off));
    assert!(call(TTS_TOOL, json!({"text": "x"}), &context)
        .await
        .is_err());
}

#[tokio::test]
async fn edge_speaks_over_its_websocket() {
    use futures_util::StreamExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = async_tungstenite::tokio::accept_async(stream)
            .await
            .unwrap();
        let mut texts = Vec::new();
        while texts.len() < 2 {
            if let Some(Ok(async_tungstenite::tungstenite::Message::Text(text))) =
                socket.next().await
            {
                texts.push(text.to_string());
            }
        }
        let headers = b"Path:audio\r\n";
        let mut frame = (headers.len() as u16).to_be_bytes().to_vec();
        frame.extend_from_slice(headers);
        frame.extend_from_slice(b"EDGE");
        socket
            .send(async_tungstenite::tungstenite::Message::binary(frame))
            .await
            .unwrap();
        socket
            .send(async_tungstenite::tungstenite::Message::text(
                "Path:turn.end\r\n\r\n",
            ))
            .await
            .unwrap();
        texts
    });
    let mut voice = VoiceSettings::default();
    voice.providers.insert(
        "edge".into(),
        ProviderSettings {
            endpoint: Some(format!("ws://127.0.0.1:{port}/speak")),
            ..ProviderSettings::default()
        },
    );
    voice.tts.provider = Some("edge".into());
    let (audio, _) = speak(&voice, &DirectHttp, "Hello & bye", &options(), false)
        .await
        .unwrap();
    assert_eq!(
        (audio.bytes.as_slice(), audio.format.as_str()),
        (&b"EDGE"[..], "mp3")
    );
    let texts = server.await.unwrap();
    assert!(texts[0].contains("speech.config"));
    assert!(texts[1].contains("Hello &amp; bye") && texts[1].contains("en-US-AriaNeural"));
}
