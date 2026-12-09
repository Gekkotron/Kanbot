/* Dictation buttons (docs/BEHAVIOR.md, B.5.1). A button `[data-mic-for=<field id>]` dictates
 * into that field at its caret; with `data-mic-mode="quick"` and `data-mic-rest=<field id>`
 * the first sentence goes to the field and the rest to the second one. Click to start, click
 * again to stop, Esc cancels; clicking another mic keeps the text and moves on. The browser
 * recognises the speech; Kanbot never gets audio. */

import { $, $$, LS, toast } from "./core.js";
import {
  speechEngine, resolveLang, LANGS, transcript, quickFill, insertAtCursor, dictationError, onDeviceNote,
} from "./dictation.js";

const Engine = speechEngine(globalThis);
const localStatus = new Map();   // lang -> last SpeechRecognition.available() answer
let session = null;

export const dictationSupported = () => Engine !== null;

export function dictationLang() {
  return resolveLang(localStorage.getItem(LS.DICTATION_LANG), navigator.language);
}

// Stop any dictation and put its fields back as they were (a dialog is closing).
export function cancelDictation() {
  if (session) cancel(session);
}

export function initDictation() {
  initSettings();
  if (!Engine) return;
  $$("[data-mic-for]").forEach((btn) => {
    btn.hidden = false;
    btn.title = `${btn.getAttribute("aria-label")} (click to start, click again to stop, Esc cancels)`;
    btn.addEventListener("click", () => toggle(btn));
  });
  refreshLocal();
}

function toggle(btn) {
  const s = session;
  if (s && s.btn === btn) return stop(s);
  if (s) commit(s);   // switching mics keeps what the first one wrote
  start(btn);
}

function start(btn) {
  const field = document.getElementById(btn.dataset.micFor);
  const rest = btn.dataset.micRest ? document.getElementById(btn.dataset.micRest) : null;
  if (!field) return;
  const fields = rest ? [field, rest] : [field];
  const rec = new Engine();
  const lang = dictationLang();
  rec.lang = lang;
  rec.continuous = true;
  rec.interimResults = true;
  // Keep the audio on the device where the browser can (Chrome's processLocally).
  if ("processLocally" in rec && localStatus.get(lang) === "available") rec.processLocally = true;
  const s = {
    btn, rec, field, rest, fields,
    values: fields.map((f) => f.value),
    // A field keeps its selection after the click moves focus to the button. Dictation never
    // replaces a selection: it goes in after it.
    caret: field.selectionEnd ?? field.value.length,
    finals: [], shown: [], error: null, cancelled: false, switched: false, done: false,
  };
  session = s;
  rec.onresult = (e) => {
    const { finals, interim } = transcript(e.results);
    s.finals = finals;
    s.shown = interim ? [...finals, interim] : finals;
    render(s, s.shown);
  };
  rec.onerror = (e) => { s.error = e.error; };
  rec.onend = () => finish(s);
  fields.forEach((f) => { f.readOnly = true; });
  btn.classList.add("mic--on");
  btn.setAttribute("aria-pressed", "true");
  s.onKey = (e) => {
    if (e.key !== "Escape") return;
    e.preventDefault();
    e.stopPropagation();   // Esc cancels the dictation, not the dialog
    cancel(s);
  };
  window.addEventListener("keydown", s.onKey, true);
  try {
    rec.start();
  } catch (e) {
    s.error = e.name === "NotAllowedError" ? "not-allowed" : (e.message || "start");
    finish(s);
  }
}

// Write the text recognised so far into the fields, from their values at the start.
function render(s, segments) {
  if (s.rest) {
    const r = quickFill({ title: s.values[0], titleCaret: s.caret, description: s.values[1] }, segments);
    s.field.value = r.title;
    s.rest.value = r.description;
    s.end = r.titleCaret;
  } else {
    const text = segments.map((t) => t.trim()).filter(Boolean).join(" ");
    const r = insertAtCursor(s.values[0], s.caret, text);
    s.field.value = r.value;
    s.end = r.caret;
  }
  s.fields.forEach((f) => f.dispatchEvent(new Event("input", { bubbles: true })));
}

