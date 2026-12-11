/* The New task dialog. */

import { catchUpBoard, loadBoard } from "./board.js";
import { $, $$, state, api, toast, trapFocus, releaseFocus } from "./core.js";
import { uploadImage, clearPendingImages } from "./images.js";
import { cancelDictation } from "./mic.js";
import { loadProjects } from "./sidebar.js";

// ----------------------------------------------------------- New task

export function openNewModal() {
  cancelDictation();
  $("#n-title").value = "";
  $("#n-description").value = "";
  $("#n-acceptance").value = "";
  $("#n-priority").value = "normal";
  $("#n-size").value = ""; // not sized: the worker sizes it during analysis
  $("#n-status").value = "backlog";
  clearPendingImages();
  $("#n-proj-chip").textContent = state.project ? state.project.name : state.projectId;
  $("#new-modal").hidden = false;
  trapFocus($("#new-modal"));
  $("#n-title").focus();
}

export function closeNewModal() {
  cancelDictation();
  $("#new-modal").hidden = true;
  releaseFocus($("#new-modal"));
  clearPendingImages();
  catchUpBoard();
}

export async function createTask() {
  const title = $("#n-title").value.trim();
  if (!title) {
    toast("Title is required", "err");
    return;
  }
  const payload = {
    title,
    description: $("#n-description").value,
    acceptance: $("#n-acceptance").value,
    priority: $("#n-priority").value,
    size: $("#n-size").value,
    status: $("#n-status").value,
    project_id: state.projectId,
  };
  try {
    const t = await api("POST", `/api/tasks`, payload);
    const images = state.pendingImages.slice();
    let failed = 0;
    for (const p of images) {
      try {
        await uploadImage(t.id, p.file, p.name);
      } catch (e) {
        failed++;
        toast(`${p.name || "Image"}: ${e.message}`, "err");
      }
    }
    if (!failed) toast(`${t.id} created`);
    closeNewModal();
    await loadBoard();
    await loadProjects();
  } catch (e) {
    toast(`Error: ${e.message}`, "err");
  }
}

export function initNewTask() {
  $$("[data-close-new]").forEach((el) => el.addEventListener("click", closeNewModal));
  $("#btn-new").addEventListener("click", openNewModal);
  $("#btn-create").addEventListener("click", createTask);
}
