//! The `kanbot.log` line of an autopilot pass. Passes run at least once a minute, so a pass
//! is only logged when its outcome differs from the previous pass of the same kind.

use super::PassResult;

/// The line for a `kind` ("dispatch" or "sync") pass that gave `r`, after a pass that gave
/// `prev` (result, error); `None` when nothing changed. `Err` lines are warnings.
pub fn pass_line(
    kind: &str,
    prev: (Option<&str>, Option<&str>),
    r: &PassResult,
) -> Option<Result<String, String>> {
    if prev == (Some(r.result.as_str()), r.error.as_deref()) {
        return None;
    }
    Some(match &r.error {
        Some(e) => Err(format!("autopilot {kind}: {e}")),
        None => Ok(format!("autopilot {kind}: {}", r.result)),
    })
}

/// Log the pass, if [`pass_line`] has a line for it.
pub fn log_pass(kind: &str, prev: (Option<&str>, Option<&str>), r: &PassResult) {
    match pass_line(kind, prev, r) {
        Some(Ok(line)) => tracing::info!("{line}"),
        Some(Err(line)) => tracing::warn!("{line}"),
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pass(result: &str, error: Option<&str>) -> PassResult {
        PassResult {
            result: result.into(),
            error: error.map(String::from),
        }
    }

    #[test]
    fn the_first_pass_is_logged() {
        assert_eq!(
            pass_line("dispatch", (None, None), &pass("nothing to start", None)),
            Some(Ok("autopilot dispatch: nothing to start".into()))
        );
    }

    #[test]
    fn the_same_outcome_again_is_not_logged() {
        let r = pass("nothing to start", None);
        assert_eq!(
            pass_line("sync", (Some("nothing to start"), None), &r),
            None
        );
        let r = pass("", Some("se refused"));
        assert_eq!(
            pass_line("dispatch", (Some(""), Some("se refused")), &r),
            None
        );
    }

    #[test]
    fn a_change_is_logged_and_an_error_is_a_warning() {
        let r = pass("started T-1", None);
        assert_eq!(
            pass_line("dispatch", (Some("nothing to start"), None), &r),
            Some(Ok("autopilot dispatch: started T-1".into()))
        );
        let r = pass("", Some("T-2: could not start a worker: boom"));
        assert_eq!(
            pass_line("dispatch", (Some("started T-1"), None), &r),
            Some(Err(
                "autopilot dispatch: T-2: could not start a worker: boom".into()
            ))
        );
    }
}
