//! Contract tests: Kanbot answers the same questions as the Python board, on the same
//! fixture database, field by field. The recorded answers live in
//! `tests/contract/fixtures/`; `scripts/record_contract.py` re-records them.
//!
//! Known intentional differences are listed in [`ALLOW`]. One more is not a field
//! difference and is kept out of the recorded calls: a tool called with an unknown or
//! mistyped argument fails in the Python board as a pydantic `isError` result, and in
//! Kanbot as a `{"ok":false,"error":...}` envelope with the same text.

mod allow;
mod coverage;
mod diff;
mod mcp;
mod rest;
mod routes;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::store::Store;
use diff::Ctx;

pub(crate) use allow::ALLOW;

pub(crate) fn contract_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/contract")
}

pub(crate) fn read_json(path: &Path) -> Value {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

pub(crate) fn seed_sql() -> String {
    fs::read_to_string(contract_dir().join("seed.sql")).expect("tests/contract/seed.sql")
}

/// Load the fixture board's seed into a freshly created store.
pub(crate) fn seed(store: &Store) {
    let sql = seed_sql();
    store
        .write(|tx| {
            tx.execute_batch(&sql)?;
            Ok(())
        })
        .expect("seed the fixture board");
}

pub(crate) fn ctx() -> Ctx {
    Ctx::new(&seed_sql())
}

/// Fail with every mismatch not on the allow list; the allow list must be fully used by
/// the fixtures in `names` (those it names).
pub(crate) fn assert_matches(
    fixture: &str,
    expected: &Value,
    actual: &Value,
    used: &mut BTreeSet<usize>,
    failures: &mut Vec<String>,
) {
    let found = diff::diff(&ctx(), expected, actual);
    for line in diff::unexpected(fixture, found, ALLOW, used) {
        failures.push(format!("{fixture} {line}"));
    }
}

/// Entries of [`ALLOW`] for `prefix` fixtures that nothing used.
pub(crate) fn stale_allowances(prefix: &str, used: &BTreeSet<usize>) -> Vec<String> {
    ALLOW
        .iter()
        .enumerate()
        .filter(|(i, a)| a.fixture.starts_with(prefix) && !used.contains(i))
        .map(|(_, a)| format!("{} {} ({})", a.fixture, a.path, a.reason))
        .collect()
}

/// Replace the temp dir of the board under test by the placeholders of the recording.
pub(crate) fn localize(actual: &Value, tmp: &Path) -> Value {
    let tmp = tmp.to_string_lossy();
    let text = actual
        .to_string()
        .replace(
            &format!("{tmp}/attachments"),
            "/srv/example/scratch/data/attachments",
        )
        .replace(
            &format!("{tmp}/tasks.db"),
            "/srv/example/scratch/fixture.db",
        );
    serde_json::from_str(&text).expect("still JSON")
}
