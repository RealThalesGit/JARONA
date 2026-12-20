//! `--runtime`: run a script in a real Frida runtime and read back what it
//! leaves in memory.
//!
//! The script is loaded by the Frida gadget of the release it was compiled
//! for (downloaded once from github.com/frida and cached), inside a
//! throw-away host process in its own user and network namespace: no root,
//! and no network unless asked for (loaders download and `eval` their
//! payload).  After a while the process memory is read through
//! `/proc/<pid>/mem` and handed to [`crate::bytecode::heap`].
//!
//! Linux only (the gadget is injected with `LD_PRELOAD`).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::bytecode::heap::Image;
use crate::bytecode::value::Flavor;

/// Gadget releases by the QuickJS release a script was compiled for.
pub const GADGET_2023: &str = "16.1.11";
pub const GADGET_2024: &str = "16.7.19";
/// Frida 17.24 and later: QuickJS 2025 (byte code version 5), which the
/// decompiler does not read yet.
pub const GADGET_2025: &str = "17.32.1";

pub struct Options {
    /// How long the script runs before its memory is read.
    pub wait: Duration,
    /// Let the script use the network.
    pub allow_network: bool,
    /// A Frida release to download, or the path of a gadget library.
    pub gadget: Option<String>,
}

pub struct Run {
    pub image: Image,
    /// What the script printed.
    pub console: String,
    /// The gadget used (release or file).
    pub gadget: String,
}

/// Is `release` a Frida release built on QuickJS 2025 (17.24 and later)?
pub fn is_2025(release: &str) -> bool {
    let mut n = release.split('.').map(|x| x.parse::<u32>().unwrap_or(0));
    let (a, b) = (n.next().unwrap_or(0), n.next().unwrap_or(0));
    a > 17 || (a == 17 && b >= 24)
}

/// The gadget release that loads byte code of `flavor`.
pub fn release_for(flavor: Flavor) -> &'static str {
    if flavor.is_old() {
        GADGET_2023
    } else {
        GADGET_2024
    }
}

fn gadget_arch() -> Result<&'static str, String> {
    Ok(match std::env::consts::ARCH {
        "x86_64" => "linux-x86_64",
        "x86" => "linux-x86",
        "aarch64" => "linux-arm64",
        "arm" => "linux-armhf",
        other => return Err(format!("--runtime: no Frida gadget for {other}")),
    })
}

fn cache_dir() -> PathBuf {
    if let Some(x) = std::env::var_os("XDG_CACHE_HOME").filter(|x| !x.is_empty()) {
        return PathBuf::from(x).join("jarona");
    }
    std::env::var_os("HOME").map_or_else(std::env::temp_dir, PathBuf::from).join(".cache/jarona")
}

