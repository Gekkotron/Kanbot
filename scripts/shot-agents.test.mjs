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

// A stub Chrome in a scratch dir: it writes its pid, then runs `body` (CommonJS).
function writeStub(body) {
  const dir = mkdtempSync(join(tmpdir(), "shot-agents-"));
  const pidFile = join(dir, "chrome.pid");
  const bin = join(dir, "chrome");
  writeFileSync(bin, `#!${process.execPath}
require("node:fs").writeFileSync(${JSON.stringify(pidFile)}, String(process.pid));
${body}
`);
  chmodSync(bin, 0o755);
  return { dir, bin, pidFile };
}

// A stub Chrome that announces `endpoint` and waits.
function stubChrome(endpoint) {
  return writeStub(`process.stderr.write("DevTools listening on ${endpoint}\\n");
setInterval(() => {}, 1000);`);
}

// A stub Chrome that serves just enough of the DevTools protocol over a WebSocket for a
// whole run. On Browser.close it drops the socket without a close frame and exits a little
// later, as real Chrome does: the client sees an `error` event before Chrome's exit.
function cdpChrome() {
  return writeStub(`const http = require("node:http");
const crypto = require("node:crypto");
const server = http.createServer();
server.on("upgrade", (req, socket) => {
  const accept = crypto.createHash("sha1")
    .update(req.headers["sec-websocket-key"] + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11")
    .digest("base64");
  socket.write("HTTP/1.1 101 Switching Protocols\\r\\nUpgrade: websocket\\r\\n" +
    "Connection: Upgrade\\r\\nSec-WebSocket-Accept: " + accept + "\\r\\n\\r\\n");
  socket.on("error", () => {});
  const sendJson = (obj) => {
    const payload = Buffer.from(JSON.stringify(obj));
    let header;
    if (payload.length < 126) {
      header = Buffer.from([0x81, payload.length]);
    } else {
      header = Buffer.alloc(4);
      header[0] = 0x81;
      header[1] = 126;
      header.writeUInt16BE(payload.length, 2);
    }
    socket.write(Buffer.concat([header, payload]));
  };
  const handle = (msg) => {
    const reply = (result = {}) =>
      sendJson({ id: msg.id, result, ...(msg.sessionId ? { sessionId: msg.sessionId } : {}) });
    switch (msg.method) {
      case "Target.createTarget": return reply({ targetId: "t1" });
      case "Target.attachToTarget": return reply({ sessionId: "s1" });
      case "Page.navigate":
        reply({ frameId: "f1" });
        return sendJson({ method: "Page.loadEventFired", params: {}, sessionId: "s1" });
      case "Runtime.evaluate": return reply({ result: { type: "boolean", value: true } });
      case "Page.captureScreenshot": return reply({ data: Buffer.from("PNG").toString("base64") });
      case "Browser.close":
        socket.destroy();
        return setTimeout(() => process.exit(0), 300);
      default: return reply();
    }
  };
  let buf = Buffer.alloc(0);
  socket.on("data", (d) => {
    buf = Buffer.concat([buf, d]);
    for (;;) {
      if (buf.length < 2) return;
      let len = buf[1] & 0x7f;
      let off = 2;
      if (len === 126) {
        if (buf.length < 4) return;
        len = buf.readUInt16BE(2);
        off = 4;
      } else if (len === 127) {
        if (buf.length < 10) return;
        len = Number(buf.readBigUInt64BE(2));
        off = 10;
      }
      const masked = (buf[1] & 0x80) !== 0;
      const maskOff = off;
      if (masked) off += 4;
      if (buf.length < off + len) return;
      const payload = Buffer.from(buf.subarray(off, off + len));
      if (masked) for (let i = 0; i < len; i++) payload[i] ^= buf[maskOff + (i % 4)];
      const opcode = buf[0] & 0x0f;
      buf = buf.subarray(off + len);
      if (opcode === 1) handle(JSON.parse(payload.toString("utf8")));
    }
  });
});
server.listen(0, "127.0.0.1", () => process.stderr.write(
  "DevTools listening on ws://127.0.0.1:" + server.address().port + "/devtools/browser/x\\n"));`);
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

test("a run that closes Chrome cleanly succeeds and writes the PNG", async () => {
  const stub = cdpChrome();
  const res = run(stub.bin, stub.dir);
  const out = join(stub.dir, "out.png");
  const png = existsSync(out) ? readFileSync(out, "utf8") : null;
  const pid = Number(readFileSync(stub.pidFile, "utf8"));
  const ended = await gone(pid);
  if (!ended) process.kill(pid, "SIGKILL");
  rmSync(stub.dir, { recursive: true, force: true });
  assert.equal(res.status, 0, res.stderr);
  assert.equal(res.stderr, "");
  assert.equal(png, "PNG");
  assert.ok(ended, `Chrome ${pid} still running`);
});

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
