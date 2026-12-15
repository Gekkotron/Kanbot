import { test } from "node:test";
import assert from "node:assert/strict";
import {
  prioChipHTML, sizeChipHTML, columnCollapsed, toggledCollapse, cardClasses, quickAddPayload,
  dropMove, boardQuery, restoredScrollTop,
} from "./board.js";

test("prioChipHTML marks priorities above and below normal", () => {
  assert.match(prioChipHTML("critical"), /chip--prio-critical/);
  assert.match(prioChipHTML("critical"), /▲▲ CRIT/);
  assert.match(prioChipHTML("high"), /title="High priority">▲ HIGH</);
  assert.match(prioChipHTML("low"), /▼ LOW/);
});

test("sizeChipHTML shows the size, and nothing for a card not sized yet", () => {
  assert.equal(sizeChipHTML("XL"), `<span class="chip chip--size-XL">XL</span>`);
  assert.equal(sizeChipHTML(""), "");
  assert.equal(sizeChipHTML(undefined), "");
});

test("prioChipHTML shows nothing for normal or unknown priorities", () => {
  assert.equal(prioChipHTML("normal"), "");
  assert.equal(prioChipHTML(undefined), "");
  assert.equal(prioChipHTML("urgent"), "");
});

test("an empty column is collapsed by default, a column with cards is not", () => {
  assert.equal(columnCollapsed("uat", false, undefined, undefined), true);
  assert.equal(columnCollapsed("uat", true, [], []), false);
});

test("a manual collapse wins over cards, a manual expand wins over emptiness", () => {
  assert.equal(columnCollapsed("uat", true, ["uat"], []), true);
  assert.equal(columnCollapsed("uat", false, [], ["uat"]), false);
  assert.equal(columnCollapsed("uat", false, ["uat"], ["uat"]), true);
});

test("toggling an expanded column moves it to the collapsed list", () => {
  assert.deepEqual(toggledCollapse("done", true, ["uat"], ["done"]),
    { collapsed: ["uat", "done"], expanded: [] });
});

test("toggling a collapsed column moves it to the expanded list", () => {
  assert.deepEqual(toggledCollapse("uat", false, undefined, undefined),
    { collapsed: [], expanded: ["uat"] });
  assert.deepEqual(toggledCollapse("uat", true, ["uat", "done"], ["backlog"]),
    { collapsed: ["done"], expanded: ["backlog", "uat"] });
});

test("toggling does not change the lists it was given", () => {
  const collapsed = ["uat"];
  const expanded = ["done"];
  toggledCollapse("uat", true, collapsed, expanded);
  assert.deepEqual(collapsed, ["uat"]);
  assert.deepEqual(expanded, ["done"]);
});

test("card classes follow priority, archive and work state", () => {
  assert.deepEqual(cardClasses({ priority: "normal" }, "idle"), []);
  assert.deepEqual(cardClasses({ priority: "high" }, null), ["is-prio-high"]);
  assert.deepEqual(cardClasses({ priority: "critical", archived_at: "2026-01-01" }, "working"),
    ["is-prio-high", "is-prio-critical", "is-archived", "is-working"]);
  assert.deepEqual(cardClasses({ priority: "low" }, "stale"), ["is-work-stale"]);
});

test("quick-add needs a title and creates a normal M card in the project", () => {
  assert.equal(quickAddPayload("", "backlog", "kanbot"), null);
  assert.equal(quickAddPayload("   ", "backlog", "kanbot"), null);
  assert.deepEqual(quickAddPayload("  Fix it ", "approved", "kanbot"), {
    title: "Fix it", status: "approved", priority: "normal", size: "", project_id: "kanbot",
  });
});

test("a drop moves the card to the target column at its new index", () => {
  const evt = {
    item: { dataset: { taskId: "T-007" } },
    to: { dataset: { status: "testing" } },
    newDraggableIndex: 2,
  };
  assert.deepEqual(dropMove(evt), { taskId: "T-007", body: { to_status: "testing", column_order: 2 } });
});

test("the board query names the project and asks for archived cards when shown", () => {
  assert.equal(boardQuery("kanbot", false), "project=kanbot");
  assert.equal(boardQuery("my proj", true), "project=my%20proj&include_archived=true");
});

test("a column read from the top, or never saved, is left alone", () => {
  assert.equal(restoredScrollTop(undefined, 50, null), null);
  assert.equal(restoredScrollTop({ scrollTop: 0, taskId: "T-1", offset: 0 }, 50, { cardTop: 300, listTop: 100 }), null);
});

test("the first card in view goes back to the same distance from the top", () => {
  const saved = { scrollTop: 400, taskId: "T-1", offset: 20 };
  // A card added above pushed T-1 down by 90px: scroll down by that much.
  assert.equal(restoredScrollTop(saved, 400, { cardTop: 210, listTop: 100 }), 490);
});

test("when that card has left the column the old offset is kept", () => {
  assert.equal(restoredScrollTop({ scrollTop: 400, taskId: "T-1", offset: 20 }, 0, null), 400);
  assert.equal(restoredScrollTop({ scrollTop: 400, taskId: null, offset: 0 }, 0, null), 400);
});

test("cardSignature is stable for an unchanged task and changes with what a card shows", async () => {
  const { cardSignature } = await import("./board-card.js");
  const t = { id: "T-1", title: "A", status: "backlog", priority: "normal", size: "S", project_id: "p" };
  assert.equal(cardSignature(t), cardSignature({ ...t }));
  assert.notEqual(cardSignature(t), cardSignature({ ...t, title: "B" }));
  assert.notEqual(cardSignature(t), cardSignature({ ...t, priority: "high" }));
  assert.notEqual(cardSignature(t), cardSignature({ ...t, size: "M" }));
});
