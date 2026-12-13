// scripts/shot-agents.mjs leaves no headless Chrome behind, whatever ends it. The "Chrome"
// here is a stub that records its pid, prints a DevTools address and waits.
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";

const SCRIPT = new URL("./shot-agents.mjs", import.meta.url).pathname;

// A port nothing listens on: bound once, then closed.
async function closedPort() {
  const server = createServer();
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address();
  await new Promise((resolve) => server.close(resolve));
  return port;
}

// A stub Chrome in a scratch dir that announces `endpoint`, and where it writes its pid.
function stubChrome(endpoint) {
  const dir = mkdtempSync(join(tmpdir(), "shot-agents-"));
  const pidFile = join(dir, "chrome.pid");
  const bin = join(dir, "chrome");
  writeFileSync(bin, `#!${process.execPath}
require("node:fs").writeFileSync(${JSON.stringify(pidFile)}, String(process.pid));
process.stderr.write("DevTools listening on ${endpoint}\\n");
setInterval(() => {}, 1000);
`);
  chmodSync(bin, 0o755);
  return { dir, bin, pidFile };
}

function run(bin, dir, nodeFlags = []) {
  return spawnSync(process.execPath,
    [...nodeFlags, SCRIPT, bin, "http://127.0.0.1:9/", join(dir, "out.png"), "10", "10", dir],
    { encoding: "utf8", timeout: 20000 });
}

function alive(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

// Whether `pid` is gone within 2 s (the kill signal is asynchronous).
async function gone(pid) {
  for (let i = 0; i < 40 && alive(pid); i++) await new Promise((r) => setTimeout(r, 50));
  return !alive(pid);
}

async function assertChromeEnded(stub, res, message) {
  const pid = Number(readFileSync(stub.pidFile, "utf8"));
  const ended = await gone(pid);
  if (!ended) process.kill(pid, "SIGKILL");
  rmSync(stub.dir, { recursive: true, force: true });
  assert.ok(ended, `Chrome ${pid} still running; stderr: ${res.stderr}`);
  assert.equal(res.status, 1, res.stderr);
  assert.match(res.stderr, message);
}

test("a DevTools connection that fails ends Chrome", async () => {
  const stub = stubChrome(`ws://127.0.0.1:${await closedPort()}/devtools/browser/x`);
  const res = run(stub.bin, stub.dir);
  await assertChromeEnded(stub, res, /DevTools connection failed/);
});

test("an uncaught error ends Chrome too", async () => {
  // Not a URL: `new WebSocket` throws, outside every `fail()` path.
  const stub = stubChrome("ws://[bad/devtools");
  const res = run(stub.bin, stub.dir);
  await assertChromeEnded(stub, res, /\S/);
});

test("without a global WebSocket (Node before 22) it stops before starting Chrome", () => {
  const stub = stubChrome("ws://127.0.0.1:9/devtools/browser/x");
  const res = run(stub.bin, stub.dir, ["--no-experimental-websocket"]);
  const started = existsSync(stub.pidFile);
  if (started) process.kill(Number(readFileSync(stub.pidFile, "utf8")), "SIGKILL");
  rmSync(stub.dir, { recursive: true, force: true });
  assert.equal(started, false, "Chrome was started");
  assert.equal(res.status, 2, res.stderr);
  assert.match(res.stderr, /Node 22 or later/);
});
