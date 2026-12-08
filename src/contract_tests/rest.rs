//! Read routes: every recorded GET is replayed on the fixture board.

use std::collections::BTreeSet;

use serde_json::json;

use super::{assert_matches, contract_dir, localize, read_json, seed, stale_allowances};
use crate::api::testutil::Harness;

#[tokio::test]
async fn read_routes_match_the_python_board() {
    let routes = read_json(&contract_dir().join("routes.json"));
    let (h, _fake) = Harness::new().with_autopilot(|_| {});
    seed(&h.state.store);
    let mut used = BTreeSet::new();
    let mut failures = Vec::new();
    let mut compared = 0;
    for route in routes.as_array().expect("routes.json is an array") {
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
        stale.is_empty(),
        "allow-list entries nothing needs any more:\n{}",
        stale.join("\n")
    );
}
