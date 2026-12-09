#!/usr/bin/env python3
"""A voice provider plugin: speech is one beep per word, a transcription
describes the recording. Standard library only; replace the two functions
with a real engine."""
import base64
import io
import json
import math
import struct
import sys
import wave

RATE = 16000
TOOLS = []


def speak(text):
    """A WAV with a short beep for every word."""
    frames = bytearray()
    for _ in text.split():
        for n in range(RATE // 8):
            frames += struct.pack("<h", int(8000 * math.sin(2 * math.pi * 660 * n / RATE)))
        frames += bytes(2 * (RATE // 16))
    out = io.BytesIO()
    with wave.open(out, "wb") as audio:
        audio.setnchannels(1)
        audio.setsampwidth(2)
        audio.setframerate(RATE)
        audio.writeframes(bytes(frames))
    return out.getvalue()


def transcribe(data, file_name):
    """What a real engine would hear; here the recording's length."""
    try:
        with wave.open(io.BytesIO(data), "rb") as audio:
            seconds = audio.getnframes() / float(audio.getframerate())
    except (wave.Error, EOFError):
        return {"text": "a recording of %d bytes (%s)" % (len(data), file_name)}
    return {"text": "a recording of %.1f seconds" % seconds, "duration": seconds}


def handle(method, params):
    if method == "initialize":
        return {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                "serverInfo": {"name": "beep-voice", "version": "1.0.0"}}
    if method == "ping":
        return {}
    if method == "tools/list":
        return {"tools": TOOLS}
    if method == "starlings/voice/speak":
        audio = speak(str(params.get("text", "")))
        return {"audio": base64.b64encode(audio).decode(), "format": "wav"}
    if method == "starlings/voice/transcribe":
        data = base64.b64decode(str(params.get("audio", "")))
        return transcribe(data, str(params.get("file_name", "")))
    raise KeyError(method)


def main():
    for line in sys.stdin:
        try:
            message = json.loads(line)
        except ValueError:
            continue
        if "id" not in message:
            continue
        try:
            reply = {"jsonrpc": "2.0", "id": message["id"],
                     "result": handle(message.get("method"), message.get("params") or {})}
        except KeyError as error:
            reply = {"jsonrpc": "2.0", "id": message["id"],
                     "error": {"code": -32601, "message": "method not found: %s" % error}}
        except ValueError as error:
            reply = {"jsonrpc": "2.0", "id": message["id"],
                     "error": {"code": -32602, "message": str(error)}}
        sys.stdout.write(json.dumps(reply) + "\n")
        sys.stdout.flush()


main()
