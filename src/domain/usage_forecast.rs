//! The usage forecast and the agent cap (docs/BEHAVIOR.md, A.1.6). Pure, no I/O.
//!
//! Every good read of the usage is one [`Sample`], with the number of agents (workers and
//! reviews) running at that moment. The burn rate of a window is the slope of its recent
//! readings; the forecast at the reset is `used + burn × time left`. The burn divided by the
//! agents gives a per-agent rate (smoothed), and the budget left before the hold gives how many
//! agents can run until the reset: the cap. It moves one step per read, so it does not flap.
//! With auto agents a reset never lowers the cap: it frees budget (T-647).

use super::{Limits, PACE_GRACE_SECS, Reading, WINDOW_SECS, Window};

/// Length of the weekly window, in seconds.
pub const WEEK_SECS: i64 = 7 * 86_400;
/// The 5-hour burn rate is the slope over this many seconds of readings.
pub const BURN_SPAN_5H: i64 = 30 * 60;
/// The weekly percent moves slowly: its slope uses a longer span.
pub const BURN_SPAN_WEEK: i64 = 2 * 3600;
/// Readings are kept this long (the 5-hour window of the sparkline).
pub const KEEP_SECS: i64 = WINDOW_SECS;
/// Two readings closer than this make no slope.
const MIN_SPAN: i64 = 4 * 60;
/// Weight of the newest per-agent rate in the smoothed one.
const SMOOTH: f64 = 0.5;
/// The cap drops only once it would overshoot by more than this many agents.
const DEAD_BAND: f64 = 0.25;
/// Two reset times this close are the same window (the endpoint's time may jitter).
const SAME_WINDOW: i64 = 60;
/// Rounding slack when an exact number of agents fits.
const EPS: f64 = 1e-6;

/// One good read: when, what, and how many agents were running.
#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    /// Unix seconds.
    pub at: i64,
    pub reading: Reading,
    /// Workers and reviews running at the read.
    pub agents: i64,
}

/// Length of the daily window, in seconds.
pub const DAY_SECS: i64 = 24 * 3600;

/// The usage windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    FiveHour,
    Week,
    /// A daily quota: a short window that ends at its own reset; uses the 5-hour hold.
    Day,
}

impl Kind {
    /// Every window kind.
    pub const ALL: [Kind; 3] = [Kind::FiveHour, Kind::Week, Kind::Day];

    /// The name in texts and in `bound`.
    pub fn label(self) -> &'static str {
        match self {
            Kind::FiveHour => "5-hour",
            Kind::Week => "weekly",
            Kind::Day => "daily",
        }
    }
    fn of(self, r: &Reading) -> Option<&Window> {
        match self {
            Kind::FiveHour => r.five_hour.as_ref(),
            Kind::Week => r.week.as_ref(),
            Kind::Day => r.day.as_ref(),
        }
    }
    fn span(self) -> i64 {
        match self {
            Kind::FiveHour | Kind::Day => BURN_SPAN_5H,
            Kind::Week => BURN_SPAN_WEEK,
        }
    }
    fn length(self) -> i64 {
        match self {
            Kind::FiveHour => WINDOW_SECS,
            Kind::Week => WEEK_SECS,
            Kind::Day => DAY_SECS,
        }
    }
    /// The percent the forecast aims at: the hold, or 100 when the hold is off.
    pub fn target(self, l: &Limits) -> i64 {
        let h = match self {
            Kind::FiveHour | Kind::Day => l.hold_5h,
            Kind::Week => l.hold_week,
        };
        if h > 0 { h } else { 100 }
    }
    fn index(self) -> usize {
        self as usize
    }
}

/// The forecast of one window.
#[derive(Debug, Clone, PartialEq)]
pub struct Outlook {
    /// Percent used now.
    pub pct: f64,
    /// Burn rate, percent per hour.
    pub burn: f64,
    /// Forecast percent at the reset.
    pub at_reset: f64,
    /// Reset time, unix seconds.
    pub resets_at: i64,
    /// The percent aimed at (the hold, 100 when the hold is off).
    pub target: i64,
    /// When the target is reached at this burn, if before the reset (unix seconds).
    pub hold_at: Option<i64>,
    /// Agents that fit in the budget left until the reset; `None` without a per-agent rate.
    pub allowed: Option<f64>,
}

