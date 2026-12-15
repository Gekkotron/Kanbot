use super::*;
use crate::ext::se;

/// The text `Orca` writes when the app is closed, as captured from Orca 1.4.305.
const DOWN: &str = "orca agent list failed (1): [runtime_unavailable] Could not read Orca \
                    runtime metadata at <app support>/orca/orca-runtime.json.";

#[test]
fn the_code_is_read_from_the_brackets() {
    assert_eq!(code(DOWN), Some("runtime_unavailable"));
    assert_eq!(code("orca agent send failed (1): no code here"), None);
    assert_eq!(code("se agents list failed (1): [x] y"), None);
}

#[test]
fn a_closed_app_is_unreachable_and_transient_never_a_refusal() {
    // `se`'s refusal test alone would see `unavailable` and call this a refusal.
    assert!(!se::is_refusal(DOWN));
    assert!(se::is_transient(DOWN));
    assert!(se::is_unreachable(DOWN));
    assert!(!se::is_timeout(DOWN));
    assert!(se::is_unreachable(
        "orca not runnable (No such file or directory)"
    ));
}

#[test]
fn refusal_codes_refuse_every_card() {
    let e = "orca worktree create failed (1): [runtime_access_denied] EACCES on the socket";
    assert!(se::is_refusal(e));
    assert!(!se::is_transient(e));
    assert!(!se::is_unreachable(e));
}

#[test]
fn a_work_refusal_is_neither_a_refusal_nor_transient() {
    for e in [
        "orca worktree rm failed (1): [worktree_dirty] Worktree has uncommitted changes",
        "orca agent send failed (1): [selector_not_found] unavailable session",
        "orca agent send failed (1): [agent_unavailable] the session cannot be verified",
        "orca worktree rm failed (1): [runtime_error] fatal: contains modified files",
        "orca worktree create failed (1): [invalid_argument] name taken",
    ] {
        assert!(!se::is_refusal(e), "{e}");
        assert!(!se::is_transient(e), "{e}");
        assert!(!se::is_unreachable(e), "{e}");
    }
}

#[test]
fn a_removal_still_running_is_tried_again_but_orca_is_up() {
    let e = "orca worktree rm failed (1): [worktree_removal_in_progress] still removing";
    assert!(se::is_transient(e));
    assert!(!se::is_unreachable(e));
    assert!(!se::is_refusal(e));
}

#[test]
fn a_code_less_text_falls_back_to_the_shared_classifier() {
    let e = "orca worktree list failed (1): connect ECONNREFUSED: connection refused";
    assert!(se::is_transient(e));
    assert!(se::is_unreachable(e));
    assert!(!se::is_transient("orca worktree list failed (1): bad flag"));
}

#[test]
fn only_kanbots_kill_is_a_timeout() {
    let killed = "orca agent launch failed (signal): timed out";
    assert!(se::is_timeout(killed));
    let own = "orca agent launch failed (1): [runtime_timeout] request timed out (not sent)";
    assert!(!se::is_timeout(own));
    assert!(se::is_transient(own));
}

#[test]
fn a_lost_reply_may_have_done_the_work() {
    let lost = "orca agent launch failed (1): [runtime_timeout] request timed out";
    assert!(se::is_timeout(lost));
    assert!(se::is_timeout(
        "orca agent send failed (1): [operation_unknown] outcome unknown"
    ));
    let after = "orca agent launch failed (1): [runtime_unavailable] socket closed (sent)";
    assert!(se::is_timeout(after));
    assert!(!se::is_timeout(DOWN));
}

#[test]
fn se_texts_keep_their_meaning() {
    assert!(se::is_refusal("se worktree create failed (3): unavailable"));
    assert!(se::is_unreachable("se not runnable (x)"));
    assert!(se::is_timeout("se layout run failed (signal): timed out"));
}

#[test]
fn a_timeout_before_the_launch_is_tried_again_and_never_a_lost_launch() {
    let killed = not_launched("orca agent list failed (signal): timed out".into());
    assert_eq!(
        killed,
        "orca launch failed (not launched): [launch_not_started] orca agent list failed \
         (signal): timed out"
    );
    assert!(!se::is_timeout(&killed));
    assert!(se::is_transient(&killed));
    // A killed call may mean Orca stopped answering: that stays visible.
    assert!(se::is_unreachable(&killed));
    assert!(!se::is_refusal(&killed));
    let lost =
        not_launched("orca terminal close failed (1): [operation_unknown] outcome unknown".into());
    assert!(!se::is_timeout(&lost) && se::is_transient(&lost), "{lost}");
    assert!(!se::is_unreachable(&lost));
    // Anything else is left as it was.
    assert_eq!(not_launched(DOWN.into()), DOWN);
}

#[test]
fn the_operation_id_of_a_lost_launch_is_read_from_its_text() {
    let e = "orca agent launch failed (1): [agent_session_operation_unknown] lost (operation op-9)";
    assert_eq!(operation_id(e), Some("op-9"));
    assert_eq!(operation_id("orca agent launch failed (1): [x] lost"), None);
}
