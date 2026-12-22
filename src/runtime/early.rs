//! Reading the memory of the host while the script starts.
//!
//! QuickJS frees the top-level code of a script once it has run, long
//! before `--wait` ends.  From the moment the gadget opens the script's
//! file, the host is stopped every millisecond or less, and the memory images
//! that hold a live top level are kept.

use std::ffi::{c_char, c_int, c_void, CString};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::{Duration, Instant};

use super::read_process;
use crate::bytecode::heap::{self, Image, TopLevels};

extern "C" {
    fn kill(pid: c_int, signal: c_int) -> c_int;
    fn inotify_init1(flags: c_int) -> c_int;
    fn inotify_add_watch(fd: c_int, path: *const c_char, mask: u32) -> c_int;
    fn read(fd: c_int, buf: *mut c_void, n: usize) -> isize;
}

// the same on every architecture the gadget exists for
const SIGCONT: c_int = 18;
const SIGSTOP: c_int = 19;
const IN_NONBLOCK: c_int = 0o4000;
const IN_CLOEXEC: c_int = 0o2000000;
const IN_OPEN: u32 = 0x20;

/// A small script is loaded, run and freed in less than a millisecond.
const SHORTEST: Duration = Duration::from_micros(100);
const STARTING: Duration = Duration::from_millis(1);
/// The gadget normally loads the script this soon after opening it.
const LOADING: Duration = Duration::from_millis(100);
const LONGEST: Duration = Duration::from_millis(50);
/// Images kept: a loader may evaluate one script after the other.
const MAX_KEPT: usize = 8;
/// How much longer than `--wait` the pauses may make the run.
const MAX_EXTRA: Duration = Duration::from_secs(15);

/// Tells when a file is opened.
pub(super) struct Watch(OwnedFd);

impl Watch {
    pub(super) fn new(file: &Path) -> Option<Watch> {
        let path = CString::new(file.as_os_str().as_bytes()).ok()?;
        // SAFETY: plain system calls; the descriptor is owned from here on
        unsafe {
            let fd = inotify_init1(IN_NONBLOCK | IN_CLOEXEC);
            if fd < 0 {
                return None;
            }
            let fd = OwnedFd::from_raw_fd(fd);
            (inotify_add_watch(fd.as_raw_fd(), path.as_ptr(), IN_OPEN) >= 0).then_some(Watch(fd))
        }
    }

    fn opened(&self) -> bool {
        let mut buf = [0u64; 64];
        // SAFETY: a buffer of that size; the descriptor does not block
        unsafe { read(self.0.as_raw_fd(), buf.as_mut_ptr().cast(), std::mem::size_of_val(&buf)) > 0 }
    }
}

/// A process stopped for as long as this value lives.
struct Stopped(c_int);

impl Stopped {
    fn new(pid: u32) -> Option<Stopped> {
        let pid = c_int::try_from(pid).ok()?;
        // SAFETY: `pid` is a child that was not waited for
        if unsafe { kill(pid, SIGSTOP) } != 0 {
            return None;
        }
        let stopped = Stopped(pid);
        for _ in 0..200 {
            // `pid (name) state ...`
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
            match stat.rsplit(')').next()?.trim_start().chars().next()? {
                'T' => return Some(stopped),
                'Z' | 'X' => return None,
                _ => std::thread::sleep(Duration::from_micros(50)),
            }
        }
        None
    }
}

impl Drop for Stopped {
    fn drop(&mut self) {
        // SAFETY: as above
        unsafe { kill(self.0, SIGCONT) };
    }
}

/// Let `pid` run for `wait`; return the images worth keeping.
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
            let Ok(image) = read_process(pid) else { break };
            let now = heap::top_levels(&image);
            // often while something happens, seldom when nothing does
            slice = if !now.started && ran - opened > LOADING {
                STARTING
            } else if now.functions == 0 || now != before {
                SHORTEST
            } else {
                (slice * 5 / 4).min(LONGEST)
            };
            before = now.clone();
            // (an image not kept is freed here: that takes longer than a slice)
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

/// Add an image if it shows a new top level, or more of one that was still
/// being loaded.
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
