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

#[test]
fn streaming_takes_the_old_flags_and_the_realtime_name() {
    let parse = |text: &str| toml::from_str::<TtsSettings>(text).map(|tts| tts.streaming);
    assert_eq!(parse("streaming = true").unwrap(), Streaming::Chunked);
    assert_eq!(parse("streaming = false").unwrap(), Streaming::Off);
    assert_eq!(
        parse("streaming = \"realtime\"").unwrap(),
        Streaming::Realtime
    );
    assert_eq!(
        toml::from_str::<SttSettings>("streaming = \"segments\"")
            .unwrap()
            .streaming,
        Streaming::Chunked
    );
    assert!(parse("streaming = \"later\"").is_err());
    let saved = toml::to_string(&TtsSettings {
        streaming: Streaming::Realtime,
        ..TtsSettings::default()
    })
    .unwrap();
    assert!(saved.contains("streaming = \"realtime\""), "{saved}");
}

/// An HTTP server that answers one request with a chunked body: `first`,
/// then (after `go` fires) `second`. Returns its address and the request
/// it read.
async fn chunked_server(
    first: &'static [u8],
    second: &'static [u8],
    go: tokio::sync::oneshot::Receiver<()>,
) -> (String, tokio::task::JoinHandle<String>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let mut buffer = [0u8; 4096];
        loop {
            let read = stream.read(&mut buffer).await.unwrap();
            request.extend_from_slice(&buffer[..read]);
            let text = String::from_utf8_lossy(&request).to_string();
            if let Some(end) = text.find("\r\n\r\n") {
                let length = text
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|value| value.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                if request.len() >= end + 4 + length {
                    break;
                }
            }
        }
        let chunk = |bytes: &[u8]| {
            let mut out = format!("{:x}\r\n", bytes.len()).into_bytes();
            out.extend_from_slice(bytes);
            out.extend_from_slice(b"\r\n");
            out
        };
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: audio/mpeg\r\nTransfer-Encoding: chunked\r\n\r\n")
            .await
            .unwrap();
        stream.write_all(&chunk(first)).await.unwrap();
        stream.flush().await.unwrap();
        let _ = go.await;
        stream.write_all(&chunk(second)).await.unwrap();
        stream.write_all(b"0\r\n\r\n").await.unwrap();
        stream.flush().await.unwrap();
        String::from_utf8_lossy(&request).to_string()
    });
    (address, server)
}

#[tokio::test]
async fn realtime_openai_speech_plays_while_the_service_is_still_sending() {
    let (go, wait) = tokio::sync::oneshot::channel();
    let (address, server) = chunked_server(b"FIRST", b"SECOND", wait).await;
    let mut voice = with_provider("speaker", "openai", &address);
    voice.tts.streaming = Streaming::Realtime;
    voice.tts.format = Some("wav".into());
    let mut go = Some(go);
    let mut pieces = Vec::new();
    let spoken = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        speak_stream(
            &voice,
            &DirectHttp,
            "Hello there.",
            &options(),
            false,
            &mut |audio| {
                // The second piece is only sent after the first was heard.
                if let Some(go) = go.take() {
                    let _ = go.send(());
                }
                pieces.push((audio.bytes, audio.format));
            },
        ),
    )
    .await
    .expect("the first piece arrives before the body ends")
    .unwrap();
    assert_eq!(spoken, "speaker");
    assert_eq!(
        pieces,
        [
            (b"FIRST".to_vec(), "mp3".to_string()),
            (b"SECOND".to_vec(), "mp3".to_string())
        ]
    );
    let request = server.await.unwrap();
    assert!(
        request.contains("\"response_format\":\"mp3\"")
            && request.contains("Bearer sk-test-secret"),
        "a wav request streams as mp3: {request}"
    );
}

#[tokio::test]
async fn an_agent_call_never_uses_the_realtime_socket() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"AB".to_vec()))
        .mount(&server)
        .await;
    let mut voice = with_provider("speaker", "openai", &server.uri());
    voice.tts.streaming = Streaming::Realtime;
    let mut pieces = 0;
    speak_stream(
        &voice,
        &DirectHttp,
        "One. Two.",
        &options(),
        true,
        &mut |_| pieces += 1,
    )
    .await
    .unwrap();
    assert_eq!(pieces, 2, "sentence by sentence through the transport");
}

