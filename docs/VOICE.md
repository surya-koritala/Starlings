# Voice

Starlings speaks and listens through the `sound` driver family
(`crates/kernel/src/drivers/sound.rs`):

- the agent tools `text_to_speech` (text to an audio file) and
  `transcribe_audio` (an audio file of the workspace to text), in the `tts`
  toolset;
- voice mode in the chat (`/voice`), with realtime speech and transcription
  where the provider streams;
- the wake word (`/voice wake`, `/wake`), with built-in adapters for
  openWakeWord and sherpa-onnx keyword spotting;
- voice providers served by plugins (`plugin:<name>`);
- voice notes in and out through the messaging gateway's speech service.

Everything is configured in the `[voice]` table of `config.toml`. Voice is on
by default and works without an account: speech uses the keyless `edge`
provider when no other one is set up, and transcription uses a local Whisper
when one is installed.

## Providers

| Speech (`[voice.tts] provider`) | Needs |
|---|---|
| `edge` | nothing (keyless; the default when no key is set) |
| `elevenlabs` | `ELEVENLABS_API_KEY` |
| `openai` | `OPENAI_API_KEY` |
| `gemini` | `GEMINI_API_KEY` or `GOOGLE_API_KEY` |
| `xai` | `XAI_API_KEY` |
| `mistral` | `MISTRAL_API_KEY` |
| `minimax` | `MINIMAX_API_KEY` (`options.group_id` where the account has one) |
| `deepinfra` | `DEEPINFRA_API_KEY` |
| `openai-compatible` | an `endpoint`; a key only if `api_key_env` is set |
| `piper` | the `piper` program and `model_path` (a voice file) |
| `kittentts` | Python with the `kittentts` package |
| `neutts` | Python with `neuttsair`, `voice` (a reference recording) and `options.reference_text` |
| `command` | `tts_command`: any program |
| `plugin:<name>` | an enabled plugin with a `[voice]` section ([PLUGINS.md](PLUGINS.md)) |

| Transcription (`[voice.stt] provider`) | Needs |
|---|---|
| `whisper_cpp` | `whisper-cli` (or `whisper-cpp`, `main`) and `model_path` (a ggml model) |
| `whisper` | the `whisper` program |
| `command` | `stt_command`: any program |
| `groq` | `GROQ_API_KEY` |
| `openai` | `OPENAI_API_KEY` |
| `mistral` | `MISTRAL_API_KEY` |
| `xai` | `XAI_API_KEY` |
| `elevenlabs` | `ELEVENLABS_API_KEY` |
| `deepinfra` | `DEEPINFRA_API_KEY` |
| `openai-compatible` | an `endpoint` |
| `deepgram` | `DEEPGRAM_API_KEY` |
| `plugin:<name>` | an enabled plugin with a `[voice]` section |

With no provider named, speech tries the services whose key is set, then
Piper, then `edge`; transcription tries whisper.cpp, Whisper, then the
services whose key is set. A tool call may name a provider (`provider`).

Each provider has an optional table `[voice.providers.<name>]` with
`enabled`, `endpoint`, `api_key_env`, `model`, `voice`, `format`,
`stt_model`, `language`, `binary`, `model_path`, `tts_command`,
`stt_command`, `stt_stream_command`, `convert_command` and `options` (extra
request fields; for `deepgram` extra query parameters). A
table whose `kind` names a built-in provider adds another provider of that
kind under a new name:

```toml
[voice.tts]
provider = "narrator"

[voice.providers.narrator]
kind = "openai-compatible"
endpoint = "http://127.0.0.1:8880/v1"
voice = "af_sky"
```

Commands are argv templates, never run through a shell. Placeholders:
`{text}`, `{text_file}`, `{output}`, `{voice}`, `{model}`, `{format}`,
`{speed}` for speech (a command without `{text}` or `{text_file}` reads the
text on standard input; one without `{output}` writes the audio to standard
output); `{input}`, `{output_dir}`, `{output_base}`, `{model}`, `{language}`,
`{prompt}` for transcription (a JSON or text file in `{output_dir}`, else
what the program prints). An argument whose placeholder is empty is left
out together with the flag before it.

Local engines and recorders are programs the operator configured; they run
as the Starlings process, outside the agent's sandbox. Cloud requests made
for an agent go through the sandbox's network policy like any other driver
call; `edge` first asks its host through that policy, then opens its own
WebSocket.

## Settings

