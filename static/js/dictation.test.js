import { test } from "node:test";
import assert from "node:assert/strict";
import {
  speechEngine, splitTitle, insertAtCursor, appendParagraph, transcript, quickFill,
  resolveLang, LANGS, dictationError, onDeviceNote,
} from "./dictation.js";

test("the engine is the standard constructor, or the webkit one, in a secure context", () => {
  function SR() {}
  function WSR() {}
  assert.equal(speechEngine({ SpeechRecognition: SR, webkitSpeechRecognition: WSR, isSecureContext: true }), SR);
  assert.equal(speechEngine({ webkitSpeechRecognition: WSR, isSecureContext: true }), WSR);
  assert.equal(speechEngine({ isSecureContext: true }), null);
  assert.equal(speechEngine({ SpeechRecognition: SR, isSecureContext: false }), null);
  assert.equal(speechEngine(undefined), null);
});

test("the first sentence is the title and the rest the description", () => {
  assert.deepEqual(
    splitTitle(["Fix the login timeout. It fails after two minutes on Safari."]),
    { title: "Fix the login timeout", description: "It fails after two minutes on Safari." },
  );
  assert.deepEqual(splitTitle("Why does it crash? Nobody knows!"), { title: "Why does it crash?", description: "Nobody knows!" });
  assert.deepEqual(splitTitle("Version 3.5 is slow"), { title: "Version 3.5 is slow", description: "" });
});

test("without punctuation the first recognised segment is the title", () => {
  assert.deepEqual(
    splitTitle(["Fix the login timeout", " it fails after two minutes on Safari"]),
    { title: "Fix the login timeout", description: "it fails after two minutes on Safari" },
  );
  assert.deepEqual(splitTitle(["just a title"]), { title: "just a title", description: "" });
});

test("the title is trimmed to a single line", () => {
  assert.deepEqual(splitTitle("  Ship\nthe   thing  "), { title: "Ship the thing", description: "" });
  assert.deepEqual(splitTitle([]), { title: "", description: "" });
});

test("dictated text goes in at the cursor with spaces around it", () => {
  assert.deepEqual(insertAtCursor("", 0, "hello"), { value: "hello", caret: 5 });
  assert.deepEqual(insertAtCursor("Fix", 3, "the bug"), { value: "Fix the bug", caret: 11 });
  assert.deepEqual(insertAtCursor("Fix bug", 3, "the"), { value: "Fix the bug", caret: 7 });
  assert.deepEqual(insertAtCursor("Fix ", 4, "it"), { value: "Fix it", caret: 6 });
  assert.deepEqual(insertAtCursor("a\n", 2, "b"), { value: "a\nb", caret: 3 });
});

test("punctuation attaches to the word before it, and empty text changes nothing", () => {
  assert.deepEqual(insertAtCursor("Done", 4, ", really"), { value: "Done, really", caret: 12 });
  assert.deepEqual(insertAtCursor("keep", 2, "  "), { value: "keep", caret: 2 });
  assert.deepEqual(insertAtCursor("abc", 99, "d"), { value: "abc d", caret: 5 });
});

test("the rest of a quick capture is added as a new paragraph", () => {
  assert.equal(appendParagraph("", "more"), "more");
  assert.equal(appendParagraph("first\n\n", "more"), "first\nmore");
  assert.equal(appendParagraph("first", ""), "first");
});

test("the transcript separates final segments from the interim text", () => {
  const r = (text, isFinal) => Object.assign([{ transcript: text }], { isFinal });
  assert.deepEqual(transcript([r("Fix it.", true), r(" Now", false), r(" please", false)]), {
    finals: ["Fix it."], interim: " Now please",
  });
  assert.deepEqual(transcript([]), { finals: [], interim: "" });
});

test("quick capture fills the title at its cursor and appends the rest to the description", () => {
  const start = { title: "", titleCaret: 0, description: "" };
  assert.deepEqual(quickFill(start, ["Fix the login timeout. It fails after two minutes on Safari."]), {
    title: "Fix the login timeout", titleCaret: 21, description: "It fails after two minutes on Safari.",
  });
  const typed = { title: "Urgent:", titleCaret: 7, description: "Seen twice." };
  assert.deepEqual(quickFill(typed, ["fix it. Logs attached."]), {
    title: "Urgent: fix it", titleCaret: 14, description: "Seen twice.\nLogs attached.",
  });
});

test("the language follows the picker, else the browser", () => {
  assert.equal(resolveLang("fr-FR", "en-GB"), "fr-FR");
  assert.equal(resolveLang("", "de-DE"), "de-DE");
  assert.equal(resolveLang("xx-YY", "en-GB"), "en-GB");
  assert.equal(resolveLang(null, ""), "en-US");
  assert.ok(LANGS.some((l) => l.code === "en-US") && LANGS.some((l) => l.code === "fr-FR"));
  assert.equal(LANGS[0].code, "");
});

test("errors read as sentences; an abort is silent", () => {
  assert.match(dictationError("not-allowed"), /Microphone access was denied/);
  assert.match(dictationError("service-not-allowed"), /denied/);
  assert.match(dictationError("audio-capture"), /No microphone/);
  assert.match(dictationError("no-speech"), /No speech/);
  assert.match(dictationError("network"), /network/);
  assert.match(dictationError("language-not-supported"), /language/);
  assert.match(dictationError("weird"), /weird/);
  assert.equal(dictationError("aborted"), "");
});

test("the on-device note says what the browser offers", () => {
  assert.match(onDeviceNote("available"), /on this device/);
  assert.match(onDeviceNote("downloadable"), /Download/);
  assert.match(onDeviceNote("downloading"), /Downloading/);
  assert.match(onDeviceNote("unavailable"), /not available/);
  assert.match(onDeviceNote(null), /does not offer/);
});
