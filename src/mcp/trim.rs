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
#[cfg(any(target_os = "linux", test))]
use std::time::Duration;

use tokio::sync::Notify;

/// How long the server must be quiet before the code pages are released.
#[cfg(any(target_os = "linux", test))]
const QUIET: Duration = Duration::from_millis(250);

/// Counts requests, so `idle_trim` knows when the server went quiet, and wakes it up
/// when a request arrives. (No link: `idle_trim` exists only on Linux and in tests.)
#[derive(Debug, Default)]
pub struct Activity {
    served: AtomicU64,
    woken: Notify,
}

impl Activity {
    /// A request is being served.
    pub fn touch(&self) {
        self.served.fetch_add(1, Ordering::Relaxed);
        self.woken.notify_one();
    }

    #[cfg(any(target_os = "linux", test))]
    fn seen(&self) -> u64 {
        self.served.load(Ordering::Relaxed)
    }
}

/// Release the code pages once start-up is over, then again after each burst of
/// requests, once the server has been quiet for [`QUIET`]. Linux only: elsewhere there
/// is nothing to release.
#[cfg(any(target_os = "linux", test))]
pub async fn idle_trim(activity: std::sync::Arc<Activity>) {
    trim_when_quiet(&activity, QUIET, release_code_pages).await;
}

/// Call `release` each time `activity` has seen no new request for a whole `quiet`
/// window after some activity (start-up counts as activity). Between bursts it waits
/// for the next request without a timer, so an idle server is not woken up at all.
#[cfg(any(target_os = "linux", test))]
async fn trim_when_quiet(activity: &Activity, quiet: Duration, mut release: impl FnMut()) {
    let mut seen = activity.seen();
    loop {
        // Wait until a whole window passes with no new request.
        loop {
            tokio::time::sleep(quiet).await;
            let now = activity.seen();
            if now == seen {
                break;
            }
            seen = now;
        }
        release();
        // Sleep until the next request. A wake-up stored by a request that came before
        // this trim finds the count unchanged and waits again.
        while activity.seen() == seen {
            activity.woken.notified().await;
        }
        seen = activity.seen();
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

    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;

    const MS: fn(u64) -> Duration = Duration::from_millis;

    /// A trimmer on `activity` with a 250 ms window, and how many times it released.
    fn trimmer(activity: &Arc<Activity>) -> Arc<AtomicUsize> {
        let released = Arc::new(AtomicUsize::new(0));
        let (a, r) = (Arc::clone(activity), Arc::clone(&released));
        tokio::spawn(async move {
            trim_when_quiet(&a, MS(250), || {
                r.fetch_add(1, Ordering::SeqCst);
            })
            .await
        });
        released
    }

    #[tokio::test(start_paused = true)]
    async fn a_busy_server_is_not_trimmed_until_it_goes_quiet() {
        let activity = Arc::new(Activity::default());
        let released = trimmer(&activity);
        // A request every 100 ms for a second: no 250 ms window is ever quiet.
        for _ in 0..10 {
            activity.touch();
            tokio::time::sleep(MS(100)).await;
        }
        assert_eq!(released.load(Ordering::SeqCst), 0);
        // The burst is over: one trim once a whole window passed without a request.
        tokio::time::sleep(MS(300)).await;
        assert_eq!(released.load(Ordering::SeqCst), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn an_idle_server_is_trimmed_once_per_burst() {
        let activity = Arc::new(Activity::default());
        let released = trimmer(&activity);
        // Start-up is trimmed once, then a long idle spell trims nothing more.
        tokio::time::sleep(MS(1000)).await;
        assert_eq!(released.load(Ordering::SeqCst), 1);
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(released.load(Ordering::SeqCst), 1);
        // One request: one more trim after it, and none after that.
        activity.touch();
        tokio::time::sleep(MS(300)).await;
        assert_eq!(released.load(Ordering::SeqCst), 2);
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(released.load(Ordering::SeqCst), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_request_wakes_the_idle_trimmer() {
        let activity = Arc::new(Activity::default());
        let released = trimmer(&activity);
        tokio::time::sleep(MS(300)).await;
        assert_eq!(released.load(Ordering::SeqCst), 1);
        // A burst that ends with a request during the next window.
        activity.touch();
        tokio::time::sleep(MS(200)).await;
        activity.touch();
        tokio::time::sleep(MS(200)).await;
        assert_eq!(released.load(Ordering::SeqCst), 1);
        tokio::time::sleep(MS(400)).await;
        assert_eq!(released.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn activity_counts_touches() {
        let a = Activity::default();
        a.touch();
        a.touch();
        assert_eq!(a.seen(), 2);
    }
}
