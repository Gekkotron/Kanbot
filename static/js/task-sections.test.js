import { test } from "node:test";
import assert from "node:assert/strict";
import { linkHref, linkLabel, renderLinks, renderWorker } from "./task-sections.js";

// Just enough DOM for renderLinks: a #m-links container that collects anchors.
// An anchor's href is only "set" once something assigns it, like in a browser.
function fakeDom() {
  const container = { innerHTML: "", children: [], appendChild(c) { this.children.push(c); } };
  globalThis.document = {
    querySelector: (sel) => (sel === "#m-links" ? container : null),
    createElement: (tag) => {
      const el = { tag, attrs: {} };
      Object.defineProperty(el, "href", {
        get() { return this.attrs.href; },
        set(v) { this.attrs.href = String(v); },
      });
      return el;
    },
  };
  return container;
}

test("url and pr links keep their http(s) value as href", () => {
  assert.equal(linkHref({ type: "url", value: "https://example.com/a" }), "https://example.com/a");
  assert.equal(linkHref({ type: "pr", value: "http://github.com/o/r/pull/1" }), "http://github.com/o/r/pull/1");
  assert.equal(linkHref({ type: "url", value: "HTTPS://Example.com" }), "HTTPS://Example.com");
});

test("a non-http(s) url or pr value gets no href", () => {
  for (const value of [
    "javascript:alert(1)", " javascript:alert(1)", "JaVaScRiPt:alert(1)",
    "data:text/html,<script>alert(1)</script>", "vbscript:x", "//evil.example", "", null,
  ]) {
    assert.equal(linkHref({ type: "url", value }), "", `url ${value}`);
    assert.equal(linkHref({ type: "pr", value }), "", `pr ${value}`);
  }
});

test("other link types never get an href, even with an http(s) value", () => {
  assert.equal(linkHref({ type: "branch", value: "https://example.com" }), "");
  assert.equal(linkHref({ type: "commit", value: "abc123" }), "");
});

test("renderLinks links http(s) values and leaves javascript: and data: as plain text", () => {
  const box = fakeDom();
  renderLinks([
    { type: "pr", value: "https://github.com/o/r/pull/7" },
    { type: "url", value: "javascript:fetch('/api/tasks')" },
    { type: "pr", value: "data:text/html,<script>alert(1)</script>" },
    { type: "url", value: "https://example.com" },
  ]);
  assert.equal(box.children.length, 4);
  const [pr, js, data, url] = box.children;
  assert.equal(pr.href, "https://github.com/o/r/pull/7");
  assert.equal(url.href, "https://example.com");
  assert.equal(js.href, undefined);
  assert.equal(data.href, undefined);
  // The raw value is still shown, escaped, so the human sees what was linked.
  assert.match(js.innerHTML, /javascript:fetch\(&#39;\/api\/tasks&#39;\)|javascript:fetch\('\/api\/tasks'\)/);
  assert.doesNotMatch(data.innerHTML, /<script>/);
  assert.equal(js.title, "javascript:fetch('/api/tasks')");
});

test("renderLinks clears the previous links and accepts no links", () => {
  const box = fakeDom();
  box.innerHTML = "old";
  renderLinks(null);
  assert.equal(box.innerHTML, "");
  assert.equal(box.children.length, 0);
});

test("a GitHub PR URL reads as owner/repo#n", () => {
  assert.equal(linkLabel({ value: "https://github.com/o/r/pull/12" }), "o/r#12");
  assert.equal(linkLabel({ value: "javascript:alert(1)" }), "javascript:alert(1)");
});

test("the worker section shows a CLI row only for a worker that is not on Claude", () => {
  const field = { hidden: true };
  const el = { innerHTML: "" };
  globalThis.document = { querySelector: (sel) => (sel === "#m-worker-field" ? field : sel === "#m-worker" ? el : null) };
  const a = { state: "working" };
  renderWorker(a, { started: "2026-12-08T10:00:00+00:00", provider: "codex" });
  assert.match(el.innerHTML, /<dt>CLI<\/dt><dd>Codex<\/dd>/);
  renderWorker(a, { started: "2026-12-08T10:00:00+00:00", provider: "claude" });
  assert.doesNotMatch(el.innerHTML, /<dt>CLI<\/dt>/);
});
