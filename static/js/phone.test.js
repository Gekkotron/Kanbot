import { test } from "node:test";
import assert from "node:assert/strict";
import { phoneView, qrSrc, DISCONNECT_ARM_MS } from "./phone.js";

const off = { enabled: false, url: null, listening_on: null, error: null };
const url = `http://192.168.1.20:7777/pair?token=${"a".repeat(64)}`;
const on = { enabled: true, url, listening_on: "192.168.1.20:7777", error: null };

test("phoneView hides the section without an answer (the phone gets a 404)", () => {
  assert.deepEqual(phoneView(null), { visible: false });
  assert.deepEqual(phoneView(undefined), { visible: false });
});

test("phoneView: off shows only the switch", () => {
  assert.deepEqual(phoneView(off), {
    visible: true, checked: false, listening: false, url: "", where: "", error: "",
  });
});

test("phoneView: on and listening shows the code, the URL and the address", () => {
  assert.deepEqual(phoneView(on), {
    visible: true,
    checked: true,
    listening: true,
    url,
    where: "Listening on 192.168.1.20:7777.",
    error: "",
  });
});

test("phoneView: on but not listening shows the error and no code", () => {
  const st = { enabled: true, url: null, listening_on: null, error: "cannot listen on 192.168.1.20:7777: Address in use" };
  assert.deepEqual(phoneView(st), {
    visible: true, checked: true, listening: false, url: "", where: "",
    error: "cannot listen on 192.168.1.20:7777: Address in use",
  });
});

test("phoneView: a refusal while off is shown too", () => {
  const st = { ...off, error: "phone access needs the board on a loopback address" };
  const view = phoneView(st);
  assert.equal(view.checked, false);
  assert.equal(view.error, "phone access needs the board on a loopback address");
});

test("qrSrc changes with the stamp", () => {
  assert.equal(qrSrc(12), "/api/phone-access/qr.svg?v=12");
  assert.notEqual(qrSrc(1), qrSrc(2));
  assert.equal(qrSrc("a b"), "/api/phone-access/qr.svg?v=a%20b");
});

test("Disconnect phones stays armed for 5 s", () => {
  assert.equal(DISCONNECT_ARM_MS, 5000);
});
