/* Images on a card: upload, paste, drop, thumbnails and the New task dialog queue. */

import { $, state, api, toast, escapeHTML, emit } from "./core.js";

// ----------------------------------------------------------- Images (T-323)
// Screenshots on a card: pasted (Cmd/Ctrl+V), dropped or picked. The board
// reads the file's type from its bytes; PNG, JPEG, GIF and WebP, 10 MB each.

export function imageFiles(list) {
  return Array.from(list || []).filter((f) => f && (f.type || "").startsWith("image/"));
}

// Clipboard images arrive as "image.png": give them a name that says when.
export function pastedName(file) {
  if (file.name && !/^image\.\w+$/i.test(file.name)) return file.name;
  const ext = (file.type.split("/")[1] || "png").replace("jpeg", "jpg");
  const d = new Date();
  const p = (n) => String(n).padStart(2, "0");
  return `paste-${d.getFullYear()}${p(d.getMonth() + 1)}${p(d.getDate())}-`
    + `${p(d.getHours())}${p(d.getMinutes())}${p(d.getSeconds())}.${ext}`;
}

export async function uploadImage(taskId, file, name) {
  const qs = new URLSearchParams({ filename: name || file.name || "" });
  const r = await fetch(`/api/tasks/${encodeURIComponent(taskId)}/attachments?${qs}`, {
    method: "POST",
    headers: { "Content-Type": file.type || "application/octet-stream" },
    body: file,
  });
  if (!r.ok) {
    let detail = `HTTP ${r.status}`;
    try { detail = (await r.json()).detail || detail; } catch {}
    throw new Error(detail);
  }
  return r.json();
}

export function thumbEl(src, name, onRemove, { href = null } = {}) {
  const el = document.createElement("div");
  el.className = "thumb";
  const img = `<img src="${escapeHTML(src)}" alt="${escapeHTML(name)}" loading="lazy" />`;
  el.innerHTML = (href
    ? `<a href="${escapeHTML(href)}" target="_blank" rel="noopener" title="${escapeHTML(name)}">${img}</a>`
    : `<span title="${escapeHTML(name)}">${img}</span>`)
    + `<button type="button" class="thumb__del" aria-label="Remove ${escapeHTML(name)}" title="Remove">×</button>`;
  el.querySelector(".thumb__del").addEventListener("click", (e) => {
    e.preventDefault();
    e.stopPropagation();
    onRemove(e.currentTarget);
  });
  return el;
}

export function renderImages(list) {
  const el = $("#m-images");
  el.innerHTML = "";
  for (const a of (list || [])) {
    el.appendChild(thumbEl(a.url, a.filename, (btn) => removeImage(a, btn), { href: a.url }));
  }
  const taskId = $("#modal").dataset.taskId;
  const busy = state.uploading.get(taskId) || 0;
  for (let i = 0; i < busy; i++) {
    const ph = document.createElement("div");
    ph.className = "thumb thumb--uploading";
    ph.textContent = "Uploading…";
    el.appendChild(ph);
  }
  el.hidden = !el.children.length;
}

// A saved image is gone for good once removed: the first click arms the
// button, the second (within 3 s) removes it.
export async function removeImage(a, btn) {
  if (!btn.classList.contains("is-armed")) {
    btn.classList.add("is-armed");
    btn.textContent = "Remove?";
    clearTimeout(btn._disarm);
    btn._disarm = setTimeout(() => {
      btn.classList.remove("is-armed");
      btn.textContent = "×";
    }, 3000);
    return;
  }
  const taskId = $("#modal").dataset.taskId;
  try {
    await api("DELETE", a.url);
  } catch (e) {
    toast(`Error: ${e.message}`, "err");
  }
  if (taskId) await emit("task:reload", taskId);
}