| Key | Default | Meaning |
|---|---|---|
| `[voice] enabled` | `true` | offer the voice tools, `/voice` and gateway voice |
| `auto_tts` | `"voice_only"` | speak replies: `off`, `voice_only` (when the person spoke) or `always` |
| `speak_replies` | `true` | in chat voice mode (`/voice on`), speak every reply |
| `voice_messages` | `true` | transcribe voice messages that reach the gateway |
| `record_command` | detected | recorder argv (`{output}`, `{seconds}`, `{silence}`); else sox `rec`, ffmpeg or arecord |
| `play_command` | detected | player argv (`{input}`); else afplay, ffplay, mpv, paplay or aplay |
| `stream_record_command` | detected | recorder argv that writes raw 16 kHz, 16-bit, mono PCM to standard output (`{seconds}`, `{silence}`), for realtime transcription and the wake word engines; else sox `rec`, ffmpeg or arecord |
| `stream_play_command` | detected | player argv that plays audio read from standard input (`{format}`), for realtime speech; else ffplay or mpv |
| `record_stop` | `"auto"` | `auto` (at silence where the recorder can tell), `silence` or `fixed` |
| `record_seconds` | `120` | longest recording |
| `silence_seconds` | `2` | silence that ends a recording |
| `command_timeout_seconds` | `300` | longest a local voice program may run |
| `request_timeout_seconds` | `120` | longest one service request may take |
| `[voice.tts] provider`, `voice`, `model`, `format` | unset | defaults of every speech call |
| `[voice.tts] speed_percent` | `100` | speaking speed |
| `[voice.tts] streaming` | `true` | `false`/`"off"`: one file; `true`/`"sentences"`: sentence by sentence so sound starts early; `"realtime"`: audio as the service sends it (see [Realtime](#realtime)) |
| `[voice.tts] max_text_length` | `0` | cut longer text (0: no limit) |
| `[voice.tts] chunk_chars` | `0` | characters per request (0: the provider's limit) |
| `[voice.tts] stream_chunk_chars` | `400` | characters per streamed piece |
| `[voice.stt] provider`, `model`, `language`, `prompt` | unset | defaults of every transcription |
| `[voice.stt] streaming` | `true` | `false`/`"off"`: one request; `true`/`"segments"`: long WAV recordings in segments, with partial text; `"realtime"`: the microphone streamed to the provider, words shown while you speak |
| `[voice.stt] segment_seconds` | `30` | length of one segment |
| `[voice.stt] max_file_bytes` | `0` | largest audio taken (0: no limit) |
| `[voice.wake_word] enabled` | `true` | allow `/voice wake` |
| `[voice.wake_word] engine` | `"phrase"` | `phrase` (also `transcript`: a phrase in transcribed speech), `openwakeword`, `sherpa` or `command` (see [Wake word](#wake-word)) |
| `[voice.wake_word] phrases` | `["hey starlings"]` | phrases of `phrase`, keywords of `sherpa` |
| `[voice.wake_word] models` | `[]` | `openwakeword` models: pre-trained names (`hey_jarvis`, `alexa`, `hey_mycroft` …) or `.onnx`/`.tflite` files; empty: `hey_jarvis` |
| `[voice.wake_word] model_dir` | unset | `sherpa` model directory; unset: `voice/sherpa-kws` in the data directory |
| `[voice.wake_word] model_url` | unset | archive `starlings voice models --download` fetches for `sherpa`; unset: the sherpa-onnx English keyword-spotting model |
| `[voice.wake_word] threshold_percent` | `0` | score a detection needs; 0: the engine's default (openWakeWord 50, sherpa 25) |
| `[voice.wake_word] python` | `python3` | interpreter of the built-in engines |
| `[voice.wake_word] command`, `match_text` | unset | the engine program (`command`; for a built-in engine it replaces our runner) and the text its line must contain (built-in engines: `DETECTED`) |
| `[voice.wake_word] window_seconds` | `3` | listening window of the `phrase` engine |
| `[voice.wake_word] timeout_seconds` | `0` | longest wait (0: no limit) |

## Voice mode in the chat

- `/voice` (or `/voice talk`) records until you stop speaking, transcribes
  and sends the words as your message.
- `/voice on` speaks every reply (`speak_replies`); `/voice off` stops.
- `/voice wake` waits for the wake word; what you say after it is sent.
- `/voice status` shows the providers, recorders, players and the wake word
  engine in use; `starlings voice` prints the same outside the chat.

A reply to a spoken message is spoken too while `auto_tts = "voice_only"`.

## Realtime

`streaming = "realtime"` uses the services' streaming interfaces in the
chat's voice mode:

- **Speech** (`[voice.tts]`): `openai`, `deepinfra` and `openai-compatible`
  stream the reply of `/audio/speech` as it is made; `elevenlabs` speaks
  over its WebSocket stream-input interface; `edge` sends audio as it comes.
  The audio is piped into one player that reads its input
  (`stream_play_command`, else ffplay or mpv) as it arrives. A WAV cannot be
  streamed, so `wav` or `pcm` is asked for as mp3. Without such a player the
  pieces are joined and played at the end; a provider that does not stream
  speaks sentence by sentence.
- **Transcription** (`[voice.stt]`): `/voice` streams the microphone through
  `stream_record_command` (raw PCM on standard output; sox, ffmpeg or
  arecord are detected) to `deepgram` (its live WebSocket, with interim
  results) or to a local engine set as `stt_stream_command`, and shows the
  words heard so far while you speak. Providers that do not stream get the
  whole recording when it ends.

A local realtime engine reads raw 16 kHz, 16-bit, mono PCM on standard
input and prints one line per result: `partial: TEXT` for words that may
still change, plain text for final words. For example, a small script
around a streaming recognizer:

```toml
[voice.stt]
provider = "live"
streaming = "realtime"

[voice.providers.live]
kind = "command"
stt_stream_command = ["python3", "/opt/asr/stream.py", "--model", "{model}"]
model_path = "/opt/asr/model"
```

Realtime is for the operator's own voice mode: an agent's `text_to_speech`
call always goes sentence by sentence through the sandbox's network policy,
because the streaming sockets are not the driver transport.

## Wake word

`/voice wake` (or `/wake`) waits for the wake word, then sends what you say
after it. Engines (`[voice.wake_word] engine`):

| Engine | How it hears | Needs |
|---|---|---|
| `phrase` | the phrases in transcribed speech, listening `window_seconds` at a time | any transcription provider |
| `openwakeword` | openWakeWord models on the microphone stream | Python 3 with `openwakeword` and `numpy` |
| `sherpa` | sherpa-onnx keyword spotting of `phrases` on the microphone stream | Python 3 with `sherpa-onnx` and `numpy`, and its model |
| `command` | any program that prints a line when it fires | `command` |

The built-in `openwakeword` and `sherpa` adapters run the engine's own
Python package with a small runner shipped in Starlings: the streaming
recorder's audio is piped into it and it prints `DETECTED <name>` when the
engine fires. Selecting the engine is all the configuration they need once
the package and the models are installed; the engines themselves are not
linked into Starlings (ONNX Runtime is a large native library), so they are
installed with pip:

```bash
python3 -m pip install openwakeword numpy     # or: sherpa-onnx numpy
starlings voice models                        # what is missing
starlings voice models --download             # fetch the models
```

`--download` asks openWakeWord to fetch its pre-trained models, and for
`sherpa` fetches the sherpa-onnx English keyword-spotting model (or
`model_url`) into `model_dir`, printing its SHA-256. Keywords for `sherpa`
are the `phrases`, turned into the model's tokens at start; a
`keywords.txt` in the model directory is used when `phrases` is empty.

```toml
[voice.wake_word]
engine = "openwakeword"
models = ["hey_jarvis"]
# threshold_percent = 60
```

## Voice plugins

A plugin with a `[voice]` section serves speech, transcription or both as
`plugin:<name>` ([PLUGINS.md](PLUGINS.md)):

```toml
[voice.tts]
provider = "plugin:beep-voice"

[voice.stt]
provider = "plugin:beep-voice"
```

It answers `starlings/voice/speak` (`text`, `voice`, `model`, `format`,
`speed_percent` → `audio` in base64 and its `format`) and
`starlings/voice/transcribe` (`audio` in base64, `file_name`, `mime`,
`model`, `language`, `prompt` → `text`, and optionally `language`,
`duration` in seconds and `segments` with `start`, `end` and `text`). The
plugin's program runs in the process sandbox with the network and variables
it was granted. An agent's `text_to_speech` or `transcribe_audio` call that
names it is served by it after the gate admitted the call.

## Voice notes in the gateway

The messaging gateway handles voice notes through one speech service,
`kernel::drivers::sound::SpeechService`, built from `[voice]`: a voice note
or audio file that arrives is transcribed with the `[voice.stt]` provider
when `voice_messages` is on (`SpeechService::transcribe`), and with
`auto_tts` asking for it the answer is also spoken with the `[voice.tts]`
provider (`SpeechService::speak`, `SpeechService::speaks`). The service
reaches providers as the operator, outside any agent's sandbox. Which
platforms send audio back is in [GATEWAY.md](GATEWAY.md).
