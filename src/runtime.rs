//! `--runtime`: run a script in a real Frida runtime and read back what it
//! leaves in memory.
//!
//! The script is loaded by the Frida gadget of the release it was compiled
//! for (downloaded once from github.com/frida and cached), inside a
//! throw-away host process, with no network unless asked for (loaders
//! download and `eval` their payload).  After a while the memory of the
//! process is read back and handed to [`crate::bytecode::heap`].  No root
//! or administrator rights are needed:
//!
//! * Linux: `LD_PRELOAD` into `sleep`, in a user and network namespace of
//!   its own (`unshare -rn`); memory from `/proc/<pid>/mem`.
//! * Android (Termux): the same with Frida's Android gadget; apps cannot
//!   make namespaces there, so the network cannot be cut off.
//! * Windows: this program itself hosts the gadget (`LoadLibraryW`),
//!   inside an AppContainer without network capabilities; memory through
//!   `ReadProcessMemory`.  See [`win`].

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

#[cfg(any(target_os = "linux", target_os = "android"))]
mod early;
#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::host;

use crate::bytecode::heap::Image;
use crate::bytecode::opcodes::Era;
use crate::bytecode::value::Flavor;

/// Gadget releases by the QuickJS release a script was compiled for.
pub const GADGET_2023: &str = "16.1.11";
pub const GADGET_2024: &str = "16.7.19";

pub struct Options {
    /// How long the script runs before its memory is read.
    pub wait: Duration,
    /// Let the script use the network.
    pub allow_network: bool,
    /// A Frida release to download, or the path of a gadget library.
    pub gadget: Option<String>,
    pub host: Option<PathBuf>,
    /// The name under which a modified gadget looks for its configuration.
    pub config_name: Option<String>,
}

pub struct Run {
    /// The memory read after `wait`, preceded by those read while a top
    /// level was alive.
    pub images: Vec<Image>,
    /// What the script printed.
    pub console: String,
    /// The gadget used (release or file).
    pub gadget: String,
}

/// The gadget release that can load this byte code directly from a file.
pub fn release_for(flavor: Flavor) -> Option<&'static str> {
    match flavor.era() {
        Era::Q2023 => Some(GADGET_2023),
        Era::Q2024 => Some(GADGET_2024),
        Era::Q2019 | Era::Q2020_04 | Era::Q2020_09 | Era::Q2025_04 | Era::Q2025_09 | Era::Q2026 => None,
    }
}

/// The name of the gadget of `release` for this system (without `.xz`) and
/// for programs of architecture `arch`.
fn gadget_asset(release: &str, arch: &str) -> Result<String, String> {
    let (os, arch, ext) = if cfg!(windows) {
        let a = match arch {
            "x86_64" => "x86_64",
            "x86" => "x86",
            "aarch64" => "arm64",
            _ => "",
        };
        ("windows", a, "dll")
    } else if cfg!(target_os = "android") {
        let a = match arch {
            "x86_64" => "x86_64",
            "x86" => "x86",
            "aarch64" => "arm64",
            "arm" => "arm",
            _ => "",
        };
        ("android", a, "so")
    } else if cfg!(target_os = "linux") {
        let a = match arch {
            "x86_64" => "x86_64",
            "x86" => "x86",
            "aarch64" => "arm64",
            "arm" => "armhf",
            _ => "",
        };
        ("linux", a, "so")
    } else {
        ("", "", "")
    };
    if os.is_empty() || arch.is_empty() {
        return Err(format!(
            "--runtime: no Frida gadget for {} on {arch} (Linux, Android and Windows are supported)",
            std::env::consts::OS
        ));
    }
    Ok(format!("frida-gadget-{release}-{os}-{arch}.{ext}"))
}

fn cache_dir() -> PathBuf {
    if cfg!(windows) {
        if let Some(x) = std::env::var_os("LOCALAPPDATA").filter(|x| !x.is_empty()) {
            return PathBuf::from(x).join("jarona").join("cache");
        }
        return std::env::temp_dir().join("jarona");
    }
    if let Some(x) = std::env::var_os("XDG_CACHE_HOME").filter(|x| !x.is_empty()) {
        return PathBuf::from(x).join("jarona");
    }
    std::env::var_os("HOME").map_or_else(std::env::temp_dir, PathBuf::from).join(".cache/jarona")
}

