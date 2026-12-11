# Usage meters in the Agents drawer (T-596)

## Why

The drawer's usage block was two dense lines (`forecast: 39% at reset 11:40 (hold 50%) ·
burn 10%/h · cap 3 of 3`) and a 240×40 sparkline. The sparkline's x-axis spans the whole
5-hour window but readings only exist since Kanbot started, so it often drew a short squiggle
at the right edge. The week's forecast showed only when the week set the agent cap, so a week
about to hit its hold went unseen. `cap 3 of 3` also showed when the pacer had no estimate
at all.

## What was picked

Mockups of three designs (two meters, chart and figures, verdict first) were compared on the
card. The human picked **A, two meters**.

## The design

Under a `Claude usage` heading, one meter per window (5-hour, then week):

- Title row: `5-hour window` / `Week`, and `resets HH:MM` (weekday first when over 24 h away).
- A bar from 0 to 100 %: solid fill = used now; a hatched segment from used to the forecast
  at the reset (capped at 100 %); a tick and a `hold N%` label at the hold, only while that
  hold is on.
- Under it: `32% now → 39% at reset`, and a status with a colored dot:
  `held until HH:MM` (used ≥ hold), `hits the hold at HH:MM` (`hold_at` set),
  `stays under the hold` (hold on), nothing when the hold is off.
- Color: green (under), amber (will hit), red (held), from the theme's status colors.
- A window with no forecast shows the used fill only (no projection, no status).
- A pacing line under both meters:
  `Pacing: N of M agents may run · 5-hour burn B%/h`, or
  `Pacing: no estimate yet (no board agent has run since Kanbot started) · …`, or just the
  burn while `usage_pace` is off.
- The hold notice (`⏸ <hold>. New workers…`) stays. The cap notice is dropped: the pacing
  line says it.

The old forecast line and sparkline go. The Settings modal keeps its one-line usage text.

## API

`forecast` gains `"estimated": bool`: true once a per-agent rate exists for a window, so the
cap is an estimate rather than the `max_workers_total` default. This is an addition to a
Kanbot-only object, so existing clients are unaffected.

## Calls made by the builder

- The hatched segment, tick and label positions are percentages of the bar width.
- Status colors: `--green`, `--amber`, `--prio-crit` (the latter already clears AA on every
  dark popup surface).
