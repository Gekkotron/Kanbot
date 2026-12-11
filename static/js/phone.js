/* Settings › Phone access (GET/PATCH /api/phone-access, POST /api/phone-access/rotate,
 * GET /api/phone-access/qr.svg). The switch applies at once; when on, the section shows
 * the QR code that pairs a phone, the pairing URL and a two-step Disconnect phones.
 * These routes answer 404 on the phone's own listener, so the section hides itself there. */

import { $, api, toast, httpErrorMessage } from "./core.js";

export const DISCONNECT_ARM_MS = 5000;
const DISCONNECT_LABEL = "Disconnect phones";

// What the section shows for a status answer; `null` (no answer, or a 404 on the phone)
// hides it.
export function phoneView(st) {
  if (!st) return { visible: false };
  const listening = !!(st.enabled && st.url);
  return {
    visible: true,
    checked: !!st.enabled,
    listening,
    url: listening ? st.url : "",
    where: listening ? `Listening on ${st.listening_on}.` : "",
    error: st.error || "",
  };
}

// The QR image URL; `stamp` changes it so a new code is fetched after a change.
export function qrSrc(stamp) {
  return `/api/phone-access/qr.svg?v=${encodeURIComponent(String(stamp))}`;
}

let armTimer = null;

function render(st) {
  const view = phoneView(st);
  const section = $("#s-phone");
  section.hidden = !view.visible;
  if (!view.visible) return;
  $("#s-phone-enabled").checked = view.checked;
  $("#s-phone-on").hidden = !view.listening;
  const img = $("#s-phone-qr");
  if (view.listening) {
    if (img.dataset.url !== view.url) {
      img.dataset.url = view.url;
      img.src = qrSrc(Date.now());
    }
    $("#s-phone-url").value = view.url;
    $("#s-phone-where").textContent = view.where;
  } else {
    img.removeAttribute("src");
    delete img.dataset.url;
    $("#s-phone-url").value = "";
  }
  const err = $("#s-phone-error");
  err.textContent = view.error;
  err.hidden = !view.error;
}

// Fill the section when Settings opens.
export async function refreshPhone() {
  let st = null;
  try {
    st = await api("GET", "/api/phone-access");
  } catch {
    st = null;
  }
  render(st);
}

async function toggle() {
  const box = $("#s-phone-enabled");
  const want = box.checked;
  box.disabled = true;
  try {
    render(await api("PATCH", "/api/phone-access", { enabled: want }));
  } catch (e) {
    box.checked = !want;
    const err = $("#s-phone-error");
    err.textContent = httpErrorMessage(e);
    err.hidden = false;
  } finally {
    box.disabled = false;
  }
}

function disarm() {
  if (armTimer) { clearTimeout(armTimer); armTimer = null; }
  const btn = $("#btn-phone-disconnect");
  btn.textContent = DISCONNECT_LABEL;
  btn.classList.remove("btn--primary");
}

async function disconnect() {
  disarm();
  try {
    render(await api("POST", "/api/phone-access/rotate"));
    toast("Phones disconnected. Scan the new code to pair again.");
  } catch (e) {
    toast(httpErrorMessage(e), "err");
  }
}

function onDisconnect() {
  if (armTimer) { disconnect(); return; }
  const btn = $("#btn-phone-disconnect");
  btn.textContent = "Click again to disconnect";
  btn.classList.add("btn--primary");
  armTimer = setTimeout(disarm, DISCONNECT_ARM_MS);
}

async function copyUrl() {
  const input = $("#s-phone-url");
  input.select();
  try {
    await navigator.clipboard.writeText(input.value);
    toast("Pairing URL copied");
  } catch {
    toast("Select the URL and copy it by hand", "err");
  }
}

export function initPhone() {
  $("#s-phone-enabled").addEventListener("change", toggle);
  $("#btn-phone-disconnect").addEventListener("click", onDisconnect);
  $("#btn-phone-copy").addEventListener("click", copyUrl);
}
