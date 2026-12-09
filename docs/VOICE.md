# Voice

Starlings speaks and listens through the `sound` driver family
(`crates/kernel/src/drivers/sound.rs`):

- the agent tools `text_to_speech` (text to an audio file) and
  `transcribe_audio` (an audio file of the workspace to text), in the `tts`
  toolset;
- voice mode in the chat (`/voice`);
- voice messages in and out through the messaging gateway.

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

With no provider named, speech tries the services whose key is set, then
Piper, then `edge`; transcription tries whisper.cpp, Whisper, then the
services whose key is set. A tool call may name a provider (`provider`).

Each provider has an optional table `[voice.providers.<name>]` with
`enabled`, `endpoint`, `api_key_env`, `model`, `voice`, `format`,
`stt_model`, `language`, `binary`, `model_path`, `tts_command`,
`stt_command`, `convert_command` and `options` (extra request fields). A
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
| `record_stop` | `"auto"` | `auto` (at silence where the recorder can tell), `silence` or `fixed` |
| `record_seconds` | `120` | longest recording |
| `silence_seconds` | `2` | silence that ends a recording |
| `command_timeout_seconds` | `300` | longest a local voice program may run |
| `request_timeout_seconds` | `120` | longest one service request may take |
| `[voice.tts] provider`, `voice`, `model`, `format` | unset | defaults of every speech call |
| `[voice.tts] speed_percent` | `100` | speaking speed |
| `[voice.tts] streaming` | `true` | speak sentence by sentence so sound starts early |
| `[voice.tts] max_text_length` | `0` | cut longer text (0: no limit) |
| `[voice.tts] chunk_chars` | `0` | characters per request (0: the provider's limit) |
| `[voice.tts] stream_chunk_chars` | `400` | characters per streamed piece |
| `[voice.stt] provider`, `model`, `language`, `prompt` | unset | defaults of every transcription |
| `[voice.stt] streaming` | `true` | transcribe long WAV recordings in segments, with partial text |
| `[voice.stt] segment_seconds` | `30` | length of one segment |
| `[voice.stt] max_file_bytes` | `0` | largest audio taken (0: no limit) |
| `[voice.wake_word] enabled` | `true` | allow `/voice wake` |
| `[voice.wake_word] engine` | `"transcript"` | `transcript` (a phrase in transcribed speech) or `command` (an engine program such as openWakeWord, sherpa-onnx or Porcupine behind a script, which prints a line when it fires) |
| `[voice.wake_word] phrases` | `["hey starlings"]` | phrases of the transcript engine |
| `[voice.wake_word] command`, `match_text` | unset | the engine program and the text its line must contain |
| `[voice.wake_word] window_seconds` | `3` | listening window of the transcript engine |
| `[voice.wake_word] timeout_seconds` | `0` | longest wait (0: no limit) |

## Voice mode in the chat

- `/voice` (or `/voice talk`) records until you stop speaking, transcribes
  and sends the words as your message.
- `/voice on` speaks every reply (`speak_replies`); `/voice off` stops.
- `/voice wake` waits for the wake word; what you say after it is sent.
- `/voice status` shows the providers, recorder and player in use.

A reply to a spoken message is spoken too while `auto_tts = "voice_only"`.

## Voice messages in the gateway

A voice note or audio file sent on Telegram, Discord, Slack or email is saved
in the conversation's workspace and, with `voice_messages` on, transcribed:
the agent receives `[Voice message, transcribed] …`. With `auto_tts` asking
for it, the written answer is followed by the same answer as audio (a voice
note on Telegram for Opus audio, an audio file otherwise; Discord gets a file;
Slack and email answers stay text). The gateway uses the API in
`kernel::drivers::sound`: `transcribe`, `speak` and `speaks_reply`.
