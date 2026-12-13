/* Capture the Agents drawer of the demo board with its made-up usage (scripts/demo-agents.mjs).
   Chrome's --screenshot cannot click, so this drives headless Chrome over the DevTools
   protocol (Node 22 or later, for the global WebSocket):

     node scripts/shot-agents.mjs CHROME URL OUT_FILE WIDTH HEIGHT PROFILE_DIR

   It opens URL, clicks the Agents button, waits for the usage chart and writes a PNG at
   twice the size. Called by scripts/screenshots.sh, which serves the demo board. */

import { spawn } from "node:child_process";
import { writeFileSync } from "node:fs";
import { demoAgents, fetchOverride } from "./demo-agents.mjs";

const [chrome, url, out, width, height, profile] = process.argv.slice(2);
if (!profile) {
  console.error("usage: shot-agents.mjs CHROME URL OUT_FILE WIDTH HEIGHT PROFILE_DIR");
  process.exit(2);
}
if (typeof globalThis.WebSocket !== "function") {
  console.error("shot-agents: needs Node 22 or later (for the global WebSocket)");
  process.exit(2);
}

const proc = spawn(chrome, ["--headless=new", "--disable-gpu", "--hide-scrollbars",
  "--no-first-run", "--no-default-browser-check", "--remote-debugging-port=0",
  `--user-data-dir=${profile}`, "about:blank"], { stdio: ["ignore", "ignore", "pipe"] });
// Whatever ends this script (fail(), an uncaught error, a rejected await), Chrome goes too:
// it is not detached, and the caller deletes its profile dir next.
process.on("exit", () => {
  if (proc.exitCode === null && proc.signalCode === null) proc.kill();
});

function fail(msg) {
  console.error(`shot-agents: ${msg}`);
  proc.kill();
  process.exit(1);
}
setTimeout(() => fail("timed out"), 60000).unref();

// The browser's DevTools address, printed on stderr at start.
const endpoint = await new Promise((resolve) => {
  let text = "";
  proc.stderr.on("data", (d) => {
    text += d;
    const m = text.match(/DevTools listening on (ws:\/\/\S+)/);
    if (m) resolve(m[1]);
  });
  proc.on("exit", () => fail(`Chrome exited: ${text.trim().slice(-300)}`));
});

const ws = new WebSocket(endpoint);
// Only a failed connect is fatal here. Chrome drops the socket on Browser.close without a
// close frame, which fires an `error` event on every successful run.
await new Promise((resolve) => {
  ws.onopen = () => {
    ws.onerror = null;
    resolve();
  };
  ws.onerror = () => fail("DevTools connection failed");
});
let nextId = 0;
const pending = new Map();
const listeners = [];
ws.onmessage = (e) => {
  const msg = JSON.parse(e.data);
  if (msg.id && pending.has(msg.id)) {
    const { resolve, method } = pending.get(msg.id);
    pending.delete(msg.id);
    if (msg.error) fail(`${method}: ${msg.error.message}`);
    resolve(msg.result);
  } else if (msg.method) {
    listeners.forEach((l) => l(msg));
  }
};
const send = (method, params = {}, sessionId) => new Promise((resolve) => {
  const id = ++nextId;
  pending.set(id, { resolve, method });
  ws.send(JSON.stringify({ id, method, params, ...(sessionId ? { sessionId } : {}) }));
});

const { targetId } = await send("Target.createTarget", { url: "about:blank" });
const { sessionId } = await send("Target.attachToTarget", { targetId, flatten: true });
const page = (method, params) => send(method, params, sessionId);

await page("Page.enable");
await page("Emulation.setDeviceMetricsOverride",
  { width: Number(width), height: Number(height), deviceScaleFactor: 2, mobile: false });
await page("Page.addScriptToEvaluateOnNewDocument", { source: fetchOverride(demoAgents()) });
const loaded = new Promise((resolve) => listeners.push((m) => {
  if (m.method === "Page.loadEventFired" && m.sessionId === sessionId) resolve();
}));
await page("Page.navigate", { url });
await loaded;

// Polls in the page until `check` is true, then runs `then`; false after 15 s.
async function inPage(check, then = "") {
  const { result } = await page("Runtime.evaluate", { awaitPromise: true, returnByValue: true,
    expression: `(async () => {
      for (let i = 0; i < 150; i++) {
        if (${check}) { ${then}; return true; }
        await new Promise((r) => setTimeout(r, 100));
      }
      return false;
    })()` });
  return result.value;
}

if (!(await inPage(`document.querySelector(".card") && document.querySelector("#btn-agents")`,
  `document.querySelector("#btn-agents").click()`))) fail("the board did not load");
if (!(await inPage(`document.querySelector("#agents-body .usage-chart")`))) {
  fail("the usage chart did not show");
}
// Let fonts and the drawer's transition settle.
await new Promise((r) => setTimeout(r, 800));
const { data } = await page("Page.captureScreenshot", { format: "png" });
writeFileSync(out, Buffer.from(data, "base64"));
console.log(`wrote ${out}`);
// Wait for Chrome to quit, so it is done with its profile before the caller deletes it.
proc.removeAllListeners("exit");
const quit = new Promise((resolve) => proc.on("exit", resolve));
ws.send(JSON.stringify({ id: ++nextId, method: "Browser.close" }));
await Promise.race([quit, new Promise((r) => setTimeout(r, 5000))]);
if (proc.exitCode === null && proc.signalCode === null) {
  proc.kill();
  await quit;
}
process.exit(0);
