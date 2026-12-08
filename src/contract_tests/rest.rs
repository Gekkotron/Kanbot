//! Read routes: every recorded GET is replayed on the fixture board.

use std::collections::BTreeSet;

use serde_json::json;

use super::{assert_matches, contract_dir, localize, read_json, seed, stale_allowances};
use crate::api::testutil::Harness;

async fn replay(phase_8: bool) {
    let routes = read_json(&contract_dir().join("routes.json"));
    let (h, _fake) = Harness::new().with_autopilot(|_| {});
    seed(&h.state.store);
    let mut used = BTreeSet::new();
    let mut failures = Vec::new();
    let mut compared = 0;
    for route in routes.as_array().expect("routes.json is an array") {
        if route.get("phase").is_some() != phase_8 {
            continue;
        }
        let name = route["name"].as_str().expect("route name");
        let path = route["path"].as_str().expect("route path");
        let file = format!("rest/{name}.json");
        let recorded = read_json(&contract_dir().join("fixtures").join(&file));
        assert_eq!(
            recorded["path"], path,
            "{file} was recorded for another path"
        );
        let (status, body) = h.get(path).await;
        let actual = localize(
            &json!({"path": path, "status": status.as_u16(), "body": body}),
            h._dir.path(),
        );
        assert_matches(&file, &recorded, &actual, &mut used, &mut failures);
        compared += 1;
    }
    assert!(compared > 0, "no routes compared");
    assert!(
        failures.is_empty(),
        "Kanbot differs from the recorded Python board:\n{}",
        failures.join("\n")
    );
    let stale = stale_allowances("rest/", &used);
    assert!(
        phase_8 || stale.is_empty(),
        "allow-list entries nothing needs any more:\n{}",
        stale.join("\n")
    );
}

#[tokio::test]
async fn read_routes_match_the_python_board() {
    replay(false).await;
}

/// Stats, plan candidates, project sources and the system routes arrive with phase 8.
#[tokio::test]
#[ignore = "phase 8"]
async fn phase_8_read_routes_match_the_python_board() {
    replay(true).await;
}
