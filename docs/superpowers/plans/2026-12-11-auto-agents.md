# Auto Agents Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** An optional "auto agents" mode in which the usage forecast raises and lowers the agent count between 1 and its own ceiling, instead of only lowering it below `max_workers_total`.

**Architecture:** Two new settings feed `Settings::usage_limits()` and a new `Settings::agent_ceiling()`. The forecast (`src/domain/usage_forecast.rs`) already steps the cap one agent per read; it now starts from a given value and reports a cap even at the ceiling when auto is on. Every place that passes `s.max_workers_total` as the ceiling passes `s.agent_ceiling()` instead; the dispatcher's fallback caps (no fresh reading) use the start value.

**Tech Stack:** Rust (axum, rusqlite), vanilla JS (node:test).

**Spec:** `docs/superpowers/specs/2026-12-11-auto-agents-design.md`

## Global Constraints

- `auto_agents` 0/1, default 0. Off = exactly today's behavior (every existing test stays green unchanged).
- `auto_agents_max` int, default 8, accepted 1..=50 (`PATCH /api/settings` -> 422 otherwise, like the other ranges).
- Start value before the first estimate: `min(max_workers_total, auto_agents_max)`.
- Auto on implies pacing whatever `usage_pace` says.
- Running agents are never stopped; holds (load, 5-hour, week) still apply.
- Per-project: auto on -> board default per-project cap = `auto_agents_max`; a project's own `projects.max_workers` still wins.
- Repo rules: TDD, files under ~400 lines, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `node --test static/js/` before each commit. No home paths or names. Commits as Gekkotron. Never push to `main`.

## Review Focus

1. Auto on, no fresh usage reading (startup, read error, expired token): at most the start value runs, never `auto_agents_max`. Test in Task 2.
2. Auto on, `auto_agents_max` lower than `max_workers_total` (e.g. 3 vs 4): start = 3, ceiling = 3. Test in Task 1.
3. Auto on, forecast at the ceiling: a `PaceCap` is still returned (else the dispatcher would fall back to the start value). Test in Task 1.
4. Auto turned off while a cap of 7 is stored: the next forecast clamps to `max_workers_total` at once. Test in Task 1.
5. Auto on + a project with `max_workers = 1`: that project still runs 1. Test in Task 2.

---

### Task 1: Settings and forecast (pure domain)

**Files:**
- Modify: `src/domain/settings.rs` (keys, struct, defaults, `apply`, `usage_limits`, new methods)
- Modify: `src/domain/usage.rs` (`Limits`, `pace_cap`)
- Modify: `src/domain/usage_forecast.rs` (`Forecast.auto`, `forecast()` start value)
- Test: `src/domain/settings.rs` tests, `src/domain/usage_tests.rs`, `src/domain/usage_forecast_tests.rs`

**Interfaces:**
- Produces:
  - `Settings { .., auto_agents: bool, auto_agents_max: i64 }`; `SETTINGS_KEYS` grows to 12 with `"auto_agents"`, `"auto_agents_max"`.
  - `Settings::agent_ceiling(&self) -> i64`: `auto_agents_max` when `auto_agents`, else `max_workers_total`.
  - `Settings::agent_start(&self) -> i64`: `min(max_workers_total, auto_agents_max)` when `auto_agents`, else `max_workers_total`.
  - `Settings::project_default_cap(&self) -> i64`: `auto_agents_max` when `auto_agents`, else `max_workers_per_project`.
  - `Limits { hold_5h, hold_week, pace, start: Option<i64> }`; `start` is `Some(agent_start())` only when auto is on; `pace = usage_pace || auto_agents`.
  - `Forecast { .., auto: bool }` (= `l.start.is_some()`).
  - `pace_cap(&Forecast)` returns `Some` when `cap < of` **or** `f.auto`.

- [ ] **Step 1: Write the failing tests**

In `src/domain/settings.rs` tests:
```rust
#[test]
fn auto_agents_defaults_off() {
    let s = Settings::defaults(None);
    assert!(!s.auto_agents);
    assert_eq!(s.auto_agents_max, 8);
    assert_eq!(s.agent_ceiling(), 4);
    assert_eq!(s.agent_start(), 4);
    assert_eq!(s.project_default_cap(), 2);
    assert_eq!(s.usage_limits().start, None);
}

#[test]
fn auto_agents_on_sets_ceiling_start_and_pace() {
    let mut s = Settings::defaults(None);
    s.apply("auto_agents", "1");
    s.apply("auto_agents_max", "8");
    s.apply("usage_pace", "0");
    assert_eq!(s.agent_ceiling(), 8);
    assert_eq!(s.agent_start(), 4);
    assert_eq!(s.project_default_cap(), 8);
    let l = s.usage_limits();
    assert!(l.pace);
    assert_eq!(l.start, Some(4));
}

#[test]
fn auto_agents_max_below_total_caps_the_start() {
    let mut s = Settings::defaults(None);
    s.apply("auto_agents", "1");
    s.apply("auto_agents_max", "3");
    assert_eq!(s.agent_ceiling(), 3);
    assert_eq!(s.agent_start(), 3);
}
```

