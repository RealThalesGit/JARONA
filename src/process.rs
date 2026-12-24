//! `--pid`: the memory of a running process (Linux, Android).
//!
//! The process is paused while it is read, and goes on afterwards.  Reading
//! a process that is not a child of this one needs root on Android; on
//! Linux root, or the same user and `kernel.yama.ptrace_scope` 0.

use std::ffi::c_int;
use std::io::{Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;

use crate::bytecode::heap::{self, is_frida_runtime, Image};

extern "C" {
    fn kill(pid: c_int, signal: c_int) -> c_int;
    fn raise(signal: c_int) -> c_int;
    fn signal(signal: c_int, handler: usize) -> usize;
}

// the same on every architecture the gadget exists for
const SIGHUP: c_int = 1;
const SIGINT: c_int = 2;
const SIGTERM: c_int = 15;
const SIGCONT: c_int = 18;
const SIGSTOP: c_int = 19;
const SIG_DFL: usize = 0;

/// A larger range holds no script: it is address space that was reserved.
const MAX_RANGE: u64 = 1 << 30;

/// The state letter of a process (`T`: stopped).
fn state(pid: c_int) -> Option<char> {
    // `pid (name) state ...`
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat.rsplit(')').next()?.trim_start().chars().next()
}

/// A process stopped for as long as this value lives.
pub(crate) struct Stopped(c_int);

impl Stopped {
    pub(crate) fn new(pid: u32) -> Option<Stopped> {
        let pid = c_int::try_from(pid).ok().filter(|&p| p > 0)?;
        // SAFETY: a plain system call on one process
        if unsafe { kill(pid, SIGSTOP) } != 0 {
            return None;
        }
        let stopped = Stopped(pid);
        for _ in 0..4000 {
            match state(pid)? {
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

/// The process to resume if this program is interrupted.
static PAUSED: AtomicI32 = AtomicI32::new(0);

extern "C" fn resume_and_die(sig: c_int) {
    // SAFETY: these functions may be called in a signal handler
    unsafe {
        let pid = PAUSED.load(Ordering::SeqCst);
        if pid > 0 {
            kill(pid, SIGCONT);
        }
        signal(sig, SIG_DFL);
        raise(sig);
    }
}

/// [`Stopped`], also resumed when Ctrl+C or the end of the terminal kills
/// this program.
struct Paused(#[allow(dead_code)] Stopped);

impl Paused {
    fn new(pid: u32) -> Option<Paused> {
        PAUSED.store(c_int::try_from(pid).ok()?, Ordering::SeqCst);
        for sig in [SIGHUP, SIGINT, SIGTERM] {
            // SAFETY: the handler only calls async-signal-safe functions
            unsafe { signal(sig, resume_and_die as extern "C" fn(c_int) as usize) };
        }
        let stopped = Stopped::new(pid).map(Paused);
        if stopped.is_none() {
            PAUSED.store(0, Ordering::SeqCst);
        }
        stopped
    }
}

impl Drop for Paused {
    fn drop(&mut self) {
        // (the process is resumed right after this)
        PAUSED.store(0, Ordering::SeqCst);
    }
}

/// Which writable ranges to read.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ranges {
    /// Memory without a name: Frida's own allocator uses nothing else.
    Unnamed,
    /// Everything but devices and Android's Java heap.
    All,
}

impl Ranges {
    fn include(self, path: &str) -> bool {
        match self {
            Ranges::Unnamed => path.is_empty() || path == "[anon:.bss]",
            Ranges::All => {
                !["[vvar", "[vsyscall", "/dev/"].iter().any(|p| path.starts_with(p)) && !path.contains("dalvik")
            }
        }
    }
}

/// The readable-writable ranges in the text of `/proc/<pid>/maps`: address
/// and size.
fn ranges(maps: &str, which: Ranges) -> Vec<(u64, u64)> {
    let mut out = Vec::new();
    for line in maps.lines() {
        let mut f = line.split_whitespace();
        let (Some(range), Some(prot)) = (f.next(), f.next()) else { continue };
        if !prot.starts_with("rw") || !which.include(f.nth(3).unwrap_or("")) {
            continue;
        }
        let Some((a, b)) = range.split_once('-') else { continue };
        let (Ok(a), Ok(b)) = (u64::from_str_radix(a, 16), u64::from_str_radix(b, 16)) else { continue };
        if b > a && b - a <= MAX_RANGE {
            out.push((a, b - a));
        }
    }
    out
}

fn open_memory(pid: u32) -> Result<std::fs::File, String> {
    std::fs::File::open(format!("/proc/{pid}/mem")).map_err(|e| format!("/proc/{pid}/mem: {e}"))
}

/// Read the writable memory of process `pid` into an image.
pub(crate) fn read_memory(pid: u32, which: Ranges) -> Result<Image, String> {
    let mut mem = open_memory(pid)?;
    let maps = std::fs::read_to_string(format!("/proc/{pid}/maps")).map_err(|e| format!("/proc/{pid}/maps: {e}"))?;
    let ranges = ranges(&maps, which);
    let mut data = Vec::new();
    // (growing by doubling could take twice the memory of a large process)
    let total = ranges.iter().map(|r| r.1).sum::<u64>();
    usize::try_from(total)
        .ok()
        .and_then(|n| data.try_reserve_exact(n).ok())
        .ok_or_else(|| format!("not enough memory to read {} MiB", total >> 20))?;
    let mut map = String::new();
    for (addr, len) in ranges {
        let start = data.len();
        if mem.seek(SeekFrom::Start(addr)).is_err() {
            continue;
        }
        // up to the first page that cannot be read
        let _ = (&mut mem).take(len).read_to_end(&mut data);
        if data.len() > start {
            map.push_str(&format!("0x{start:x} 0x{addr:x} {} rw-\n", data.len() - start));
        }
    }
    if map.is_empty() {
        return Err(format!("process {pid}: no memory could be read"));
    }
    Image::from_dump(data, &map)
}

/// The program name of a process, as it was started (Android: the package).
fn program(pid: u32) -> String {
    let line = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    String::from_utf8_lossy(line.split(|&b| b == 0).next().unwrap_or_default()).into_owned()
}

/// The process `target` stands for: a number, a program or an Android
/// package.
fn find(target: &str) -> Result<u32, String> {
    let own = std::process::id();
    if !target.is_empty() && target.bytes().all(|b| b.is_ascii_digit()) {
        return match target.parse::<u32>() {
            Ok(pid) if pid == own => Err("--pid: that is this program itself".into()),
            Ok(pid) if pid > 0 && std::path::Path::new(&format!("/proc/{pid}")).is_dir() => Ok(pid),
            _ => Err(format!("--pid: no process {target}")),
        };
    }
    let mut found: Vec<u32> = std::fs::read_dir("/proc")
        .map_err(|e| format!("/proc: {e}"))?
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse().ok())
        .filter(|&pid| pid != own)
        .filter(|&pid| {
            let name = program(pid);
            !name.is_empty() && (name == target || name.rsplit('/').next() == Some(target))
        })
        .collect();
    found.sort_unstable();
    match found.as_slice() {
        [pid] => Ok(*pid),
        [] => Err(format!(
            "--pid: no process named {target}: is it running? (without root, Android hides the other apps)"
        )),
        _ => {
            let list: Vec<String> = found.iter().map(u32::to_string).collect();
            Err(format!("--pid: several processes named {target}, choose one: {}", list.join(", ")))
        }
    }
}

/// Read the scripts' memory of the process `target`, which is paused
/// meanwhile.  Only if Frida's memory holds no script, everything is read.
pub fn capture(target: &str) -> Result<Image, String> {
    let pid = find(target)?;
    // before pausing it: this is what fails without the rights
    open_memory(pid)
        .map_err(|e| format!("{e}: reading another process needs root (Android: su -c \"...\"; Linux: sudo)"))?;
    if i32::try_from(pid).ok().and_then(state) == Some('T') {
        // stopped by someone else: leave it so
        return read_scripts(pid);
    }
    let _paused = Paused::new(pid).ok_or_else(|| format!("process {pid} could not be paused"))?;
    read_scripts(pid)
}

fn read_scripts(pid: u32) -> Result<Image, String> {
    if let Ok(mut image) = read_memory(pid, Ranges::Unnamed) {
        if heap::recover(&image).programs.iter().any(|p| !is_frida_runtime(&p.file)) {
            image.note = format!("process {pid}: {} KiB of memory without a name read", image.len() >> 10);
            return Ok(image);
        }
    }
    let mut image = read_memory(pid, Ranges::All)?;
    image.note = format!("process {pid}: {} KiB of memory read", image.len() >> 10);
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Child, Command};

    struct Sleep(Child);
    impl Sleep {
        fn new() -> Sleep {
            let child = Sleep(Command::new("sleep").arg("60").spawn().unwrap());
            // until it runs `sleep`
            while !program(child.0.id()).ends_with("sleep") {
                std::thread::sleep(Duration::from_millis(1));
            }
            child
        }
        fn state(&self) -> char {
            state(self.0.id() as c_int).unwrap()
        }
    }
    impl Drop for Sleep {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    const MAPS: &str = "\
1000-3000 rw-p 00000000 00:00 0 \n\
3000-4000 r--p 00000000 00:00 0 \n\
4000-5000 rw-p 00000000 00:00 0                          [anon:.bss]\n\
5000-6000 rw-p 00000000 00:00 0                          [anon:scudo:primary]\n\
6000-7000 rw-p 00000000 00:00 0                          [anon:dalvik-main space (region space)]\n\
7000-8000 rw-s 00000000 00:05 9                          /dev/kgsl-3d0\n\
8000-9000 rwxp 00001000 08:02 7                          /data/app/lib with space.so\n\
100000000-200000000 rw-p 00000000 00:00 0 \n\
nonsense\n";

    #[test]
    fn selects_the_ranges_that_may_hold_scripts() {
        assert_eq!(ranges(MAPS, Ranges::Unnamed), [(0x1000, 0x2000), (0x4000, 0x1000)]);
        let all = [(0x1000, 0x2000), (0x4000, 0x1000), (0x5000, 0x1000), (0x8000, 0x1000)];
        assert_eq!(ranges(MAPS, Ranges::All), all);
    }

    #[test]
    fn finds_processes() {
        let child = Sleep::new();
        let pid = child.0.id();
        assert_eq!(find(&pid.to_string()), Ok(pid));
        assert!(find(&std::process::id().to_string()).is_err());
        assert!(find("0").is_err());
        assert!(find("99999999999").is_err());
        assert!(find("").is_err());
        assert!(find("no.such.package").unwrap_err().contains("no process named"));
        let _other = Sleep::new();
        assert!(find("sleep").unwrap_err().contains(&pid.to_string()));
    }

    #[test]
    fn a_process_runs_again_after_it_was_read() {
        let child = Sleep::new();
        let pid = child.0.id();
        let image = capture(&pid.to_string()).unwrap();
        assert!(image.len() > 0);
        // (it may be busy for a moment: only a process left stopped stays so)
        let runs = (0..250).any(|_| {
            std::thread::sleep(Duration::from_millis(20));
            child.state() == 'S'
        });
        assert!(runs, "state {}", child.state());
        // one that was stopped before stays so
        let stopped = Stopped::new(pid).unwrap();
        capture(&pid.to_string()).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(child.state(), 'T');
        drop(stopped);
    }
}
