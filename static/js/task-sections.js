/* The painted sections of the card dialog: worker, links, history. */

import { $, STATUS_TITLE, state, api, escapeHTML, localTime, elapsedLong, AGENT_ICON, CI_ICON, agentStale, safeUrl, canStartNow } from "./core.js";
import { workerCliLabel } from "./worker-settings.js";
import { renderImages } from "./images.js";
import { renderReview } from "./review.js";
import { wireCommentEdits } from "./comment-edit.js";
import { reloadOpenTask } from "./task-modal.js";

// Each live section's data as last drawn: a refresh that brings nothing new
// leaves the section's DOM alone (text selection, hover, an armed Remove kept).
let taskPainted = {};

// A newly opened card has painted nothing yet.
export function resetPainted() {
  taskPainted = {};
}

export function paintSection(name, data, paint) {
  const key = JSON.stringify(data);
  if (taskPainted[name] === key) return;
  taskPainted[name] = key;
  paint();
}

export function paintImages(t) {
  const busy = state.uploading.get(t.id) || 0;
  paintSection("images", [t.attachments, busy], () => renderImages(t.attachments));
}

export function paintTaskSections(t) {
  paintSection("links", t.links, () => renderLinks(t.links));
  paintImages(t);
  const w = t.worker;
  const a = t.agent;
  // The worker rows show "N min ago" and a stale flag: both count as data.
  const clock = [w && w.started ? elapsedLong(w.started) : null, a && a.updated_at ? agentStale(a) : null];
  paintSection("worker", [a, w, clock], () => renderWorker(a, w));
  paintSection("history", [t.history, t.history_total], () => renderHistory(t.history, t.history_total));
  renderApprove(t);
  renderReview(t);
}

export const WORKER_HINT = {
  question: "Reply in a comment below to answer.",
  approval: "Open the worker's tab in super.engineering to approve.",
  gone: "Worker session closed.",
};

export function renderWorker(a, w) {
  const field = $("#m-worker-field");
  const el = $("#m-worker");
  if (!a && w) a = { state: "unknown" };
  if (!a) {
    field.hidden = true;
    el.innerHTML = "";
    return;
  }
  const stale = a.updated_at && agentStale(a) ? `<span class="worker__stale">Stale: is sync running?</span>` : "";
  const row = (k, v) => `<div class="worker__row"><dt>${k}</dt><dd>${v}</dd></div>`;
  const dl = [
    row("State", `<span class="worker__state worker__state--${escapeHTML(a.state)}">${AGENT_ICON[a.state] || ""} ${escapeHTML(a.state)}</span>`),
    w && w.started ? row("Started", `${escapeHTML(localTime(w.started))} (${escapeHTML(elapsedLong(w.started))} ago)`) : "",
    workerCliLabel(w) ? row("CLI", escapeHTML(workerCliLabel(w))) : "",
    w && w.branch ? row("Branch", `<code>${escapeHTML(w.branch)}</code>`) : "",
    a.worktree ? row("Worktree", `<code>${escapeHTML(a.worktree)}</code>`) : "",
  ];
  if (a.pr_number != null) {
    const label = `#${escapeHTML(String(a.pr_number))}`;
    const u = safeUrl(a.pr_url);
    const link = u ? `<a href="${escapeHTML(u)}" target="_blank" rel="noopener">${label}</a>` : label;
    const ci = a.ci ? ` <span class="worker__ci worker__ci--${escapeHTML(a.ci)}">CI ${escapeHTML(a.ci)} ${CI_ICON[a.ci] || ""}</span>` : "";
    dl.push(row("PR", link + ci));
  }
  if (a.updated_at) dl.push(row("Updated", escapeHTML(localTime(a.updated_at)) + stale));
  const rows = [`<dl class="worker__rows">${dl.join("")}</dl>`];
  if (a.state === "question" && a.detail) {
    rows.push(`<pre class="worker__detail">${escapeHTML(a.detail)}</pre>`);
  }
  if (WORKER_HINT[a.state]) rows.push(`<div class="worker__hint">${WORKER_HINT[a.state]}</div>`);
  el.innerHTML = rows.join("");
  field.hidden = false;
}

