// Dictation in the card forms (docs/BEHAVIOR.md, B.5.1): the browser's Web Speech API turns
// speech into text, nothing reaches the server. These helpers are pure, so `node --test` can
// import this module; `mic.js` wires them to the buttons.

// The speech recognition constructor of `win`, or null when the browser has none or the page
// is not a secure context (the microphone is refused there anyway).
export function speechEngine(win) {
  if (!win || win.isSecureContext === false) return null;
  return win.SpeechRecognition || win.webkitSpeechRecognition || null;
}

// The language picker: "" follows the browser.
export const LANGS = [
  { code: "", label: "Browser language" },
  { code: "en-US", label: "English (US)" },
  { code: "en-GB", label: "English (UK)" },
  { code: "fr-FR", label: "Français" },
  { code: "de-DE", label: "Deutsch" },
  { code: "es-ES", label: "Español" },
];

// The recognition language: the picker's choice when it is one of LANGS, else the browser's.
export function resolveLang(stored, browserLang) {
  if (stored && LANGS.some((l) => l.code === stored)) return stored;
  return browserLang || "en-US";
}

const ENDS = /^([\s\S]*?)([.!?…。！？])(?=\s|$)/;
const KEEP_END = new Set(["?", "!", "？", "！"]);
const oneLine = (s) => s.replace(/\s+/g, " ").trim();

// Split dictated text into a title and a description. `segments` is the list of recognised
// results (or one string). The title is the first sentence of the first segment; an engine
// that adds no punctuation ends it at the first pause instead. A question or exclamation
// mark stays on the title, a full stop does not.
export function splitTitle(segments) {
  const segs = (Array.isArray(segments) ? segments : [segments || ""])
    .map((s) => s.trim())
    .filter(Boolean);
  if (segs.length === 0) return { title: "", description: "" };
  const first = segs[0];
  const m = first.match(ENDS);
  let title = first;
  let rest = segs.slice(1);
  if (m) {
    title = m[1] + (KEEP_END.has(m[2]) ? m[2] : "");
    rest = [first.slice(m[0].length), ...rest];
  }
  return { title: oneLine(title), description: rest.map((s) => s.trim()).filter(Boolean).join(" ") };
}

const PUNCT = /^[,.;:!?…)\]]/;

// Put `text` into `value` at `caret`, never over what is there: a space separates it from
// the words on either side, except before punctuation. Returns the new value and the caret
// after the inserted text.
export function insertAtCursor(value, caret, text) {
  const v = value || "";
  const c = Math.max(0, Math.min(caret ?? v.length, v.length));
  const t = (text || "").trim();
  if (!t) return { value: v, caret: c };
  const before = v.slice(0, c);
  const after = v.slice(c);
  const lead = before && !/\s$/.test(before) && !PUNCT.test(t) ? " " : "";
  const trail = after && !/^\s/.test(after) && !PUNCT.test(after) ? " " : "";
  return { value: before + lead + t + trail + after, caret: c + lead.length + t.length };
}

// Add `text` as a new line at the end of `value`.
export function appendParagraph(value, text) {
  const t = (text || "").trim();
  if (!t) return value || "";
  const base = (value || "").replace(/\s+$/, "");
  return base ? `${base}\n${t}` : t;
}

// The final segments and the interim text of a SpeechRecognitionResultList (or an array of
// results shaped like one).
export function transcript(results) {
  const finals = [];
  let interim = "";
  for (let i = 0; i < (results ? results.length : 0); i++) {
    const r = results[i];
    const text = (r && r[0] && r[0].transcript) || "";
    if (r.isFinal) finals.push(text);
    else interim += text;
  }
  return { finals, interim };
}

// Quick capture: the first sentence goes into the title at its caret, the rest is appended
// to the description. `start` holds the fields as they were when dictation began.
export function quickFill(start, segments) {
  const { title, description } = splitTitle(segments);
  const t = insertAtCursor(start.title, start.titleCaret, title);
  return { title: t.value, titleCaret: t.caret, description: appendParagraph(start.description, description) };
}

// The message for a SpeechRecognition `error` event; "" for an abort the user asked for.
export function dictationError(code) {
  switch (code) {
    case "aborted":
      return "";
    case "not-allowed":
    case "service-not-allowed":
      return "Microphone access was denied. Allow the microphone for this site in the browser's settings, then try again.";
    case "audio-capture":
      return "No microphone was found. Connect one or choose one in the system settings.";
    case "no-speech":
      return "No speech was heard. Click the microphone and try again.";
    case "network":
      return "Speech recognition failed: this browser needs a network connection to recognise speech.";
    case "language-not-supported":
      return "This browser cannot recognise the chosen language. Pick another one in Settings › Dictation.";
    default:
      return `Speech recognition failed (${code}).`;
  }
}

// One line for the on-device status (`SpeechRecognition.available()`), or null when the
// browser has no such check.
export function onDeviceNote(status) {
  switch (status) {
    case "available":
      return "Speech is recognised on this device.";
    case "downloadable":
      return "On-device recognition needs a language pack. Download it to keep the audio on this device.";
    case "downloading":
      return "Downloading the language pack…";
    case "unavailable":
      return "On-device recognition is not available for this language, so the browser's online service is used.";
    default:
      return "This browser does not offer on-device recognition.";
  }
}
