/**
 * Read-aloud with the operating system's voices (Web Speech API in the
 * webview: on Windows the local Microsoft voices). Nothing leaves the
 * computer.
 */

const VOICE_KEY = 'buro.voice';
const RATE_KEY = 'buro.voiceRate';

export function speechSupported(): boolean {
  return typeof window !== 'undefined' && 'speechSynthesis' in window && 'SpeechSynthesisUtterance' in window;
}

function read(key: string): string | null {
  try {
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
}

function write(key: string, value: string) {
  try {
    window.localStorage.setItem(key, value);
  } catch {
    // Storage may be unavailable; the preference just isn't remembered.
  }
}

/** Voices for the given language prefix (default Portuguese), best first. */
export function listVoices(lang = 'pt'): SpeechSynthesisVoice[] {
  if (!speechSupported()) return [];
  const all = window.speechSynthesis.getVoices();
  const match = all.filter((v) => v.lang.toLowerCase().startsWith(lang));
  // Prefer pt-BR, then local (offline) voices.
  return (match.length ? match : all).sort(
    (a, b) =>
      Number(b.lang.toLowerCase() === 'pt-br') - Number(a.lang.toLowerCase() === 'pt-br') ||
      Number(b.localService) - Number(a.localService),
  );
}

/** Resolves once the voice list is loaded (it arrives asynchronously). */
export function voicesReady(): Promise<SpeechSynthesisVoice[]> {
  return new Promise((resolve) => {
    if (!speechSupported()) return resolve([]);
    const now = listVoices();
    if (now.length) return resolve(now);
    const done = () => resolve(listVoices());
    window.speechSynthesis.addEventListener('voiceschanged', done, { once: true });
    setTimeout(done, 1500);
  });
}

export function preferredVoiceName(): string | null {
  return read(VOICE_KEY);
}
export function setPreferredVoice(name: string) {
  write(VOICE_KEY, name);
}
export function preferredRate(): number {
  const r = Number(read(RATE_KEY));
  return r >= 0.5 && r <= 2 ? r : 1;
}
export function setPreferredRate(rate: number) {
  write(RATE_KEY, String(rate));
}

/** Markdown → plain text that sounds natural (code blocks are skipped). */
export function speakableText(markdown: string): string {
  return markdown
    .replace(/<think>[\s\S]*?<\/think>/g, ' ')
    .replace(/```[\s\S]*?```/g, ' (trecho de código) ')
    .replace(/`([^`]+)`/g, '$1')
    .replace(/!\[[^\]]*\]\([^)]*\)/g, ' ')
    .replace(/\[([^\]]+)\]\([^)]*\)/g, '$1')
    .replace(/^\s{0,3}#{1,6}\s+/gm, '')
    .replace(/^\s*[-*+]\s+/gm, '')
    .replace(/^\s*\|.*\|\s*$/gm, ' ')
    .replace(/[*_~>#|]/g, '')
    .replace(/\[(\d+)\]/g, '')
    .replace(/\s+/g, ' ')
    .trim();
}

let current: SpeechSynthesisUtterance | null = null;

export function stopSpeaking() {
  if (!speechSupported()) return;
  current = null;
  window.speechSynthesis.cancel();
}

/** Speaks `markdown`; `onEnd` runs when it finishes or is stopped. */
export function speak(markdown: string, onEnd: () => void) {
  if (!speechSupported()) return onEnd();
  stopSpeaking();
  const text = speakableText(markdown);
  if (!text) return onEnd();
  const u = new SpeechSynthesisUtterance(text);
  const voices = listVoices();
  const name = preferredVoiceName();
  const voice = voices.find((v) => v.name === name) ?? voices[0];
  if (voice) {
    u.voice = voice;
    u.lang = voice.lang;
  } else {
    u.lang = 'pt-BR';
  }
  u.rate = preferredRate();
  const finish = () => {
    if (current === u) current = null;
    onEnd();
  };
  u.onend = finish;
  u.onerror = finish;
  current = u;
  window.speechSynthesis.speak(u);
}