function stop(s) {
  s.btn.classList.add("mic--stopping");
  try { s.rec.stop(); } catch { /* already ended */ }
  s.timer = setTimeout(() => finish(s), 4000);   // in case the engine never sends `end`
}

// End the session now and keep the text on screen: another mic takes over. The engine is cut
// off, so the interim text stays too, rather than vanish under the user's eyes.
function commit(s) {
  s.switched = true;
  s.finals = s.shown;
  try { s.rec.abort(); } catch { /* already ended */ }
  finish(s);
}

function cancel(s) {
  s.cancelled = true;
  try { s.rec.abort(); } catch { /* already ended */ }
  finish(s);
}

function finish(s) {
  if (s.done) return;
  s.done = true;
  if (session === s) session = null;
  clearTimeout(s.timer);
  window.removeEventListener("keydown", s.onKey, true);
  s.rec.onresult = s.rec.onerror = s.rec.onend = null;
  if (s.cancelled) {
    s.fields.forEach((f, i) => { f.value = s.values[i]; f.dispatchEvent(new Event("input", { bubbles: true })); });
  } else {
    render(s, s.finals);   // interim text that never became final is dropped
  }
  s.fields.forEach((f) => { f.readOnly = false; });
  s.btn.classList.remove("mic--on", "mic--stopping");
  s.btn.setAttribute("aria-pressed", "false");
  const msg = s.cancelled ? "" : dictationError(s.error);
  if (s.error && msg) toast(msg, "err");
  // The focus goes back to the field, unless another mic is taking over.
  if (!s.cancelled && !s.switched && s.field.offsetParent !== null) {
    s.field.focus();
    const at = s.end ?? s.caret;
    s.field.setSelectionRange(at, at);
  }
}

// ------------------------------------------------------- Settings › Dictation

function initSettings() {
  const select = $("#s-dictation-lang");
  if (!select) return;
  select.innerHTML = "";
  for (const l of LANGS) select.add(new Option(l.label, l.code));
  select.value = localStorage.getItem(LS.DICTATION_LANG) || "";
  if (select.selectedIndex < 0) select.value = "";
  select.addEventListener("change", () => {
    localStorage.setItem(LS.DICTATION_LANG, select.value);
    refreshLocal();
  });
  $("#s-dictation-support").textContent = Engine
    ? "Click the microphone next to a card's title or description and speak. Applies immediately."
    : "This browser has no speech recognition, so the microphone buttons are hidden.";
  select.disabled = !Engine;
  $("#btn-dictation-download").addEventListener("click", downloadLocal);
  $("#btn-settings").addEventListener("click", refreshLocal);
}

// Ask the browser whether it can recognise the chosen language on the device.
async function refreshLocal() {
  const box = $("#s-dictation-local");
  if (!box || !Engine) return;
  const lang = dictationLang();
  let status = null;
  if (typeof Engine.available === "function") {
    try {
      status = await Engine.available({ langs: [lang], processLocally: true });
    } catch {
      status = null;
    }
  }
  if (status) localStatus.set(lang, status);
  box.hidden = false;
  $("#s-dictation-local-text").textContent = onDeviceNote(status);
  $("#btn-dictation-download").hidden = status !== "downloadable";
}

async function downloadLocal() {
  const lang = dictationLang();
  const btn = $("#btn-dictation-download");
  btn.disabled = true;
  $("#s-dictation-local-text").textContent = onDeviceNote("downloading");
  try {
    const ok = await Engine.install({ langs: [lang], processLocally: true });
    if (!ok) toast(`The ${lang} language pack could not be installed`, "err");
  } catch (e) {
    toast(`The ${lang} language pack could not be installed: ${e.message}`, "err");
  } finally {
    btn.disabled = false;
    refreshLocal();
  }
}