export function renderApprove(t) {
  $("#m-approve-field").hidden = t.status !== "backlog";
  $("#btn-approve").disabled = false;
  $("#m-start-field").hidden = !canStartNow(t);
  $("#btn-start-now").disabled = false;
}

export function renderLinks(links) {
  const el = $("#m-links");
  el.innerHTML = "";
  for (const l of (links || [])) {
    const a = document.createElement("a");
    const href = linkHref(l);
    if (href) a.href = href;
    a.target = "_blank";
    a.rel = "noopener";
    a.title = l.value;
    a.innerHTML = `<span class="link-type">${escapeHTML(l.type)}</span><span class="link-value">${escapeHTML(linkLabel(l))}</span>`;
    el.appendChild(a);
  }
}

// Only url and pr links are clickable, and only with an http(s) value: a link
// value comes from an agent, and a javascript: or data: href would run in the
// board's origin when clicked. Anything else renders as plain text.
export function linkHref(l) {
  return l.type === "url" || l.type === "pr" ? safeUrl(l.value) : "";
}

// GitHub PR URLs read better as owner/repo#123.
export function linkLabel(l) {
  const m = /^https?:\/\/github\.com\/([^/]+\/[^/]+)\/pull\/(\d+)/.exec(l.value || "");
  return m ? `${m[1]}#${m[2]}` : l.value;
}

export const HISTORY_VERB = {
  create: "created the card",
  comment: "commented",
  update: "edited the card",
  assign: "changed the assignee",
  archive: "archived the card",
  unarchive: "restored the card",
  attach: "attached an image",
  detach: "removed an image",
};

export function statusName(s) {
  return STATUS_TITLE[s] || s || "?";
}

export function renderHistory(history, total) {
  const el = $("#m-history");
  el.innerHTML = "";
  const hidden = (total || 0) - (history || []).length;
  if (hidden > 0) {
    const more = document.createElement("li");
    more.className = "tl tl--more";
    more.textContent = `${hidden} older entries not shown. GET /api/tasks/{id}/history pages through them.`;
    el.appendChild(more);
  }
  for (const h of (history || [])) {
    const li = document.createElement("li");
    li.className = `tl tl--${h.action}`;
    li.dataset.hid = h.id;
    let what;
    if (h.action === "move") {
      what = `moved it from <span class="tl__st" data-status="${escapeHTML(h.from_status || "")}">${escapeHTML(statusName(h.from_status))}</span>`
        + ` to <span class="tl__st" data-status="${escapeHTML(h.to_status || "")}">${escapeHTML(statusName(h.to_status))}</span>`;
    } else if (h.action === "create" && h.to_status) {
      what = `created it in <span class="tl__st" data-status="${escapeHTML(h.to_status)}">${escapeHTML(statusName(h.to_status))}</span>`;
    } else {
      what = escapeHTML(HISTORY_VERB[h.action] || h.action);
    }
    if (h.action === "move" && h.to_status) li.dataset.status = h.to_status;
    const note = h.comment ? `<div class="tl__note">${escapeHTML(h.comment)}</div>` : "";
    li.innerHTML = `
      <div class="tl__line">
        <span class="tl__actor">${escapeHTML(h.actor)}</span>
        <span class="tl__what">${what}</span>
        <time class="tl__ts" datetime="${escapeHTML(h.ts)}">${escapeHTML(localTime(h.ts))}</time>
      </div>${note}`;
    el.appendChild(li);
  }
  if (!history || !history.length) {
    el.innerHTML = `<li class="tl tl--empty">No activity yet.</li>`;
  }
  const taskId = $("#modal").dataset.taskId;
  wireCommentEdits(el, history, taskId, () => reloadOpenTask(taskId));
}
