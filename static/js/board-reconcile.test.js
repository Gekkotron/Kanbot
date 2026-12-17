import { test } from "node:test";
import assert from "node:assert/strict";
import { reconcileChildren, reuseCard, columnsKey } from "./board-reconcile.js";

// A minimal DOM parent: an ordered list of nodes with sibling links.
function fakeParent(names) {
  const p = {
    kids: [], ops: 0,
    get firstChild() { return this.kids[0] || null; },
    insertBefore(n, ref) {
      this.ops++;
      const i = this.kids.indexOf(n);
      if (i >= 0) this.kids.splice(i, 1);
      const at = ref ? this.kids.indexOf(ref) : this.kids.length;
      this.kids.splice(at, 0, n);
    },
    removeChild(n) { this.ops++; this.kids.splice(this.kids.indexOf(n), 1); },
  };
  const nodes = {};
  for (const n of names) {
    nodes[n] = { name: n, get nextSibling() { return p.kids[p.kids.indexOf(this) + 1] || null; } };
    p.kids.push(nodes[n]);
  }
  p.node = (n) => nodes[n] || (nodes[n] = { name: n, get nextSibling() { return p.kids[p.kids.indexOf(this) + 1] || null; } });
  p.order = () => p.kids.map(k => k.name);
  return p;
}

test("reconcileChildren leaves a list that already matches untouched", () => {
  const p = fakeParent(["a", "b", "c"]);
  reconcileChildren(p, ["a", "b", "c"].map(p.node));
  assert.deepEqual(p.order(), ["a", "b", "c"]);
  assert.equal(p.ops, 0);
});

test("reconcileChildren adds, removes and reorders", () => {
  const p = fakeParent(["a", "b", "c", "d"]);
  reconcileChildren(p, ["c", "x", "a"].map(p.node));
  assert.deepEqual(p.order(), ["c", "x", "a"]);
});

test("reconcileChildren removes stale nodes in front of kept ones", () => {
  const p = fakeParent(["stale", "a", "b"]);
  reconcileChildren(p, ["a", "b"].map(p.node));
  assert.deepEqual(p.order(), ["a", "b"]);
  assert.equal(p.ops, 1);
});

// A card leaving the middle of a column must not move the cards below it: a
// moved node restarts its CSS animation and loses the shared-clock light.
test("reconcileChildren removes a node from the middle without moving the rest", () => {
  const p = fakeParent(["a", "x", "b", "c", "d"]);
  const inserted = [];
  const insertBefore = p.insertBefore.bind(p);
  p.insertBefore = (n, ref) => { inserted.push(n.name); insertBefore(n, ref); };
  reconcileChildren(p, ["a", "b", "c", "d"].map(p.node));
  assert.deepEqual(p.order(), ["a", "b", "c", "d"]);
  assert.deepEqual(inserted, []);
  assert.equal(p.ops, 1);
});

test("reconcileChildren removes several scattered stale nodes in one op each", () => {
  const p = fakeParent(["x", "a", "y", "z", "b", "w"]);
  reconcileChildren(p, ["a", "b", "n"].map(p.node));
  assert.deepEqual(p.order(), ["a", "b", "n"]);
  assert.equal(p.ops, 5);
});

test("reconcileChildren empties a parent when nothing is wanted", () => {
  const p = fakeParent(["a", "b"]);
  reconcileChildren(p, []);
  assert.deepEqual(p.order(), []);
});

test("reconcileChildren appends to an empty parent", () => {
  const p = fakeParent([]);
  reconcileChildren(p, ["a", "b"].map(p.node));
  assert.deepEqual(p.order(), ["a", "b"]);
});

test("reuseCard keeps an element whose signature is unchanged, rebuilds otherwise", () => {
  const old = { sig: "s1" };
  const existing = new Map([["T-1", old]]);
  assert.equal(reuseCard(existing, "T-1", "s1", () => assert.fail("not built")), old);
  const fresh = reuseCard(existing, "T-1", "s2", () => ({}));
  assert.notEqual(fresh, old);
  assert.equal(fresh.sig, "s2");
  assert.equal(reuseCard(existing, "T-9", "s", () => ({})).sig, "s");
});

test("columnsKey changes with ids, titles and order", () => {
  const a = [{ id: "x", title: "X" }, { id: "y", title: "Y" }];
  assert.equal(columnsKey(a), columnsKey([...a]));
  assert.notEqual(columnsKey(a), columnsKey([a[1], a[0]]));
  assert.notEqual(columnsKey(a), columnsKey([a[0], { id: "y", title: "Z" }]));
});