/// The forecast of both windows and the cap.
#[derive(Debug, Clone, PartialEq)]
pub struct Forecast {
    pub five_hour: Option<Outlook>,
    pub week: Option<Outlook>,
    pub day: Option<Outlook>,
    /// Agents allowed (workers and reviews), 1..=`of`; `None` while the pace rule is off.
    pub cap: Option<i64>,
    /// The agent ceiling: `max_workers_total`, or `auto_agents_max` with auto agents.
    pub of: i64,
    /// The window whose budget sets the cap, when one does.
    pub bound: Option<Kind>,
    /// The agents the estimate allows, 1..=`of`, which the cap steps toward; `None` without
    /// an estimate.
    pub target: Option<i64>,
    /// A per-agent rate is known: a board agent has run. `cap` is then usually the estimate,
    /// but right after a 5-hour reset it may be the default (`of`; with auto agents the cap
    /// before the reset, at least the start value) when neither window has an estimate yet;
    /// the week window usually has one.
    pub estimated: bool,
    /// Auto agents are on: the cap may sit at the ceiling and still counts.
    pub auto: bool,
    /// The readings of the current 5-hour window: (unix seconds, percent).
    pub readings: Vec<(i64, f64)>,
}

/// Least-squares slope of `(unix seconds, percent)` points, in percent per hour.
fn slope(points: &[(i64, f64)]) -> Option<f64> {
    let (first, last) = (points.first()?, points.last()?);
    if points.len() < 2 || last.0 - first.0 < MIN_SPAN {
        return None;
    }
    let n = points.len() as f64;
    let t0 = first.0;
    let mx = points.iter().map(|p| (p.0 - t0) as f64).sum::<f64>() / n;
    let my = points.iter().map(|p| p.1).sum::<f64>() / n;
    let (mut num, mut den) = (0.0, 0.0);
    for p in points {
        let dx = (p.0 - t0) as f64 - mx;
        num += dx * (p.1 - my);
        den += dx * dx;
    }
    (den > 0.0).then(|| (num / den * 3600.0).max(0.0))
}

fn same(a: &Window, b: &Window) -> bool {
    (a.resets_at - b.resets_at).abs() <= SAME_WINDOW
}

/// The step rule: one agent up once a whole one more fits, one down once the cap overshoots
/// by more than the dead band; straight to the target when there is no cap yet.
pub fn step(prev: Option<i64>, allowed: f64, total: i64) -> i64 {
    let total = total.max(1);
    let Some(c) = prev else {
        return ((allowed + EPS).floor().min(total as f64) as i64).clamp(1, total);
    };
    let c = c.clamp(1, total);
    let next = if allowed + EPS >= (c + 1) as f64 {
        c + 1
    } else if allowed < c as f64 - DEAD_BAND {
        c - 1
    } else {
        c
    };
    next.clamp(1, total)
}

/// The readings, the smoothed per-agent rates and the cap, kept between reads.
#[derive(Debug, Clone, Default)]
pub struct Forecaster {
    samples: Vec<Sample>,
    /// Percent per hour per agent, by [`Kind`].
    per_agent: [Option<f64>; 3],
    cap: Option<i64>,
    /// Auto agents: a new 5-hour or weekly window opened and no estimate has run since, so the
    /// next one may lower the cap at once.
    renewed: bool,
}

impl Forecaster {
    /// The newest reading.
    pub fn last(&self) -> Option<&Sample> {
        self.samples.last()
    }

    /// The burn of `w` (percent per hour) and the mean agents behind it, from the readings
    /// of the same window up to `span` before `at`; else the average since the window opened
    /// and the newest agent count (after a restart).
    fn burn(&self, k: Kind, w: &Window, at: i64) -> Option<(f64, f64)> {
        let pts: Vec<&Sample> = self
            .samples
            .iter()
            .filter(|s| s.at >= at - k.span() && s.at <= at)
            .filter(|s| k.of(&s.reading).is_some_and(|x| same(x, w)))
            .collect();
        let xy: Vec<(i64, f64)> = pts
            .iter()
            .filter_map(|s| Some((s.at, k.of(&s.reading)?.pct)))
            .collect();
        if let Some(b) = slope(&xy) {
            let agents = pts.iter().map(|s| s.agents as f64).sum::<f64>() / pts.len() as f64;
            return Some((b, agents));
        }
        let elapsed = k.length() - (w.resets_at - at);
        if !(PACE_GRACE_SECS..=k.length()).contains(&elapsed) {
            return None;
        }
        let agents = pts.last().map_or(0.0, |s| s.agents as f64);
        Some((w.pct * 3600.0 / elapsed as f64, agents))
    }

    /// The outlook of one window at `now`, from the newest reading.
    fn outlook(&self, k: Kind, l: &Limits, now: i64) -> Option<Outlook> {
        let last = self.last()?;
        let w = k.of(&last.reading)?;
        if now >= w.resets_at {
            return None;
        }
        let (burn, _) = self.burn(k, w, last.at)?;
        let left_h = (w.resets_at - now) as f64 / 3600.0;
        let target = k.target(l);
        let budget = (target as f64 - w.pct).max(0.0);
        let hold_at = (burn > 0.0 && w.pct < target as f64)
            .then(|| now + (budget / burn * 3600.0).round() as i64)
            .filter(|t| *t < w.resets_at);
        let allowed = self.per_agent[k.index()].map(|r| {
            if r > 0.0 {
                budget / (r * left_h)
            } else {
                f64::INFINITY
            }
        });
        Some(Outlook {
            pct: w.pct,
            burn,
            at_reset: w.pct + burn * left_h,
            resets_at: w.resets_at,
            target,
            hold_at,
            allowed,
        })
    }