type ServerSocket = async_tungstenite::WebSocketStream<
    async_tungstenite::tokio::TokioAdapter<tokio::net::TcpStream>,
>;

/// A WebSocket server for one connection: records the request line and
/// headers, hands the socket to `serve`.
// The handshake callback's error type is tungstenite's own.
#[allow(clippy::result_large_err)]
async fn socket_server<F, Fut>(
    serve: F,
) -> (
    u16,
    tokio::task::JoinHandle<(String, Vec<(String, String)>, Vec<String>)>,
)
where
    F: FnOnce(ServerSocket) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Vec<String>> + Send,
{
    use async_tungstenite::tungstenite::handshake::server::{Request, Response};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let seen = Arc::new(std::sync::Mutex::new((String::new(), Vec::new())));
        let record = Arc::clone(&seen);
        let socket = async_tungstenite::tokio::accept_hdr_async(
            stream,
            move |request: &Request, response: Response| {
                let mut seen = record.lock().unwrap();
                seen.0 = request.uri().to_string();
                seen.1 = request
                    .headers()
                    .iter()
                    .map(|(name, value)| {
                        (name.to_string(), value.to_str().unwrap_or("").to_string())
                    })
                    .collect();
                Ok(response)
            },
        )
        .await
        .unwrap();
        let messages = serve(socket).await;
        let (uri, headers) = seen.lock().unwrap().clone();
        (uri, headers, messages)
    });
    (port, server)
}

fn header_of<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(header, _)| header.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

#[tokio::test]
async fn realtime_elevenlabs_speech_comes_over_its_stream_input_socket() {
    use async_tungstenite::tungstenite::Message;
    use base64::Engine as _;
    use futures_util::StreamExt;
    let (port, server) = socket_server(|mut socket| async move {
        let mut texts = Vec::new();
        while texts.len() < 3 {
            if let Some(Ok(Message::Text(text))) = socket.next().await {
                texts.push(text.to_string());
            }
        }
        let encode = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
        for reply in [
            json!({"audio": encode(b"ID3a"), "isFinal": false}),
            json!({"audio": encode(b"bb"), "isFinal": false}),
            json!({"audio": null, "isFinal": true}),
        ] {
            socket.send(Message::text(reply.to_string())).await.unwrap();
        }
        texts
    })
    .await;
    let mut voice = with_provider(
        "eleven",
        "elevenlabs",
        &format!("http://127.0.0.1:{port}/v1"),
    );
    voice.tts.streaming = Streaming::Realtime;
    voice.tts.speed_percent = 120;
    let mut pieces = Vec::new();
    speak_stream(
        &voice,
        &DirectHttp,
        "**Hi** there",
        &options(),
        false,
        &mut |audio| pieces.push((audio.bytes, audio.format)),
    )
    .await
    .unwrap();
    assert_eq!(
        pieces,
        [
            (b"ID3a".to_vec(), "mp3".to_string()),
            (b"bb".to_vec(), "mp3".to_string())
        ]
    );
    let (uri, headers, texts) = server.await.unwrap();
    assert!(
        uri.starts_with("/v1/text-to-speech/pNInz6obpgDQGcFmaJgB/stream-input?")
            && uri.contains("model_id=eleven_multilingual_v2")
            && uri.contains("output_format=mp3_44100_128"),
        "{uri}"
    );
    assert_eq!(header_of(&headers, "xi-api-key"), Some("sk-test-secret"));
    let messages: Vec<Value> = texts
        .iter()
        .map(|text| serde_json::from_str(text).unwrap())
        .collect();
    assert_eq!(messages[0]["voice_settings"]["speed"], 1.2);
    assert_eq!(messages[1]["text"], "Hi there ");
    assert_eq!(messages[2]["text"], "", "end of input");
}

/// Live audio of `pieces`, sent one by one.
fn live_audio(pieces: &[&[u8]]) -> PcmStream {
    let (sender, receiver) = tokio::sync::mpsc::channel(8);
    let pieces: Vec<Vec<u8>> = pieces.iter().map(|piece| piece.to_vec()).collect();
    tokio::spawn(async move {
        for piece in pieces {
            let _ = sender.send(piece).await;
        }
    });
    receiver
}