fn tool_ok(name: &str, args: &[&str]) -> bool {
    Command::new(name).args(args).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

/// The gadget library of `release` for this machine, downloaded once (with
/// curl or wget; Windows 10 and later have curl) and unpacked here.
fn fetch_gadget(release: &str, arch: &str) -> Result<PathBuf, String> {
    if !release.chars().all(|c| c.is_ascii_digit() || c == '.') || release.is_empty() {
        return Err(format!("--gadget {release}: not a Frida release number or an existing file"));
    }
    let name = gadget_asset(release, arch)?;
    let dir = cache_dir();
    let lib = dir.join(&name);
    if lib.is_file() {
        return Ok(lib);
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let url = format!("https://github.com/frida/frida/releases/download/{release}/{name}.xz");
    eprintln!("info: downloading {url}");
    let xz = dir.join(format!("{name}.xz.part"));
    let got = if tool_ok("curl", &["--version"]) {
        Command::new("curl").args(["-fsSL", "-o"]).arg(&xz).arg(&url).status()
    } else {
        Command::new("wget").args(["-q", "-O"]).arg(&xz).arg(&url).status()
    };
    if !got.is_ok_and(|s| s.success()) {
        let _ = std::fs::remove_file(&xz);
        return Err(format!("could not download {url} (needs curl or wget)"));
    }
    let packed = std::fs::read(&xz).map_err(|e| format!("{}: {e}", xz.display()));
    let _ = std::fs::remove_file(&xz);
    let data = crate::xz::decompress(&packed?).map_err(|e| format!("{url}: {e}"))?;
    let part = dir.join(format!("{name}.part"));
    std::fs::write(&part, &data).map_err(|e| format!("{}: {e}", part.display()))?;
    std::fs::rename(&part, &lib).map_err(|e| format!("{}: {e}", lib.display()))?;
    Ok(lib)
}

/// A temporary directory, removed when dropped.
struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl TempDir {
    /// A new directory `jarona-runtime-...` in `parent`.
    fn new(parent: &Path) -> Result<TempDir, String> {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let dir = parent.join(format!("jarona-runtime-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok(TempDir(dir))
    }
}

/// Put the gadget, the script and the gadget's configuration (script mode)
/// into `dir`.  Returns the gadget's path there.
fn stage(dir: &Path, gadget: &Path, script: &Path, link: bool, config_name: Option<&str>) -> Result<PathBuf, String> {
    // a modified gadget may insist on its name; `LD_PRELOAD` separates
    // libraries by spaces and colons
    let name = gadget.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let plain = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || "._-+".contains(c));
    let lib = dir.join(match (plain, cfg!(windows)) {
        (true, _) => name,
        (_, true) => "gadget.dll",
        _ => "gadget.so",
    });
    if !link || std::fs::hard_link(gadget, &lib).is_err() {
        std::fs::copy(gadget, &lib).map_err(|e| format!("{}: {e}", lib.display()))?;
    }
    let agent = dir.join("agent.js");
    std::fs::copy(script, &agent).map_err(|e| format!("{}: {e}", script.display()))?;
    let config = serde_json::json!({
        "interaction": { "type": "script", "path": agent, "on_change": "ignore" }
    });
    // the gadget reads the file named as itself, with the extension .config
    // (on Android also .config.so)
    let stem = lib.file_stem().and_then(|n| n.to_str()).unwrap_or("gadget");
    let names = [format!("{stem}.config"), format!("{stem}.config.so")];
    for name in names.iter().map(String::as_str).chain(config_name) {
        std::fs::write(dir.join(name), config.to_string()).map_err(|e| format!("{name}: {e}"))?;
    }
    Ok(lib)
}

/// Read every readable-writable range of process `pid` (a child of ours)
/// into a memory image.
#[cfg(any(target_os = "linux", target_os = "android"))]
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

/// Is `host` tools/jarona-host.c, in a version that loads the gadget?
#[cfg(any(target_os = "linux", target_os = "android"))]
fn loads_gadget(host: &Path) -> bool {
    let small = std::fs::metadata(host).is_ok_and(|m| m.len() < 1 << 24);
    let mark = b"JARONA_GADGET";
    small && std::fs::read(host).is_ok_and(|d| d.windows(mark.len()).any(|w| w == mark))
}

/// Why process `pid` may hold no script: is the gadget there, did it start?
#[cfg(any(target_os = "linux", target_os = "android"))]
fn describe(pid: u32, lib: &Path, size: usize) -> String {
    let maps = std::fs::read_to_string(format!("/proc/{pid}/maps")).unwrap_or_default();
    let name = lib.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let loaded = maps.lines().any(|l| l.rsplit('/').next() == Some(name));
    let mut threads: Vec<String> = std::fs::read_dir(format!("/proc/{pid}/task"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|t| std::fs::read_to_string(t.path().join("comm")).ok())
        .map(|t| t.trim().to_string())
        .collect();
    threads.sort();
    let why = if size == 0 {
        "the memory of the process could not be read"
    } else if !loaded {
        "the gadget was not loaded into the host (Termux drops LD_PRELOAD for 32-bit programs: build \
         tools/jarona-host.c again, which loads the gadget itself)"
    } else if threads.len() < 2 {
        "the gadget was loaded but did not start"
    } else {
        "the gadget started but runs no script: it did not read the configuration JARONA wrote (a modified gadget may \
         look for another name: --gadget-config NAME), rejected the script, or needs a longer --wait"
    };
    format!(
        "{why}\ninfo: gadget {name} {}, {} MiB read, threads: {}",
        if loaded { "loaded" } else { "NOT loaded" },
        size >> 20,
        threads.join(", ")
    )
}

/// What process `pid` wrote to Android's log, where the gadget reports
/// errors and `console.log` goes (an app may read its own entries).
#[cfg(any(target_os = "linux", target_os = "android"))]
fn logcat(pid: u32) -> String {
    let out = Command::new("/system/bin/logcat")
        .args(["-d", "-v", "brief", "-t", "200", &format!("--pid={pid}")])
        .env_remove("LD_PRELOAD")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let text = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    text.lines().filter(|l| !l.starts_with("---------")).fold(String::new(), |s, l| s + l + "\n")
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn elf_target(path: &Path) -> Result<(u8, u16), String> {
    use std::io::Read;
    let mut h = [0; 20];
    std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut h)).map_err(|e| format!("{}: {e}", path.display()))?;
    if &h[..4] != b"\x7fELF" || !matches!(h[4], 1 | 2) || h[5] != 1 {
        return Err(format!("{}: expected little-endian ELF", path.display()));
    }
    Ok((h[4], u16::from_le_bytes([h[18], h[19]])))
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn target_name((class, machine): (u8, u16)) -> String {
    let arch = match machine {
        3 => "x86",
        40 => "ARM",
        62 => "x86_64",
        183 => "AArch64",
        _ => return format!("ELF machine {machine}"),
    };
    format!("{arch} ({}-bit)", class * 32)
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn runtime_host(explicit: Option<&Path>, android: bool, prefix: Option<&Path>) -> PathBuf {
    if let Some(host) = explicit {
        return host.to_owned();
    }
    if !android {
        return PathBuf::from("/bin/sleep");
    }
    // Android can allow execution of system tools but deny the ELF read.
    if let Some(dir) = prefix.filter(|p| p.is_absolute()) {
        let sleep = dir.join("bin/sleep");
        if sleep.is_file() {
            return sleep;
        }
    }
    PathBuf::from("/system/bin/sleep")
}

/// Linux and Android: `LD_PRELOAD` the gadget into `sleep`, read its
/// memory after `wait`.  Returns the image and what the process printed.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn host_and_read(gadget: &Path, script: &Path, opts: &Options) -> Result<(Result<Vec<Image>, String>, String), String> {
    let prefix = std::env::var_os("PREFIX");
    let host = runtime_host(opts.host.as_deref(), cfg!(target_os = "android"), prefix.as_deref().map(Path::new));
    let target = elf_target(gadget)?;
    let executable = elf_target(&host).map_err(|e| {
        format!("cannot read runtime host ELF header: {e}; specify a readable executable with --runtime-host")
    })?;
    if target != executable {
        return Err(format!(
            "gadget {} and host {} ({}) differ; use a compatible native --runtime-host",
            target_name(target),
            host.display(),
            target_name(executable),
        ));
    }
    let sandbox = !opts.allow_network;
    if sandbox && !tool_ok("unshare", &["-rn", "true"]) {
        let why = if cfg!(target_os = "android") {
            "Android does not let apps make user namespaces"
        } else {
            "user namespaces disabled?"
        };
        return Err(format!(
            "cannot isolate the script from the network (`unshare -rn` failed: {why}): pass \
             --allow-network to run it anyway"
        ));
    }
    let tmp = TempDir::new(&std::env::temp_dir())?;
    let lib = stage(&tmp.0, gadget, script, true, opts.config_name.as_deref())?;
    let console_path = tmp.0.join("console.txt");
    let console = std::fs::File::create(&console_path).map_err(|e| e.to_string())?;

    // the gadget goes into the last program only: `unshare` cannot make a
    // namespace once the gadget has started its threads
    // (tools/jarona-host.c loads it by itself)
    let var = if loads_gadget(&host) { "JARONA_GADGET" } else { "LD_PRELOAD" };
    let mut cmd = if sandbox {
        let mut cmd = Command::new("unshare");
        cmd.args(["-rn", "env"]).arg(format!("{var}={}", lib.display())).arg(&host);
        cmd
    } else {
        let mut cmd = Command::new(&host);
        cmd.env_remove("LD_PRELOAD").env(var, &lib);
        cmd
    };
    // GLib converts console output to the charset it finds here
    cmd.env("LANG", "C.UTF-8").env("LC_ALL", "C.UTF-8").env("CHARSET", "UTF-8");
    cmd.arg("1000000");
    cmd.stdin(Stdio::null()).stdout(console.try_clone().map_err(|e| e.to_string())?).stderr(console);
    let watch = early::Watch::new(&tmp.0.join("agent.js"));
    let mut child = cmd.spawn().map_err(|e| format!("cannot start {}: {e}", Path::new(cmd.get_program()).display()))?;

    let mut images = early::run(child.id(), watch.as_ref(), opts.wait);
    let result = match child.try_wait() {
        Ok(Some(status)) => Err(format!("the runtime ended early ({status})")),
        _ => read_process(child.id()).map(|mut image| {
            image.note = describe(child.id(), &lib, image.len());
            images.push(image);
            images
        }),
    };
    let log = if cfg!(target_os = "android") { logcat(child.id()) } else { String::new() };
    let _ = child.kill();
    let _ = child.wait();
    Ok((result, std::fs::read_to_string(&console_path).unwrap_or_default() + &log))
}

#[cfg(windows)]
fn host_and_read(gadget: &Path, script: &Path, opts: &Options) -> Result<(Result<Vec<Image>, String>, String), String> {
    win::host_and_read(gadget, script, opts)
}

#[cfg(not(any(target_os = "linux", target_os = "android", windows)))]
fn host_and_read(_: &Path, _: &Path, _: &Options) -> Result<(Result<Vec<Image>, String>, String), String> {
    Err("--runtime is not supported on this system".into())
}

/// The architecture the gadget must have: that of `--runtime-host`, which
/// may be a 32-bit program on a 64-bit system, or else this program's.
fn host_arch(opts: &Options) -> Result<&'static str, String> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    if let Some(host) = &opts.host {
        let target = elf_target(host)?;
        return match target.1 {
            3 => Ok("x86"),
            40 => Ok("arm"),
            62 => Ok("x86_64"),
            183 => Ok("aarch64"),
            _ => Err(format!("{}: no Frida gadget for {}", host.display(), target_name(target))),
        };
    }
    let _ = opts;
    Ok(std::env::consts::ARCH)
}

/// Run `script` (Frida byte code or source) and read back the process.
/// `flavor` is the script's atom set, when it is byte code.
pub fn run(script: &Path, flavor: Option<Flavor>, opts: &Options) -> Result<Run, String> {
    if opts.config_name.as_ref().is_some_and(|n| Path::new(n).file_name() != Some(n.as_ref()) || n == "agent.js") {
        return Err("--gadget-config: a file name, without directories".into());
    }
    if !cfg!(any(target_os = "linux", target_os = "android")) && opts.host.is_some() {
        return Err("--runtime-host requires Linux or Android".into());
    }
    let (lib, gadget) = match &opts.gadget {
        Some(g) if Path::new(g).is_file() => (PathBuf::from(g), g.clone()),
        _ if flavor.is_some_and(|f| f.era() == Era::Q2026) => {
            return Err("Frida Gadget cannot load QuickJS 2026 byte code directly; decompile with -d, \
                        review the source and pass the .js file to --runtime"
                .into());
        }
        Some(release) => (fetch_gadget(release, host_arch(opts)?)?, release.clone()),
        None => {
            let release = match flavor {
                None => GADGET_2024,
                Some(f) => release_for(f).ok_or("no Frida release runs this QuickJS release: use --gadget")?,
            };
            (fetch_gadget(release, host_arch(opts)?)?, release.to_string())
        }
    };
    let (result, console) = host_and_read(&lib, script, opts)?;
    match result {
        Ok(images) => Ok(Run { images, console, gadget }),
        Err(e) if console.trim().is_empty() => Err(e),
        Err(e) => Err(format!("{e}; output:\n{}", console.trim_end())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_release_of_the_byte_code() {
        assert_eq!(release_for(Flavor::OldFrida), Some(GADGET_2023));
        assert_eq!(release_for(Flavor::Frida), Some(GADGET_2024));
        assert_eq!(release_for(Flavor::Frida2026), None);
        assert_eq!(release_for(Flavor::Vanilla2025_09), None);
        assert!(fetch_gadget("../../x", "x86_64").is_err());
        let name = gadget_asset("17.32.1", std::env::consts::ARCH).unwrap();
        assert!(name.starts_with("frida-gadget-17.32.1-"), "{name}");
        assert!(name.ends_with(if cfg!(windows) { ".dll" } else { ".so" }), "{name}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn termux_prefers_its_own_sleep_unless_overridden() {
        let dir = TempDir::new(&std::env::temp_dir()).unwrap();
        let prefix = Some(dir.0.as_path());
        assert_eq!(runtime_host(None, true, prefix), Path::new("/system/bin/sleep"));
        std::fs::create_dir(dir.0.join("bin")).unwrap();
        let sleep = dir.0.join("bin/sleep");
        std::fs::File::create(&sleep).unwrap();
        assert_eq!(runtime_host(None, true, prefix), sleep);
        let custom = Path::new("/custom/sleep");
        assert_eq!(runtime_host(Some(custom), true, prefix), custom);
        assert_eq!(runtime_host(None, false, prefix), Path::new("/bin/sleep"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn detects_host_elf_and_rejects_non_elf() {
        let (class, _) = elf_target(&std::env::current_exe().unwrap()).unwrap();
        assert_eq!(class * 32, usize::BITS as u8);
        assert!(elf_target(Path::new("Cargo.toml")).is_err());
    }

    /// A 32-bit host needs a 32-bit gadget, whatever this program is.
    #[cfg(target_os = "linux")]
    #[test]
    fn gadget_follows_the_host() {
        let dir = TempDir::new(&std::env::temp_dir()).unwrap();
        let host = dir.0.join("host");
        for (class, machine, arch, asset) in
            [(1, 40, "arm", "armhf"), (1, 3, "x86", "x86"), (2, 183, "aarch64", "arm64")]
        {
            let mut elf = [0u8; 64];
            elf[..6].copy_from_slice(&[0x7f, b'E', b'L', b'F', class, 1]);
            elf[18] = machine;
            std::fs::write(&host, elf).unwrap();
            let opts = Options {
                wait: Duration::ZERO,
                allow_network: false,
                gadget: None,
                host: Some(host.clone()),
                config_name: None,
            };
            assert_eq!(host_arch(&opts), Ok(arch));
            assert_eq!(gadget_asset("16.1.11", arch), Ok(format!("frida-gadget-16.1.11-linux-{asset}.so")));
        }
    }
}
