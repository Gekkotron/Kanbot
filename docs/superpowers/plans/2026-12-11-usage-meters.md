# Usage meters Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace the drawer's forecast line and sparkline with one meter per usage window, plus a pacing line that says when the cap is not yet an estimate.

**Architecture:** The backend adds `forecast.estimated` (a per-agent rate exists). `static/js/usage.js` gains pure helpers: `meterModel` builds a plain object per window, `usageMeters` renders the HTML, and `pacingLine` builds the pacing text. `agents.js` renders them in place of the old line and sparkline.

**Tech Stack:** Rust (serde_json), vanilla ES modules, `node --test`.

**Spec:** docs/superpowers/specs/2026-12-11-usage-meters-design.md

## Global Constraints

- Copy, verbatim: `5-hour window`, `Week`, `resets HH:MM`, `N% now → M% at reset`, `held until HH:MM`, `hits the hold at HH:MM`, `stays under the hold`, `hold N%`, `Pacing: N of M agents may run`, `Pacing: no estimate yet (no board agent has run since Kanbot started)`, `5-hour burn B%/h`.
- No source file over ~400 lines.
- Every inserted string goes through `escapeHTML`.

## Review Focus

- A window with `pct` but no forecast (e.g. the first read): used fill only, no projection, no status.
- A hold that is off (`limits.hold_5h` 0): no tick, no label, no status; the forecast's `hold` is 100.
- Forecast over 100 % (e.g. 114): the projection stops at 100 %, and the text still says `114% at reset`.
- `usage` with neither window, only an `error`: the meters are empty and the `usageLine` error text shows instead.
- A forecast with a burn but `cap` null (pace off): the pacing line shows the burn only.

---

### Task 1: `forecast.estimated` in the API

**Files:** Modify `src/domain/usage_forecast.rs` (Forecast struct + `forecast()`), `src/usage.rs` (`forecast_json`); Test `src/domain/usage_forecast_tests.rs`, `src/usage_tests.rs`; Docs `docs/BEHAVIOR.md` (A.3.1 `forecast` shape).

**Interfaces:** Produces `Forecast.estimated: bool` = `self.allowed(l, now).is_some()`, serialized as `"estimated"`.

- [ ] Test: readings with `agents: 0` → `estimated == false`; with agents > 0 → `true`.
- [ ] Test: `/api/usage` JSON `forecast.estimated` is present.
- [ ] Implement, run `cargo test usage`, commit.

### Task 2: meters and pacing in `usage.js`

**Files:** Modify `static/js/usage.js`, `static/js/usage.test.js`.

**Interfaces:** Produces:
- `meterModel(label, win, outlook, holdOn, now) -> {label, reset, used, at|null, hold|null, state:"ok"|"warn"|"held"|null, status, usedPct, projPct, holdPct|null} | null`.
- `usageMeters(u, now) -> string` (HTML; "" without a window).
- `pacingLine(u) -> string`.
- `forecastLine` and `sparkline` are removed.

- [ ] Tests: the live data example (31.5/38.6/50, week 45.3/64.5/48 with hold_at), over 100, hold off, no forecast, and held. Then the pacing variants: estimated, not estimated, pace off.
- [ ] Implement; `node --test static/js/*.test.js`; commit.

### Task 3: drawer + CSS + contract

**Files:** Modify `static/js/agents.js` (render `usageMeters` + `pacingLine`, the `usageLine` error only when there are no meters, the hold notice only), `static/css/task-rail.css` (`.usage-meter*`, drop `.usage-spark*`, `.agents__forecast`), `docs/BEHAVIOR.md` (B.5 Agents panel row).

- [ ] Check in a scratch-port kanbot with headless Chrome (memory: headless-chrome-ui-check), dark + light themes.
- [ ] fmt, clippy, cargo test, node tests; commit.