#[tokio::test]
async fn deepgram_transcribes_live_audio_with_partial_words() {
    use async_tungstenite::tungstenite::Message;
    use futures_util::StreamExt;
    let result = |words: &str, is_final: bool| {
        Message::text(
            json!({"type": "Results", "is_final": is_final, "start": 0.0, "duration": 1.5,
                   "channel": {"alternatives": [{"transcript": words}]}})
            .to_string(),
        )
    };
    let (port, server) = socket_server(move |mut socket| async move {
        let mut got = Vec::new();
        while let Some(Ok(message)) = socket.next().await {
            match message {
                Message::Binary(audio) => {
                    got.push(format!("{} bytes", audio.len()));
                    let reply = if got.len() == 1 {
                        result("hello", false)
                    } else {
                        result("hello world", true)
                    };
                    socket.send(reply).await.unwrap();
                }
                Message::Text(text) => {
                    got.push(text.to_string());
                    socket.send(result("again", true)).await.unwrap();
                    socket.close(None).await.unwrap();
                    break;
                }
                _ => {}
            }
        }
        got
    })
    .await;
    let mut voice = with_provider("ears", "deepgram", &format!("http://127.0.0.1:{port}/v1"));
    voice.stt.streaming = Streaming::Realtime;
    assert!(transcribes_live(&voice, &TranscribeOptions::default()));
    let mut partials = Vec::new();
    let transcript = transcribe_live(
        &voice,
        &DirectHttp,
        live_audio(&[&[0u8; 320], &[1u8; 320]]),
        &TranscribeOptions::default(),
        &mut |text| partials.push(text.to_string()),
    )
    .await
    .unwrap();
    assert_eq!(transcript.text, "hello world again");
    assert_eq!(transcript.provider, "ears");
    assert_eq!(partials, ["hello", "hello world", "hello world again"]);
    let (uri, headers, got) = server.await.unwrap();
    assert!(
        uri.starts_with("/v1/listen?")
            && uri.contains("encoding=linear16")
            && uri.contains("sample_rate=16000")
            && uri.contains("interim_results=true")
            && uri.contains("model=nova-3")
            && uri.contains("language=en"),
        "{uri}"
    );
    assert_eq!(
        header_of(&headers, "authorization"),
        Some("Token sk-test-secret")
    );
    assert_eq!(
        got,
        ["320 bytes", "320 bytes", "{\"type\":\"CloseStream\"}"]
    );
}