export async function attachImages(files, { pasted = false } = {}) {
  const taskId = $("#modal").dataset.taskId;
  if (!taskId) return;
  if (!files.length) {
    toast("Only images can be attached", "err");
    return;
  }
  state.uploading.set(taskId, (state.uploading.get(taskId) || 0) + files.length);
  if (state.modalTask && state.modalTask.id === taskId) emit("task:images", state.modalTask);
  for (const f of files) {
    const name = pasted ? pastedName(f) : f.name;
    try {
      await uploadImage(taskId, f, name);
    } catch (e) {
      toast(`${name || "Image"}: ${e.message}`, "err");
    }
    const left = (state.uploading.get(taskId) || 1) - 1;
    if (left > 0) state.uploading.set(taskId, left);
    else state.uploading.delete(taskId);
  }
  if (state.modalTask && state.modalTask.id === taskId) await emit("task:reload", taskId);
}

// New task dialog: images wait in the browser until the card exists.
export function renderPendingImages() {
  const el = $("#n-images");
  el.innerHTML = "";
  state.pendingImages.forEach((p) => {
    el.appendChild(thumbEl(p.url, p.name, () => {
      URL.revokeObjectURL(p.url);
      state.pendingImages = state.pendingImages.filter((x) => x !== p);
      renderPendingImages();
    }));
  });
  el.hidden = !state.pendingImages.length;
}

export function addPendingImages(files, { pasted = false } = {}) {
  if (!files.length) {
    toast("Only images can be attached", "err");
    return;
  }
  for (const f of files) {
    state.pendingImages.push({ file: f, name: pasted ? pastedName(f) : f.name, url: URL.createObjectURL(f) });
  }
  renderPendingImages();
}

export function clearPendingImages() {
  state.pendingImages.forEach((p) => URL.revokeObjectURL(p.url));
  state.pendingImages = [];
  renderPendingImages();
}

// Which dialog a pasted or dropped image belongs to, if any is open.
export function imageTarget() {
  if (!$("#modal").hidden && $("#modal").dataset.taskId) return "task";
  if (!$("#new-modal").hidden) return "new";
  return null;
}

export function takeImages(files, opts) {
  const where = imageTarget();
  if (where === "task") attachImages(files, opts);
  else if (where === "new") addPendingImages(files, opts);
}

export function onPaste(e) {
  if (!imageTarget()) return;
  const files = [];
  for (const it of (e.clipboardData ? e.clipboardData.items : [])) {
    if (it.kind === "file" && (it.type || "").startsWith("image/")) {
      const f = it.getAsFile();
      if (f) files.push(f);
    }
  }
  if (!files.length) return;  // plain text: let it paste as usual
  e.preventDefault();
  takeImages(files, { pasted: true });
}

export function hasFiles(e) {
  return !!e.dataTransfer && Array.from(e.dataTransfer.types || []).includes("Files");
}

// Dropping files on an open dialog attaches them; the panel shows an outline
// while files hover over it. Card drags (SortableJS) carry no files.
export function initImageDrop(modal) {
  const panel = modal.querySelector(".modal__panel");
  let depth = 0;
  const reset = () => { depth = 0; panel.classList.remove("is-dropping"); };
  modal.addEventListener("dragenter", (e) => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    depth++;
    panel.classList.add("is-dropping");
  });
  modal.addEventListener("dragover", (e) => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = "copy";
  });
  modal.addEventListener("dragleave", (e) => {
    if (!hasFiles(e)) return;
    depth = Math.max(0, depth - 1);
    if (!depth) panel.classList.remove("is-dropping");
  });
  modal.addEventListener("drop", (e) => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    reset();
    takeImages(imageFiles(e.dataTransfer.files));
  });
}

export function initImages() {
  $("#btn-add-image").addEventListener("click", () => $("#m-image-input").click());
  $("#m-image-input").addEventListener("change", (e) => {
    attachImages(imageFiles(e.target.files));
    e.target.value = "";
  });
  $("#btn-n-add-image").addEventListener("click", () => $("#n-image-input").click());
  $("#n-image-input").addEventListener("change", (e) => {
    addPendingImages(imageFiles(e.target.files));
    e.target.value = "";
  });
  document.addEventListener("paste", onPaste);
  initImageDrop($("#modal"));
  initImageDrop($("#new-modal"));
}
