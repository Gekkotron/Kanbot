import { test } from "node:test";
import assert from "node:assert/strict";
import { parseRoute, parseTaskRoute } from "./router.js";

test("parseRoute reads the project slug", () => {
  assert.equal(parseRoute("/p/kanbot"), "kanbot");
  assert.equal(parseRoute("/p/kanbot/"), "kanbot");
  assert.equal(parseRoute("/p/my-proj2/t/T-001"), "my-proj2");
  assert.equal(parseRoute("/"), null);
  assert.equal(parseRoute("/t/T-001"), null);
  assert.equal(parseRoute("/p/Bad"), null);
  assert.equal(parseRoute("/p/9nope"), null);
});

test("parseTaskRoute reads the card id", () => {
  assert.equal(parseTaskRoute("/p/kanbot/t/T-001"), "T-001");
  assert.equal(parseTaskRoute("/t/T-001/"), "T-001");
  assert.equal(parseTaskRoute("/t/T%2D002"), "T-002");
  assert.equal(parseTaskRoute("/p/kanbot"), null);
  assert.equal(parseTaskRoute("/"), null);
});