#[tokio::test]
async fn deepgram_transcribes_a_recording_over_http() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/listen"))
        .and(header("authorization", "Token sk-test-secret"))
        .and(header("content-type", "audio/ogg"))
        .and(wiremock::matchers::query_param("model", "nova-3"))
        .and(wiremock::matchers::query_param("detect_language", "true"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "metadata": {"duration": 2.5},
            "results": {"channels": [{"detected_language": "en",
                "alternatives": [{"transcript": " good morning "}]}]},
        })))
        .expect(1)
        .mount(&server)
        .await;
    let voice = with_provider("deepgram", "deepgram", &server.uri());
    let transcript = transcribe(
        &voice,
        &DirectHttp,
        b"OggS....",
        "note.ogg",
        &TranscribeOptions::default(),
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        (
            transcript.text.as_str(),
            transcript.language.as_deref(),
            transcript.duration_ms
        ),
        ("good morning", Some("en"), Some(2500))
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_local_realtime_engine_prints_partial_and_final_lines() {
    let mut voice = VoiceSettings::default();
    voice.providers.insert(
        "live".into(),
        ProviderSettings {
            kind: Some("command".into()),
            stt_stream_command: [
                "sh",
                "-c",
                "head -c 4 >/dev/null; echo 'partial: hel'; echo hello; cat >/dev/null; echo 'partial:'; echo world",
            ]
            .map(String::from)
            .to_vec(),
            ..ProviderSettings::default()
        },
    );
    voice.stt.provider = Some("live".into());
    voice.stt.streaming = Streaming::Realtime;
    assert!(transcribes_live(&voice, &TranscribeOptions::default()));
    let mut partials = Vec::new();
    let transcript = transcribe_live(
        &voice,
        &DirectHttp,
        live_audio(&[b"abcd", b"efgh"]),
        &TranscribeOptions::default(),
        &mut |text| partials.push(text.to_string()),
    )
    .await
    .unwrap();
    assert_eq!(transcript.text, "hello world");
    assert_eq!(partials, ["hel", "hello", "hello world"]);
    voice.stt.streaming = Streaming::Chunked;
    assert!(!transcribes_live(&voice, &TranscribeOptions::default()));
}

#[cfg(unix)]
#[tokio::test]
async fn a_provider_without_streaming_transcribes_the_whole_live_recording() {
    let mut voice = VoiceSettings::default();
    voice.providers.insert(
        "batch".into(),
        ProviderSettings {
            kind: Some("command".into()),
            // Prints the size of the WAV it was given.
            stt_command: ["sh", "-c", "wc -c < \"$1\" | tr -d ' '", "sh", "{input}"]
                .map(String::from)
                .to_vec(),
            ..ProviderSettings::default()
        },
    );
    voice.stt.provider = Some("batch".into());
    let mut partials = Vec::new();
    let transcript = transcribe_live(
        &voice,
        &DirectHttp,
        live_audio(&[&[0u8; 100], &[0u8; 60]]),
        &TranscribeOptions::default(),
        &mut |text| partials.push(text.to_string()),
    )
    .await
    .unwrap();
    assert_eq!(transcript.text, "204", "a 44-byte header and 160 bytes");
    assert_eq!(partials, ["204"]);
}

struct FakeVoice;

#[async_trait::async_trait]
impl TtsProvider for FakeVoice {
    fn name(&self) -> &str {
        "plugin:fake"
    }

    fn ready(&self) -> Result<(), String> {
        Ok(())
    }

    async fn synthesize(
        &self,
        _http: &dyn DriverHttp,
        request: &TtsRequest,
    ) -> Result<Audio, String> {
        Ok(Audio::new(request.text.as_bytes().to_vec(), "wav"))
    }
}

#[tokio::test]
async fn a_plugin_provider_is_chosen_by_its_name() {
    register_external("fake", Some(Arc::new(FakeVoice)), None);
    let mut voice = VoiceSettings::default();
    voice.tts.provider = Some("plugin:fake".into());
    let (audio, provider) = speak(&voice, &DirectHttp, "*Hi*", &options(), false)
        .await
        .unwrap();
    assert_eq!(
        (audio.bytes.as_slice(), provider.as_str()),
        (&b"Hi"[..], "plugin:fake")
    );
    voice.stt.provider = Some("plugin:fake".into());
    assert!(select_stt(&voice, None)
        .err()
        .unwrap()
        .contains("does not serve speech to text"));
    assert!(select_tts(&voice, Some("plugin:missing"), false)
        .err()
        .unwrap()
        .contains("'missing'"));
}

#[tokio::test]
async fn the_speech_service_transcribes_voice_notes_and_speaks_replies() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/audio/transcriptions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"text": " on my way "})))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/audio/speech"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"OPUS".to_vec()))
        .mount(&server)
        .await;
    let mut voice = with_provider("cloud", "openai", &server.uri());
    voice.tts.format = Some("opus".into());
    let service = SpeechService::new(voice.clone());
    // A platform's file without an extension: the media type tells.
    assert_eq!(
        service
            .transcribe(b"OggS....", "file_123", "audio/ogg; codecs=opus")
            .await
            .unwrap(),
        "on my way"
    );
    let received = server.received_requests().await.unwrap();
    let body = String::from_utf8_lossy(&received[0].body).to_string();
    assert!(body.contains("filename=\"audio.ogg\""), "{body}");
    let audio = service.speak("Sure.").await.unwrap();
    assert_eq!(
        (audio.bytes.as_slice(), audio.mime.as_str()),
        (&b"OPUS"[..], "audio/ogg")
    );
    assert!(service.speaks(true) && !service.speaks(false));
    voice.voice_messages = false;
    let quiet = SpeechService::new(voice);
    assert!(!quiet.transcribes());
    assert!(quiet.transcribe(b"x", "a.ogg", "").await.is_err());
}
