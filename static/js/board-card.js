/* One card of the board: its markup, classes and click handlers. */

import { AGE_COLUMNS, state, escapeHTML, localTime, ageLabel, elapsedShort, emit } from "./core.js";
import { cardWorkState, agentChipsHTML, agentDetailLine } from "./agent-status.js";
import { queuedChipHTML } from "./review.js";
import { nextStepHTML } from "./next-step.js";
import { blockedReasonLine, blockedReasonTitle } from "./blocked.js";
import { workerCliChip } from "./worker-settings.js";
import { onActivate } from "./board-keys.js";

// One lap of the working-card light. Must match --trace-duration in styles.css.
export const TRACE_MS = 2600;

// Same glyphs as the project markers in the sidebar: ▲ above normal, ▼ below.
export const PRIO_CHIP = {
  critical: ["▲▲ CRIT", "Critical priority"],
  high: ["▲ HIGH", "High priority"],
  low: ["▼ LOW", "Low priority"],
};
export function prioChipHTML(priority) {
  const c = PRIO_CHIP[priority];
  return c ? `<span class="chip chip--prio chip--prio-${priority}" title="${c[1]}">${c[0]}</span>` : "";
}

// The size chip; a card not sized yet ("", its worker sizes it) shows none.
export function sizeChipHTML(size) {
  return size ? `<span class="chip chip--size-${escapeHTML(size)}">${escapeHTML(size)}</span>` : "";
}

// The classes a card gets besides "card", from its priority, archive and work state.
export function cardClasses(t, work) {
  const classes = [];
  if (t.priority === "high" || t.priority === "critical") classes.push("is-prio-high");
  if (t.priority === "critical") classes.push("is-prio-critical");
  if (t.archived_at) classes.push("is-archived");
  if (work === "working") classes.push("is-working");
  else if (work === "stale") classes.push("is-work-stale");
  return classes;
}

// Whether Auto-merge is on for project `id`: then a green Testing card needs no button press.
function projectAutoMerge(id) {
  const p = (state.projects || []).find(x => x.id === id)
    || (state.board && state.board.project && state.board.project.id === id ? state.board.project : null);
  return !!(p && p.auto_merge);
}

export function cardEl(t) {
  const div = document.createElement("article");
  div.className = "card";
  const work = cardWorkState(t);
  div.classList.add(...cardClasses(t, work));
  if (work === "working") {
    // Shared clock: a re-rendered card picks the light up where it was.
    div.style.setProperty("--trace-delay", `-${Date.now() % TRACE_MS}ms`);
  }
  div.dataset.taskId = t.id;
  div.tabIndex = 0;
  div.setAttribute("role", "button");
  div.setAttribute("aria-label", `${t.id}: ${t.title}`);
  div.innerHTML = cardInnerHTML(t);
  const pr = div.querySelector(".chip--pr");
  if (pr) {
    pr.addEventListener("click", (e) => {
      e.stopPropagation();
      const u = pr.dataset.prUrl;
      if (u) window.open(u, "_blank", "noopener");
    });
    if (pr.dataset.prUrl) pr.classList.add("is-link");
  }
  div.addEventListener("click", () => {
    if (state.isDragging) return;
    emit("task:open", t.id);
  });
  onActivate(div, () => emit("task:open", t.id));
  return div;
}


// What a card shows, as one string: a card whose signature did not change since
// the last refresh is kept as it is. It covers the time-based parts (age,
// elapsed time, the stale light), which are part of the classes and markup.
export function cardSignature(t) {
  return cardClasses(t, cardWorkState(t)).join(" ") + "\u0001" + cardInnerHTML(t);
}

function cardInnerHTML(t) {
  const running = (t.running || []).length > 0;
  const age = AGE_COLUMNS.has(t.status) && t.moved_at ? ageLabel(t.moved_at) : "";
  return `
    <div class="card__row">
      <span class="card__id">${t.id}</span>
      ${prioChipHTML(t.priority)}
      ${sizeChipHTML(t.size)}
      ${t.assignee ? `<span class="chip chip--assignee">${escapeHTML(t.assignee)}</span>` : ""}
      ${running ? `<span class="chip chip--running" title="Running now: ${escapeHTML(t.running.join(", "))}">${t.running.includes("review") ? "🔍 review" : "▶ agent"}</span>` : ""}
      ${queuedChipHTML(t)}
      ${age ? `<span class="chip chip--age" title="In this column since ${escapeHTML(localTime(t.moved_at))}">${age}</span>` : ""}
      ${t.attachments > 0 ? `<span class="chip chip--images" title="${t.attachments} image${t.attachments === 1 ? "" : "s"}">\u{1F5BC} ${t.attachments}</span>` : ""}
      ${t.archived_at ? `<span class="chip chip--age" title="Archived ${escapeHTML(localTime(t.archived_at))}">archived</span>` : ""}
      ${agentChipsHTML(t)}
      ${workerCliChip(t.worker)}${t.worker && t.worker.started ? `<span class="chip chip--elapsed" title="Worker running since ${escapeHTML(localTime(t.worker.started))}">\u23F1 ${elapsedShort(t.worker.started)}</span>` : ""}
    </div>
    <div class="card__title">${escapeHTML(t.title)}</div>
    ${agentDetailLine(t) ? `<div class="card__question" title="${escapeHTML(t.agent.detail)}">${escapeHTML(agentDetailLine(t))}</div>` : ""}
    ${blockedReasonLine(t) ? `<div class="card__question card__blocked" title="${escapeHTML(blockedReasonTitle(t))}">⛔ ${escapeHTML(blockedReasonLine(t))}</div>` : ""}
    ${nextStepHTML(t, projectAutoMerge(t.project_id))}
    ${t.external_blocker ? `<div class="card__meta"><span class="card__blocker" title="${escapeHTML(t.external_blocker)}">${escapeHTML(t.external_blocker)}</span></div>` : ""}
  `;
}
