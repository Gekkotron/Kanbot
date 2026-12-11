# Auto agents: the usage forecast raises and lowers the agent count

Status: design, awaiting approval. Size: a small change.

## Intent

An optional mode in which Kanbot sets the number of agents (workers + reviews) on its own,
up and down, from the usage forecast, so each window lands near its limit at the reset
instead of leaving budget unused. Today the forecast's agent cap (T-531, `usage_pace`) can
only lower the count: it is clamped to `max_workers_total`.

## Goals

- One on/off option, off by default; off means exactly today's behavior.
- When on, the agent cap moves between 1 and a ceiling of its own, `auto_agents_max`.
- When on, the settings UI hides `max_workers_total` (and the settings it overrides).

## Non-goals

- No new forecast math: the existing burn rate, per-agent rate and one-step-per-read rule
  (`step()` in `src/domain/usage_forecast.rs`) stay as they are.
- No stopping of running agents: a lower cap only stops new starts, as today.

## Anti-goals

- A bad estimate must never start an unbounded number of agents: the ceiling always holds,
  and the load hold and the usage holds still apply.

## Approaches

- **A. New option with its own ceiling (picked).** `auto_agents` 0/1 (default 0) and
  `auto_agents_max` (default 8). Explicit opt-in, a hard ceiling, no change for anyone who
  leaves it off.
- B. Let `usage_pace` exceed `max_workers_total` up to 2x. Rejected: not optional, it would
  change the behavior of everyone who has pacing on today.
- C. No ceiling, forecast only. Rejected: one bad per-agent rate after a restart or a new
  window could start a dozen agents.

## Design

- Settings (`src/domain/settings.rs`, store, `PATCH /api/settings`): `auto_agents` (0/1,
  default 0) and `auto_agents_max` (int, default 8, clamped 1..50; my call on the range).
- Forecast: the ceiling passed as `total` to `Forecaster::record` / `forecast` / `step` is
  `auto_agents_max` when `auto_agents` is on, `max_workers_total` otherwise. With
  `auto_agents` on the controller runs whatever `usage_pace` says (auto implies pacing).
- Before the first estimate (no per-agent rate yet) the cap is `min(max_workers_total,
  auto_agents_max)`: the last manual value is the starting point, then the forecast moves it.
- Dispatcher (`src/autopilot/dispatch.rs`): while `auto_agents` is on, the total cap is the
  auto cap, and the per-project cap is the auto cap too, except for a project with its own
  `projects.max_workers`, which keeps it. Without this, one busy project stays at 2.
- Review queue: unchanged rule (no review starts while workers + reviews >= cap); it reads
  the same cap.
- Texts: the cap part of the result line keeps its wording, with the ceiling as the "of":
  `at most 6 of 8 agents`. The log line on a cap change is unchanged.
- UI (`static/js/settings.js` + template): an "Auto agents" checkbox and an "at most" number
  field. While checked, hide `max_workers_total`, `max_workers_per_project` and the
  `usage_pace` checkbox (they no longer apply); their values are kept, not reset.
- `GET /api/usage` / `GET /api/agents`: expose `auto_agents` so the usage line can say
  "auto: 6 of 8".
- Docs: BEHAVIOR.md (settings keys, A.1.6 agent cap), ARCHITECTURE.md if a file is added.

## Left to the builder

- Exact UI placement and labels of the two new fields.
- Test layout (domain unit tests for the ceiling switch, API tests for the settings,
  dispatcher test for the per-project lift, `settings.test.js` for the hiding).