In `src/domain/usage_forecast_tests.rs` (reuse the file's helpers `lim`, sample builders; add `start` to `lim` as `None`):
- `auto_without_estimate_uses_start`: forecaster with one reading and no agents ever running, `Limits{start: Some(4), pace: true, ..}`, `forecast(&l, 8, now)` -> `cap == Some(4)`, `of == 8`, `auto == true`.
- `auto_steps_above_max_workers_total`: readings whose allowed agents is 7.x, `record(.., total = 8)` repeatedly -> cap climbs one per read and reaches 7 (not clamped at 4).
- `auto_off_clamps_a_stored_cap`: after reaching cap 7 with total 8, `forecast(&l_off, 4, now).cap == Some(4)`.

In `src/domain/usage_tests.rs`:
- `pace_cap_at_ceiling_when_auto`: a `Forecast { cap: Some(8), of: 8, auto: true, .. }` -> `pace_cap` is `Some`, `text` ends `at most 8 of 8 agents`.
- `pace_cap_at_ceiling_without_auto_is_none`: same with `auto: false` -> `None` (today's rule).

- [ ] **Step 2: Run to verify they fail**

Run: `cargo test --lib domain::` — Expected: compile errors (`auto_agents`, `start`, `auto` unknown).

- [ ] **Step 3: Implement**

Add the fields, defaults (`auto_agents: false`, `auto_agents_max: 8`), `apply` arms, the three methods, `Limits.start`, `Forecast.auto`. In `Forecaster::forecast`: `cap = l.pace.then(|| self.cap.unwrap_or(l.start.unwrap_or(of)).clamp(1, of))`. In `pace_cap`: `f.cap.filter(|c| *c < f.of || f.auto)`. Fix every other `Limits { .. }` literal (tests, `settings.rs:142`) with `start: None`. Update the doc comments that say "`max_workers_total`" on `Forecast.of` / `PaceCap.of` to "the agent ceiling".

- [ ] **Step 4: Run to verify they pass**

Run: `cargo test --lib domain::` — Expected: PASS, no existing test changed.

- [ ] **Step 5: Commit**

`git commit -m "feat(usage): auto agents settings and a forecast that can raise the cap"`

---

### Task 2: Usage gate and dispatcher use the ceiling

**Files:**
- Modify: `src/usage.rs` (lines using `s.max_workers_total`: `forecast`, `refresh_at` record + log line, `sig`, `full`, `public_at`; `forecast_json` adds `"auto"`; `public_at` `limits` adds `"auto": l.start.is_some()`)
- Modify: `src/autopilot/dispatch.rs` (`read_settings` caps; the `.cap(&settings, caps.total)` call)
- Test: `src/usage_tests.rs`, dispatcher tests next to existing ones (`src/autopilot/` tests module used for the T-603 cap tests)

**Interfaces:**
- Consumes: `Settings::agent_ceiling`, `agent_start`, `project_default_cap`, `Forecast.auto` (Task 1).
- Produces: `GET /api/usage` -> `forecast.auto: bool`, `limits.auto: bool`; cap `of` = the ceiling.

- [ ] **Step 1: Write the failing tests**

`src/usage_tests.rs` (fake `UsageSource`, as the existing tests do):
- `auto_cap_goes_above_max_workers_total`: settings auto on, max 8; feed reads with agents running and a low burn -> `usage.cap(&s, s.agent_ceiling())` reaches `cap > 4` and `of == 8`.
- `auto_public_shows_auto`: `public(&s)["forecast"]["auto"] == true`, `["limits"]["auto"] == true`.

Dispatcher tests (fake store/cmds as the T-603 tests do):
- `auto_without_reading_starts_at_most_start`: auto on, max 8, `max_workers_total` 4, usage gate with no reading, 10 approved cards in one project -> 4 workers started.
- `auto_lifts_per_project_default`: auto on, a forecast cap of 6, 10 approved cards in one project with no override -> 6 started (not 2).
- `auto_keeps_project_override`: same, project `max_workers = 1` -> 1 started.

- [ ] **Step 2: Run to verify they fail**

Run: `cargo test --lib usage autopilot::` — Expected: FAIL (cap stuck at 4, per-project at 2).

- [ ] **Step 3: Implement**

In `src/usage.rs` replace each ceiling use of `s.max_workers_total` with `s.agent_ceiling()` (log line: `"usage: no agent cap, up to {} agents"` keeps its text with the ceiling number). In `read_settings`: `Caps { total: s.agent_start(), per_project: s.project_default_cap() }`. In the run: `ctx.usage.cap(&settings, settings.agent_ceiling())`.

- [ ] **Step 4: Run to verify they pass**

Run: `cargo test` — Expected: all PASS.

- [ ] **Step 5: Commit**

`git commit -m "feat(dispatch): auto agents move the worker cap up to their ceiling"`

---

### Task 3: Settings API and docs

**Files:**
- Modify: `src/api/settings.rs` (`settings_public`, `SettingsUpdate`, validation, write)
- Modify: `docs/BEHAVIOR.md` (settings keys list ~line 84; usage gate agent-cap rule ~line 421; A.3.1 `usage` fields), `docs/ARCHITECTURE.md` (usage gate paragraph ~line 490)
- Test: `src/api/tests_settings_review.rs` (where the settings key tests live)

**Interfaces:**
- Produces: `GET/PATCH /api/settings` carry `auto_agents: bool`, `auto_agents_max: int`.

- [ ] **Step 1: Write the failing tests**

- `settings_auto_agents_roundtrip`: PATCH `{"auto_agents": true, "auto_agents_max": 12}` -> 200, body has both; GET shows them.
- `settings_auto_agents_max_range`: PATCH `{"auto_agents_max": 0}` and `{"auto_agents_max": 51}` -> 422; `50` -> 200.
- Extend the existing key-list assertion test with the two keys.

- [ ] **Step 2: Run to verify they fail**

Run: `cargo test --lib api::` — Expected: FAIL (`deny_unknown_fields` rejects `auto_agents`).

- [ ] **Step 3: Implement**

`auto_agents: Option<bool>`, `auto_agents_max: Option<i64>` with `check_range("body", "auto_agents_max", v, 1, 50)`; push `("auto_agents", i64::from(on))`, `("auto_agents_max", n)`. A change of either publishes live `{"type":"autopilot"}` like the cap settings do. Docs: describe the option, the ceiling, the start value, the per-project lift, `forecast.auto` / `limits.auto`.

- [ ] **Step 4: Run to verify they pass**

Run: `cargo test` — Expected: PASS.

- [ ] **Step 5: Commit**

`git commit -m "feat(api): auto_agents and auto_agents_max settings"`

---

### Task 4: Settings dialog and pacing line

**Files:**
- Modify: `static/partials/settings.html` (Agents section)
- Modify: `static/js/settings.js` (`FIELD_RANGE`, `limitError`, open/save, hide logic)
- Modify: `static/js/usage.js` (`pacingLine`)
- Test: `static/js/settings.test.js`, `static/js/usage.test.js`

**Interfaces:**
- Consumes: `auto_agents`, `auto_agents_max` (Task 3); `forecast.auto` (Task 2).
- Produces: `export function autoAgentsHidden(on: boolean) -> string[]` in `settings.js`: the selectors hidden while auto is on: `["#s-max-total", "#s-max-per-project", "#s-usage-pace"]` (each one's enclosing `.field` gets `hidden`).

- [ ] **Step 1: Write the failing tests**

`usage.test.js`:
```js
test("pacingLine says Auto when auto agents are on", () => {
  const u = { forecast: { cap: 6, of: 8, estimated: true, auto: true, five_hour: null } };
  assert.equal(pacingLine(u), "Auto: 6 of 8 agents may run");
});
```
`settings.test.js`:
- `limitError("auto_agents_max", 50) === ""`, `limitError("auto_agents_max", 51)` === `"Auto agents: a whole number from 1 to 50"`.
- `autoAgentsHidden(true)` deep-equals the three selectors; `autoAgentsHidden(false)` is `[]`.

- [ ] **Step 2: Run to verify they fail**

Run: `node --test static/js/` — Expected: FAIL.

- [ ] **Step 3: Implement**

HTML: in the Agents grid add a checkbox `#s-auto-agents` ("Auto agents: set the number of agents from the usage forecast") and a number field `#s-auto-agents-max` ("At most", min 1 max 50), the number field shown only while checked. JS: add `auto_agents_max: "#s-auto-agents-max"` to `SETTINGS_FIELDS`, `FIELD_RANGE.auto_agents_max = [1, 50]`; on open and on checkbox `change`, toggle `hidden` on the `.field` of each selector from `autoAgentsHidden`; save sends `auto_agents` when it changed (same pattern as `usage_pace`). Hidden fields keep their values and are still validated. `pacingLine`: when `f.auto && f.estimated` -> `Auto: ${cap} of ${of} agents may run`.

- [ ] **Step 4: Run to verify they pass**

Run: `node --test static/js/` then the full gate (`cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test`) — Expected: PASS.

- [ ] **Step 5: Manual check**

Run kanbot on a scratch port with a throwaway DB (see memory `headless-chrome-ui-check`): toggle Auto agents in Settings, confirm the three fields hide/show and the values survive a save.

- [ ] **Step 6: Commit**

`git commit -m "feat(ui): auto agents option in Settings"`
