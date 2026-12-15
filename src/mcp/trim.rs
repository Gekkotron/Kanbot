//! Giving back code pages the idle `kanbot mcp` no longer needs.
//!
//! A process counts every page of its binary and of libc that it has mapped as resident,
//! and the kernel maps them in 64 KB windows around each fault ("fault-around"). Start-up
//! (argument parsing, runtime set-up, the handshake) therefore leaves a few MB of code
//! mapped that is never run again. `madvise(MADV_DONTNEED)` on a read-only executable
//! mapping only unmaps those pages: they stay in the page cache and fault back in when a
//! later request needs them. Only executable file mappings are touched, never data, so
//! no relocated or written page can be lost.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// How long the server must be quiet before the code pages are released.
const QUIET: Duration = Duration::from_millis(250);

/// Counts requests, so [`idle_trim`] knows when the server went quiet.
#[derive(Debug, Default)]
pub struct Activity(AtomicU64);

impl Activity {
    /// A request is being served.
    pub fn touch(&self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }

    fn seen(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

/// Release the code pages once, then again each time a burst of requests ends: wake up
/// every [`QUIET`], and trim only if something was served since the last trim.
pub async fn idle_trim(activity: std::sync::Arc<Activity>) {
    let mut trimmed_at = u64::MAX;
    loop {
        tokio::time::sleep(QUIET).await;
        let now = activity.seen();
        if now != trimmed_at {
            release_code_pages();
            trimmed_at = now;
        }
    }
}

/// `(start, end)` of every executable, file-backed, private mapping in a
/// `/proc/<pid>/maps` listing. Anonymous mappings and `[vdso]`-style ones are left out.
#[cfg(any(target_os = "linux", test))]
fn code_ranges(maps: &str) -> Vec<(usize, usize)> {
    maps.lines()
        .filter_map(|line| {
            let mut f = line.split_whitespace();
            let range = f.next()?;
            let perms = f.next()?;
            let path = f.nth(3)?;
            if perms != "r-xp" || !path.starts_with('/') {
                return None;
            }
            let (a, b) = range.split_once('-')?;
            Some((
                usize::from_str_radix(a, 16).ok()?,
                usize::from_str_radix(b, 16).ok()?,
            ))
        })
        .collect()
}

/// Unmap the resident pages of the executable file mappings (Linux; elsewhere nothing).
pub fn release_code_pages() {
    #[cfg(target_os = "linux")]
    if let Ok(maps) = std::fs::read_to_string("/proc/self/maps") {
        for (start, end) in code_ranges(&maps) {
            // Safety: a read-only executable file mapping holds no data the process wrote;
            // its pages are read again from the file when next run. The call has no
            // effect on anything else.
            unsafe {
                libc::madvise(start as *mut libc::c_void, end - start, libc::MADV_DONTNEED);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAPS: &str = "\
55d0c8a00000-55d0c8a28000 r--p 00000000 08:01 1234 /usr/local/bin/kanbot
55d0c8a28000-55d0c9000000 r-xp 00028000 08:01 1234 /usr/local/bin/kanbot
55d0c9000000-55d0c9200000 rw-p 00600000 08:01 1234 /usr/local/bin/kanbot
55d0c9a00000-55d0c9a21000 rw-p 00000000 00:00 0 [heap]
7f0000000000-7f0000100000 r-xp 00000000 08:01 99 /usr/lib/x86_64-linux-gnu/libc.so.6
7f0000200000-7f0000300000 r-xp 00000000 00:00 0
7ffd5c5f0000-7ffd5c5f2000 r-xp 00000000 00:00 0 [vdso]
";

    #[test]
    fn only_executable_file_mappings_are_listed() {
        assert_eq!(
            code_ranges(MAPS),
            vec![
                (0x55d0c8a28000, 0x55d0c9000000),
                (0x7f0000000000, 0x7f0000100000)
            ]
        );
    }

    #[test]
    fn a_malformed_listing_gives_nothing() {
        assert!(code_ranges("garbage\n\nr-xp\n").is_empty());
    }

    #[test]
    fn releasing_pages_does_not_break_the_process() {
        release_code_pages();
        // Code runs again after its pages were dropped.
        assert_eq!(code_ranges(MAPS).len(), 2);
    }

    #[test]
    fn activity_counts_touches() {
        let a = Activity::default();
        a.touch();
        a.touch();
        assert_eq!(a.seen(), 2);
    }
}
