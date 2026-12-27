// !Reading the memory of the host while the script starts.
// !Before end reads, so kinda fix it or batch

use std::ffi::{c_char, c_int, c_void, CString};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::bytecode::heap::{self, Image, TopLevels};
use crate::process::{read_memory, Ranges, Stopped};

extern "C" {
    fn inotify_init1(flags: c_int) -> c_int;
    fn inotify_add_watch(fd: c_int, path: *const c_char, mask: u32) -> c_int;
    fn read(fd: c_int, buf: *mut c_void, n: usize) -> isize;
}

const IN_NONBLOCK: c_int = 0o4000;
const IN_CLOEXEC: c_int = 0o2000000;
const IN_OPEN: u32 = 0x20;

const SHORTEST: Duration = Duration::from_micros(100);
const STARTING: Duration = Duration::from_millis(1);
const LOADING: Duration = Duration::from_millis(100);
const LONGEST: Duration = Duration::from_millis(50);
const MAX_KEPT: usize = 8;
const MAX_EXTRA: Duration = Duration::from_secs(15);

/**
 * Watches a file for open events via inotify.
 *
 * @property {OwnedFd} 0 - The inotify file descriptor, owned and closed on drop.
 */
pub(super) struct Watch(OwnedFd);

impl Watch {
    /**
     * Creates a watch on `file` for open events.
     *
     * @param {Path} file - Path to the file to watch.
     * @returns {Watch | null} A watch, or `null` if inotify could not be set up.
     */
    pub(super) fn new(file: &Path) -> Option<Watch> {
        let path = CString::new(file.as_os_str().as_bytes()).ok()?;
        unsafe {
            let fd = inotify_init1(IN_NONBLOCK | IN_CLOEXEC);
            if fd < 0 {
                return None;
            }
            let fd = OwnedFd::from_raw_fd(fd);
            (inotify_add_watch(fd.as_raw_fd(), path.as_ptr(), IN_OPEN) >= 0).then_some(Watch(fd))
        }
    }

    /**
     * Reports whether an open event has arrived since the last check.
     *
     * @returns {boolean} `true` if the watched file was opened.
     */
    fn opened(&self) -> bool {
        let mut buf = [0u64; 64];
        unsafe { read(self.0.as_raw_fd(), buf.as_mut_ptr().cast(), std::mem::size_of_val(&buf)) > 0 }
    }
}

/**
 * Lets `pid` run for `wait`, sampling its memory to capture live top-level
 * code before QuickJS frees it.
 *
 * @param {u32} pid - Target process id.
 * @param {Watch | null} script - Watch that signals when the script file is opened.
 * @param {Duration} wait - How long to let the process run.
 * @returns {Image[]} Memory images worth keeping.
 */
pub(super) fn run(pid: u32, script: Option<&Watch>, wait: Duration) -> Vec<Image> {
    let start = Instant::now();
    let mut kept: Vec<(TopLevels, Image)> = Vec::new();
    if let Some(script) = script {
        while start.elapsed() < wait && !script.opened() {
            std::thread::sleep(STARTING);
        }
        let mut ran = start.elapsed();
        let mut slice = SHORTEST;
        let opened = ran;
        let mut before = TopLevels::default();
        while ran < wait && start.elapsed() < wait + MAX_EXTRA {
            let Some(stopped) = Stopped::new(pid) else { break };
            let Ok(image) = read_memory(pid, Ranges::All) else { break };
            let now = heap::top_levels(&image);
            slice = if !now.started && ran - opened > LOADING {
                STARTING
            } else if now.functions == 0 || now != before {
                SHORTEST
            } else {
                (slice * 5 / 4).min(LONGEST)
            };
            before = now.clone();
            keep(&mut kept, now, image);
            let t = Instant::now();
            drop(stopped);
            std::thread::sleep(slice);
            ran += t.elapsed();
        }
        std::thread::sleep(wait.saturating_sub(ran));
    } else {
        std::thread::sleep(wait);
    }
    kept.into_iter().map(|(_, image)| image).collect()
}

/**
 * Adds an image if it shows a new top level, or replaces a kept image when it
 * shows more of a top level that was still being loaded.
 *
 * @template T
 * @param {Array<[TopLevels, T]>} kept - Accumulated images and their metadata.
 * @param {TopLevels} now - Metadata of the candidate image.
 * @param {T} image - The candidate image.
 */
fn keep<T>(kept: &mut Vec<(TopLevels, T)>, now: TopLevels, image: T) {
    if now.live.is_empty() {
        return;
    }
    if let Some(old) = kept.iter_mut().find(|(old, _)| old.live.is_subset(&now.live)) {
        if now.live.len() > old.0.live.len() || now.functions > old.0.functions {
            *old = (now, image);
        }
    } else if kept.len() < MAX_KEPT && !kept.iter().any(|(old, _)| now.live.is_subset(&old.live)) {
        kept.push((now, image));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_fullest_image_of_each_top_level() {
        let seen =
            |functions, live: &[u64]| TopLevels { started: true, functions, live: live.iter().copied().collect() };
        let mut kept = Vec::new();
        for (n, s) in [
            seen(5, &[]),
            seen(1, &[1]),
            seen(9, &[1]),
            seen(7, &[1]),
            seen(7, &[]),
            seen(12, &[2]),
            seen(13, &[2, 3]),
            seen(20, &[3]),
        ]
        .into_iter()
        .enumerate()
        {
            keep(&mut kept, s, n);
        }
        assert_eq!(kept.iter().map(|k| k.1).collect::<Vec<_>>(), [2, 6]);
    }

    #[test]
    fn notices_that_a_file_is_opened() {
        let file = std::env::temp_dir().join(format!("jarona-watch-{}", std::process::id()));
        std::fs::write(&file, "x").unwrap();
        let watch = Watch::new(&file).unwrap();
        assert!(!watch.opened());
        std::fs::read(&file).unwrap();
        assert!(watch.opened());
        std::fs::remove_file(&file).unwrap();
    }
}
