//! A refused worker CLI holds every start for 10 minutes: no loop over the Approved cards
//! (docs/BEHAVIOR.md, A.1.8, step 4).

use chrono::{Duration, Utc};

use super::tests::{creates, enabled, se_list};
use super::*;
use crate::autopilot::testutil::Fixture;
use crate::ext::cmd::CmdOutput;

const REFUSED: &str = "provider 'gemini' is not enabled for this workspace (validation_failed)";
const TEXT: &str = "Gemini CLI is not enabled in super.engineering: install it and turn it on \
                    there, or pick another worker agent in Settings";

fn board(n: usize) -> (Fixture, Vec<String>) {
    let f = Fixture::new();
    enabled(&f);
    let repo = f.project("demo", "normal");
    f.settings(&[("max_workers_total", 50), ("max_workers_per_project", 50)]);
    let cards = (0..n)
        .map(|i| f.card_in("demo", &format!("card {i}"), "approved", "normal"))
        .collect();
    f.fake.on(
        "/fake/bin/se workspace list",
        se_list(&[(&repo, "se-demo")]),
    );
    f.ctx
        .store
        .write(|tx| {
            crate::store::settings::set_text_settings(tx, &[("worker_provider", Some("gemini"))])
        })
        .unwrap();
    f.fake
        .on("/fake/bin/se layout run", CmdOutput::fail(3, REFUSED));
    super::tests::answer_creates(&f);
    (f, cards)
}

#[test]
fn a_refused_cli_holds_the_next_passes_without_a_claim_or_a_worktree() {
    let (f, cards) = board(3);
    let t0 = Utc::now();
    let r = run_dispatch_at(&f.ctx, t0);
    assert_eq!(r.error.as_deref(), Some(TEXT));
    assert_eq!(creates(&f).len(), 1);
    let claims = |f: &Fixture| -> usize { cards.iter().map(|c| f.comments(c).len()).sum() };
    let before = claims(&f);
    let r = run_dispatch_at(&f.ctx, t0 + Duration::minutes(5));
    assert_eq!(creates(&f).len(), 1, "no second worktree inside the hold");
    assert_eq!(claims(&f), before, "no card was claimed");
    assert_eq!(r.error.as_deref(), Some(TEXT), "{r:?}");
    assert!(r.result.contains(TEXT), "{}", r.result);
}

#[test]
fn the_hold_ends_after_ten_minutes_and_the_failure_count_is_untouched() {
    let (f, cards) = board(2);
    let t0 = Utc::now();
    run_dispatch_at(&f.ctx, t0);
    assert_eq!(creates(&f).len(), 1);
    run_dispatch_at(&f.ctx, t0 + Duration::minutes(11));
    assert_eq!(creates(&f).len(), 2, "tried again after the hold");
    for id in &cards {
        assert!(!f.ctx.backoff.skip(id), "no back-off on {id}");
        assert_eq!(f.status(id), "approved");
    }
}