fn tool_ok(name: &str, args: &[&str]) -> bool {
    Command::new(name).args(args).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

/// The gadget library of `release` for this machine, downloaded once.
fn fetch_gadget(release: &str) -> Result<PathBuf, String> {
    if !release.chars().all(|c| c.is_ascii_digit() || c == '.') || release.is_empty() {
        return Err(format!("--gadget {release}: not a Frida release number or an existing file"));
    }
    let arch = gadget_arch()?;
    let dir = cache_dir();
    let so = dir.join(format!("frida-gadget-{release}-{arch}.so"));
    if so.is_file() {
        return Ok(so);
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let url = format!("https://github.com/frida/frida/releases/download/{release}/frida-gadget-{release}-{arch}.so.xz");
    eprintln!("info: downloading {url}");
    let xz = dir.join(format!("frida-gadget-{release}-{arch}.so.xz.part"));
    let got = if tool_ok("curl", &["--version"]) {
        Command::new("curl").args(["-fsSL", "-o"]).arg(&xz).arg(&url).status()
    } else {
        Command::new("wget").args(["-q", "-O"]).arg(&xz).arg(&url).status()
    };
    if !got.is_ok_and(|s| s.success()) {
        let _ = std::fs::remove_file(&xz);
        return Err(format!("could not download {url} (needs curl or wget)"));
    }
    let out = Command::new("xz").arg("-dc").arg(&xz).output().map_err(|e| format!("xz: {e}"))?;
    let _ = std::fs::remove_file(&xz);
    if !out.status.success() || out.stdout.is_empty() {
        return Err(format!("could not unpack {url} (needs xz)"));
    }
    let part = so.with_extension("so.part");
    std::fs::write(&part, &out.stdout).map_err(|e| format!("{}: {e}", part.display()))?;
    std::fs::rename(&part, &so).map_err(|e| format!("{}: {e}", so.display()))?;
    Ok(so)
}

/// A temporary directory, removed when dropped.
struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Read every readable-writable range of process `pid` (a child of ours)
/// into a memory image.
fn read_process(pid: u32) -> Result<Image, String> {
    use std::io::{Read, Seek, SeekFrom};
    let maps = std::fs::read_to_string(format!("/proc/{pid}/maps")).map_err(|e| format!("/proc/{pid}/maps: {e}"))?;
    let mut mem = std::fs::File::open(format!("/proc/{pid}/mem")).map_err(|e| format!("/proc/{pid}/mem: {e}"))?;
    let mut data = Vec::new();
    let mut map = String::new();
    for line in maps.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 2 || !f[1].starts_with("rw") {
            continue;
        }
        let path = f.get(5).copied().unwrap_or("");
        if path.starts_with("[vvar") || path.starts_with("[vsyscall") || path.starts_with("/dev/") {
            continue;
        }
        let Some((a, b)) = f[0].split_once('-') else { continue };
        let (Ok(a), Ok(b)) = (u64::from_str_radix(a, 16), u64::from_str_radix(b, 16)) else { continue };
        let len = (b - a) as usize;
        if len > 1 << 30 {
            continue;
        }
        let start = data.len();
        data.resize(start + len, 0);
        if mem.seek(SeekFrom::Start(a)).is_err() || mem.read_exact(&mut data[start..]).is_err() {
            data.truncate(start);
            continue;
        }
        map.push_str(&format!("0x{start:x} 0x{a:x} {len} rw- {path}\n"));
    }
    Image::from_dump(data, &map)
}

/// Run `script` (Frida byte code or source) and read back the process.
/// `flavor` is the script's atom set, when it is byte code.
pub fn run(script: &Path, flavor: Option<Flavor>, opts: &Options) -> Result<Run, String> {
    if !cfg!(target_os = "linux") {
        return Err("--runtime runs the script in a Frida gadget under Linux only".into());
    }
    let (so, gadget) = match &opts.gadget {
        Some(g) if Path::new(g).is_file() => (PathBuf::from(g), g.clone()),
        Some(release) => (fetch_gadget(release)?, release.clone()),
        None => {
            let release = flavor.map_or(GADGET_2024, release_for);
            (fetch_gadget(release)?, release.to_string())
        }
    };
    let sandbox = !opts.allow_network;
    if sandbox && !tool_ok("unshare", &["-rn", "true"]) {
        return Err("cannot isolate the script from the network (`unshare -rn` failed: user namespaces \
                    disabled?): pass --allow-network to run it anyway"
            .into());
    }

    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let tmp = TempDir(std::env::temp_dir().join(format!("jarona-runtime-{}-{stamp}", std::process::id())));
    std::fs::create_dir_all(&tmp.0).map_err(|e| format!("{}: {e}", tmp.0.display()))?;
    let lib = tmp.0.join("gadget.so");
    if std::fs::hard_link(&so, &lib).is_err() {
        std::fs::copy(&so, &lib).map_err(|e| format!("{}: {e}", lib.display()))?;
    }
    let agent = tmp.0.join("agent.js");
    std::fs::copy(script, &agent).map_err(|e| format!("{}: {e}", script.display()))?;
    let config = serde_json::json!({
        "interaction": { "type": "script", "path": agent, "on_change": "ignore" }
    });
    std::fs::write(tmp.0.join("gadget.config"), config.to_string()).map_err(|e| e.to_string())?;
    let console_path = tmp.0.join("console.txt");
    let console = std::fs::File::create(&console_path).map_err(|e| e.to_string())?;

    // the gadget goes into the last program only: `unshare` cannot make a
    // namespace once the gadget has started its threads
    let mut cmd = Command::new(if sandbox { "unshare" } else { "env" });
    if sandbox {
        cmd.args(["-rn", "env"]);
    }
    // GLib converts console output to the charset it finds here
    cmd.args(["LANG=C.UTF-8", "LC_ALL=C.UTF-8", "CHARSET=UTF-8"]);
    cmd.arg(format!("LD_PRELOAD={}", lib.display())).args(["sleep", "1000000"]);
    cmd.stdin(Stdio::null()).stdout(console.try_clone().map_err(|e| e.to_string())?).stderr(console);
    let mut child = cmd.spawn().map_err(|e| format!("cannot start the runtime: {e}"))?;

    std::thread::sleep(opts.wait);
    let result = match child.try_wait() {
        Ok(Some(status)) => Err(format!("the runtime ended early ({status})")),
        _ => read_process(child.id()),
    };
    let _ = child.kill();
    let _ = child.wait();
    let console = std::fs::read_to_string(&console_path).unwrap_or_default();
    match result {
        Ok(image) => Ok(Run { image, console, gadget }),
        Err(e) if console.trim().is_empty() => Err(e),
        Err(e) => Err(format!("{e}; output:\n{}", console.trim_end())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_release_of_the_byte_code() {
        assert_eq!(release_for(Flavor::OldFrida), GADGET_2023);
        assert_eq!(release_for(Flavor::Frida), GADGET_2024);
        for (release, new) in [("16.7.19", false), ("17.23.0", false), ("17.24.0", true), ("18.0.0", true)] {
            assert_eq!(is_2025(release), new, "{release}");
        }
        assert!(fetch_gadget("../../x").is_err());
    }
}
