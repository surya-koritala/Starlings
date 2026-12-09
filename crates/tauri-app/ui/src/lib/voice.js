// Voice input (speech recognition) and read-aloud (speech synthesis) in the
// browser or the desktop web view, where the engine provides them.

import { writable } from 'svelte/store';

const KEY = 'starlings-voice';
const DEFAULTS = { readAloud: false, rate: 1, voice: '' };

function load() {
  try { return { ...DEFAULTS, ...JSON.parse(globalThis.localStorage?.getItem(KEY) ?? '{}') }; } catch { return { ...DEFAULTS }; }
}

export const voicePrefs = writable(load());
voicePrefs.subscribe(value => { try { globalThis.localStorage?.setItem(KEY, JSON.stringify(value)); } catch {} });

const Recognition = () => globalThis.SpeechRecognition ?? globalThis.webkitSpeechRecognition;
export const canListen = () => Boolean(Recognition());
export const canSpeak = () => Boolean(globalThis.speechSynthesis);

// Listen once; `onText(text, final)` receives what is heard. Returns a stop
// function, or null when this engine cannot listen.
export function listen(language, onText, onEnd = () => {}) {
  const Engine = Recognition();
  if (!Engine) return null;
  const engine = new Engine();
  engine.lang = language;
  engine.interimResults = true;
  engine.continuous = false;
  engine.onresult = event => {
    const result = event.results[event.results.length - 1];
    onText(result[0].transcript, result.isFinal);
  };
  engine.onerror = event => onEnd(event.error);
  engine.onend = () => onEnd(null);
  engine.start();
  return () => engine.stop();
}

// Text without the markup that reads badly aloud.
export function speakable(markdown) {
  return String(markdown ?? '')
    .replace(/```[\s\S]*?```/g, ' ')
    .replace(/`([^`]*)`/g, '$1')
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/[*_#>~|]+/g, ' ')
    .replace(/\s+/g, ' ')
    .trim();
}

export function speak(text, { language, rate = 1, voice = '' } = {}) {
  if (!canSpeak()) return false;
  const utterance = new SpeechSynthesisUtterance(speakable(text));
  if (language) utterance.lang = language;
  utterance.rate = rate;
  const chosen = voice && speechSynthesis.getVoices().find(item => item.name === voice);
  if (chosen) utterance.voice = chosen;
  speechSynthesis.cancel();
  speechSynthesis.speak(utterance);
  return true;
}

export const stopSpeaking = () => globalThis.speechSynthesis?.cancel();