    /// The tighter window's allowed agents, and which window it is.
    fn allowed(&self, l: &Limits, now: i64) -> Option<(f64, Kind)> {
        Kind::ALL
            .into_iter()
            .filter_map(|k| Some((self.outlook(k, l, now)?.allowed?, k)))
            .min_by(|a, b| a.0.total_cmp(&b.0))
    }

    /// Take one good read: keep it, update the per-agent rates, and step the cap toward the
    /// allowed agents (only while the pace rule is on). A new 5-hour window restarts the cap;
    /// with auto agents a new 5-hour or weekly window keeps it (at least the start value) until
    /// the next estimate, which may lower it at once.
    pub fn record(&mut self, s: Sample, l: &Limits, total: i64) {
        // The short window: the 5-hour one, else the day window when there is no 5-hour.
        let short = if s.reading.five_hour.is_some() {
            Kind::FiveHour
        } else {
            Kind::Day
        };
        let new_window =
            |k: Kind| match (self.last().and_then(|p| k.of(&p.reading)), k.of(&s.reading)) {
                (Some(a), Some(b)) => !same(a, b),
                _ => false,
            };
        let (new_short, new_week) = (new_window(short), new_window(Kind::Week));
        match l.start {
            Some(start) if new_short || new_week => {
                let top = total.max(1);
                let start = start.clamp(1, top);
                self.cap = Some(self.cap.map_or(start, |c| c.max(start)).min(top));
                self.renewed = true;
            }
            None if new_short => self.cap = None,
            _ => {}
        }
        let at = s.at;
        self.samples.retain(|p| p.at > at - KEEP_SECS && p.at < at);
        self.samples.push(s);
        let reading = self.samples[self.samples.len() - 1].reading.clone();
        for k in Kind::ALL {
            let Some(w) = k.of(&reading).filter(|w| at < w.resets_at) else {
                continue;
            };
            if let Some((burn, agents)) = self.burn(k, w, at).filter(|(_, a)| *a > 0.0) {
                let now_rate = burn / agents;
                let slot = &mut self.per_agent[k.index()];
                *slot = Some(slot.map_or(now_rate, |p| p * (1.0 - SMOOTH) + now_rate * SMOOTH));
            }
        }
        if !l.pace {
            self.cap = None;
            self.renewed = false;
            return;
        }
        if let Some((a, _)) = self.allowed(l, at) {
            let next = match (self.cap, l.start) {
                // Auto agents: the first estimate may lower the start at once, but raises it
                // one step per read like any other cap.
                (None, Some(start)) => step(None, a, total).min(start.clamp(1, total.max(1))),
                // The first estimate after a reset: lower at once, never higher than the cap
                // kept through the reset.
                (Some(c), Some(_)) if self.renewed => step(None, a, total).min(c),
                (prev, _) => step(prev, a, total),
            };
            self.cap = Some(next);
            self.renewed = false;
        }
    }

    /// The forecast at `now`, from the readings kept; `None` before the first read.
    pub fn forecast(&self, l: &Limits, total: i64, now: i64) -> Option<Forecast> {
        let last = self.last()?;
        let five_hour = self.outlook(Kind::FiveHour, l, now);
        let week = self.outlook(Kind::Week, l, now);
        let day = self.outlook(Kind::Day, l, now);
        let of = total.max(1);
        let cap = l
            .pace
            .then(|| self.cap.unwrap_or(l.start.unwrap_or(of)).clamp(1, of));
        let allowed = self.allowed(l, now);
        let estimated = self.per_agent.iter().any(Option::is_some);
        let bound = allowed.filter(|(a, _)| *a < of as f64).map(|(_, k)| k);
        let target = allowed.map(|(a, _)| ((a + EPS).floor().min(of as f64) as i64).max(1));
        // The chart: the 5-hour window, else the day window when there is no 5-hour.
        let chart = if last.reading.five_hour.is_some() {
            Kind::FiveHour
        } else {
            Kind::Day
        };
        let readings = match chart.of(&last.reading) {
            Some(w) => self
                .samples
                .iter()
                .filter_map(|s| {
                    let x = chart.of(&s.reading).filter(|x| same(x, w))?;
                    Some((s.at, x.pct))
                })
                .collect(),
            None => Vec::new(),
        };
        Some(Forecast {
            five_hour,
            week,
            day,
            cap,
            of,
            bound,
            target,
            estimated,
            auto: l.start.is_some(),
            readings,
        })
    }
}

#[cfg(test)]
#[path = "usage_forecast_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "usage_day_tests.rs"]
mod day_tests;

#[cfg(test)]
#[path = "usage_forecast_auto_tests.rs"]
mod auto_tests;
