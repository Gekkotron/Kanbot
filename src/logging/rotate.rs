//! Keep the log files small: a `.log` file over the cap is copied to `<name>.1` (replacing
//! the previous one) and emptied in place. Emptying in place, rather than renaming, is what
//! the writers need: launchd, systemd (`append:`) and the detached review jobs keep the file
//! open in append mode, so their next line starts the new file.

use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A log over 5 MiB is rotated: at most about 10 MiB per log with its `.1` copy.
pub const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;
/// How often `kanbot serve` checks the log dir.
pub const CHECK_EVERY: Duration = Duration::from_secs(60);

/// Rotate `path` when it is over `max` bytes; `true` when it was. A missing file is fine.
pub fn rotate_if_over(path: &Path, max: u64) -> io::Result<bool> {
    let len = match fs::metadata(path) {
        Ok(m) => m.len(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    if len <= max {
        return Ok(false);
    }
    let mut old = path.as_os_str().to_owned();
    old.push(".1");
    fs::copy(path, PathBuf::from(old))?;
    OpenOptions::new().write(true).open(path)?.set_len(0)?;
    Ok(true)
}

/// Rotate each `*.log` file of `dir` over `max` bytes; the files rotated. Failures are
/// logged and skipped.
pub fn rotate_dir(dir: &Path, max: u64) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut logs: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "log") && p.is_file())
        .collect();
    logs.sort();
    logs.into_iter()
        .filter(|p| match rotate_if_over(p, max) {
            Ok(done) => done,
            Err(e) => {
                tracing::warn!("logs: cannot rotate {}: {e}", p.display());
                false
            }
        })
        .inspect(|p| tracing::info!("logs: {} was over {max} bytes, rotated", p.display()))
        .collect()
}

/// Check `dir` now and every [`CHECK_EVERY`] until the task is aborted.
pub async fn run(dir: PathBuf) {
    let mut tick = tokio::time::interval(CHECK_EVERY);
    loop {
        tick.tick().await;
        let d = dir.clone();
        let _ = tokio::task::spawn_blocking(move || rotate_dir(&d, MAX_LOG_BYTES)).await;
    }
}
