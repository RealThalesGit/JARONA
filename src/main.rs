//! `jarona-decompile`: command line front end.

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Parser;

use jarona::bytecode::heap::{is_frida_runtime, Image};
use jarona::bytecode::{self, Flavor};
use jarona::{decompiler, disasm};

#[derive(Parser)]
#[command(
    name = "jarona-decompile",
    version,
    about = "Standalone QuickJS bytecode disassembler and decompiler",
    after_help = "The tool automatically detects:\n  \
        - raw QuickJS byte code, QBCF-embedded byte code and the C source\n    \
          written by `qjsc -c` / `qjsc -e`\n  \
        - big-endian vs little-endian, byte code version\n  \
        - built-in atom table and opcode numbering: stock QuickJS or Frida's\n    \
          fork (supported releases from 2019 through 2026)\n\n\
        Examples:\n  \
        jarona-decompile test.bin                 # disassemble raw byte code\n  \
        jarona-decompile -c program               # extract QBCF from a binary\n  \
        jarona-decompile -d test.bin > out.js     # decompile to JavaScript\n  \
        jarona-decompile -d app.c > out.js        # decompile qjsc C output\n  \
        jarona-decompile -j test.bin > out.json   # structured JSON\n  \
        jarona-decompile --scan -d mem.dump       # every script in a memory dump\n  \
        jarona-decompile --heap -d mem.dump       # scripts a running Frida holds (mem.dump.map)\n  \
        jarona-decompile --pid com.game -d        # scripts in a running app (root)
  \
        jarona-decompile --runtime -d script.so   # run it in Frida (no root, no network), decompile memory"
)]
struct Cli {
    /// Treat input as a compiled binary (search for the QBCF magic / byte code)
    #[arg(short = 'c', long)]
    compiled: bool,
    /// Output JSON-structured data
    #[arg(short = 'j', long, conflicts_with = "decompile")]
    json: bool,
    /// Output decompiled JavaScript
    #[arg(short = 'd', long)]
    decompile: bool,
    /// Print statistics to stderr
    #[arg(short = 's', long)]
    stats: bool,
    /// Print the atom table to stderr
    #[arg(short = 'a', long)]
    atoms: bool,
    /// Print a hex dump of the byte code payload
    #[arg(short = 'x', long)]
    hex: bool,
    /// Force the stock QuickJS built-in atom table (any release)
    #[arg(long, conflicts_with = "frida")]
    vanilla: bool,
    /// Select an early stock compiler when the bytecode is ambiguous
    #[arg(long, value_name = "DATE", conflicts_with_all = ["frida", "vanilla", "runtime", "heap", "pid"],
        value_parser = ["2019-12-21", "2020-01-19", "2020-03-16", "2020-04-12", "2020-07-05", "2020-09-06"])]
    legacy_quickjs: Option<String>,
    /// Force Frida's built-in atom table (any release)
    #[arg(long)]
    frida: bool,
    /// Search the whole input for byte code programs (memory dumps, unpacked
    /// binaries) and process every one found
    #[arg(long, conflicts_with_all = ["compiled", "json", "hex"])]
    scan: bool,
    /// Rebuild the scripts a running runtime holds from a memory image
    /// (INPUT, with its range list INPUT.map, as tools/frida-dump.js writes)
    #[arg(long, group = "memory", conflicts_with_all = ["compiled", "json", "hex", "scan"])]
    heap: bool,
    /// Rebuild the scripts a running process holds (Linux, Android; needs
    /// root for an app): its number, its program or its package.  It is
    /// paused while its memory is read
    #[arg(long, value_name = "PID|NAME", group = "memory",
        conflicts_with_all = ["compiled", "json", "hex", "scan", "runtime", "input"])]
    pid: Option<String>,
    /// With --pid: also keep the memory that was read, for --heap
    /// (FILE and FILE.map)
    #[arg(long, value_name = "FILE", requires = "pid")]
    save_dump: Option<PathBuf>,
    /// Run the script in the Frida runtime of its release (Linux, Android,
    /// Windows; no root or administrator rights)
    /// and decompile what it leaves in memory: payloads it decrypts or
    /// downloads, code it evals
    #[arg(long, conflicts_with_all = ["compiled", "json", "hex", "scan", "heap"])]
    runtime: bool,
    /// With --runtime: seconds to let the script run (default 5)
    #[arg(long, value_name = "SECONDS", requires = "runtime", default_value_t = 5.0)]
    wait: f64,
    /// With --runtime: let the script use the network (off by default:
    /// loaders download and run code)
    #[arg(long, requires = "runtime")]
    allow_network: bool,
    /// With --runtime: the Frida release to use (e.g. 16.7.19), or a gadget
    /// library file (default: chosen from the script)
    #[arg(long, value_name = "RELEASE|FILE", requires = "runtime")]
    gadget: Option<String>,
    /// Linux/Android: compatible dynamic executable accepting a sleep duration
    #[arg(long, requires = "runtime")]
    runtime_host: Option<PathBuf>,
    /// With --gadget FILE: the configuration file name a modified gadget
    /// looks for (default: the gadget's name with .config and .config.so)
    #[arg(long, value_name = "NAME", requires = "gadget")]
    gadget_config: Option<String>,
    /// With --heap: the range list (default: INPUT.map)
    #[arg(long, value_name = "FILE", requires = "heap")]
    map: Option<PathBuf>,
    /// With --heap or --pid: also print Frida's own runtime scripts
    #[arg(long, requires = "memory")]
    all: bool,
    /// With --scan: write every program found to DIR as <offset>.bin
    #[arg(long, value_name = "DIR", requires = "scan")]
    extract: Option<PathBuf>,
    /// Write output to a file (default: stdout)
    #[arg(short = 'o', long, value_name = "FILE")]
    output: Option<PathBuf>,
    /// Byte code, `qjsc` C source, library or memory dump
    #[arg(required_unless_present = "pid")]
    input: Option<PathBuf>,
}

impl Cli {
    /// INPUT (the command line requires it, except with --pid).
    fn input(&self) -> &Path {
        self.input.as_deref().unwrap_or(Path::new(""))
    }
}

const MAX_FILE_SIZE: u64 = 1 << 30;
/// Memory dumps may be larger.
const MAX_SCAN_SIZE: u64 = 1 << 33;

fn run(cli: Cli) -> Result<(), String> {
    if let Some(target) = &cli.pid {
        return process(&cli, target);
    }
    if cli.save_dump.is_some() {
        return Err("--save-dump is for --pid".into());
    }
    let path = cli.input();
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if meta.len() == 0 {
        return Err(format!("{}: empty file", path.display()));
    }
    if meta.len() > if cli.scan || cli.heap { MAX_SCAN_SIZE } else { MAX_FILE_SIZE } {
        return Err(format!("{}: file too large", path.display()));
    }
    let file = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;

    let force = if cli.vanilla {
        Some(Flavor::Vanilla)
    } else if cli.frida {
        Some(Flavor::Frida)
    } else {
        match cli.legacy_quickjs.as_deref() {
            Some("2019-12-21") => Some(Flavor::Vanilla2019),
            Some("2020-01-19") => Some(Flavor::Vanilla2020_01),
            Some("2020-03-16" | "2020-04-12") => Some(Flavor::Vanilla2020_04),
            Some("2020-07-05") => Some(Flavor::Vanilla2020_07),
            Some("2020-09-06") => Some(Flavor::Vanilla2020_09),
            _ => None,
        }
    };
    if cli.scan {
        return scan(&cli, &file, force);
    }
    if !cli.heap && bytecode::is_duktape(&file) {
        return Err(format!(
            "{}: this is Duktape byte code (Frida before 14.0), not QuickJS: it is not supported",
            path.display()
        ));
    }
    if cli.heap {
        return heap(&cli, file);
    }
    // what a run leaves in memory: all there is for source text, added to
    // the script itself for byte code
    let mut added = None;
    if cli.runtime {
        let Ok(prog) = bytecode::value::parse_program(&file, force) else {
            let images = runtime(&cli, &file, None)?;
            return report_heap(&cli, &images);
        };
        added = Some(match runtime(&cli, &file, Some(prog.atoms.flavor)) {
            Ok(images) => memory_only(&cli, &images, &bytecode::heap::fingerprints(&prog)),
            Err(e) => {
                eprintln!("warning: {e}\nwarning: nothing was read from memory: the output holds only the file");
                String::new()
            }
        });
    }

    let c_source = bytecode::parse_qjsc_c_source(&file);
    let mut payload: &[u8] = &file;
    let mut embedded = None;
    if let Some(bytes) = &c_source {
        payload = bytes;
        eprintln!("info: decoded qjsc C source: {} bytes of byte code", payload.len());
    } else if cli.compiled {
        match bytecode::value::first_embedded(&file, force) {
            Some(found) => {
                let off = found.offset;
                payload = &file[off..off + found.program.size];
                embedded = Some(found.program);
                eprintln!("info: byte code payload found at offset {off}: {} bytes", payload.len());
            }
            None => eprintln!("warning: no QBCF magic or byte code found, using raw file"),
        }
    } else if file.len() >= 12 && &file[..4] == bytecode::QBCF_MAGIC {
        payload = &file[12..];
        eprintln!("info: auto-detected QBCF wrapper, payload: {} bytes", payload.len());
    }

    let mut prog = match embedded {
        Some(prog) => prog,
        None => {
            bytecode::value::parse_program(payload, force).map_err(|e| format!("failed to parse byte code: {e}"))?
        }
    };

    if !prog.consistent {
        eprintln!(
            "warning: no supported QuickJS release reads this file cleanly (unknown or modified runtime, or a \
             damaged file): names and code in the output may be wrong"
        );
    }
    if cli.atoms {
        eprint!("{}", disasm::atom_listing(&prog));
    }

    let mut out = String::new();
    if cli.hex {
        out.push_str(&disasm::hex_dump(payload));
    }
    let shown = path.display().to_string();
    if cli.json {
        let j = disasm::disasm_json(&prog, &shown, file.len(), payload.len());
        out.push_str(&serde_json::to_string_pretty(&j).map_err(|e| e.to_string())?);
        out.push('\n');
    } else if cli.decompile {
        out.push_str(&decompiler::decompile_program(&mut prog));
    } else {
        out.push_str("; ============================================\n");
        out.push_str(&format!("; JARONA QuickJS Bytecode Decompiler v{}\n", env!("CARGO_PKG_VERSION")));
        out.push_str(&format!("; File: {shown}\n"));
        out.push_str(&format!("; Size: {} bytes ({} bytes bytecode payload)\n", file.len(), payload.len()));
        out.push_str("; ============================================\n\n");
        out.push_str(&disasm::disasm_text(&prog));
    }
    out.push_str(added.as_deref().unwrap_or_default());

    write_output(&cli, &out)?;
    if cli.stats {
        eprint!("{}", disasm::stats(&prog));
    }
    Ok(())
}

fn write_output(cli: &Cli, out: &str) -> Result<(), String> {
    match &cli.output {
        Some(p) => std::fs::write(p, out).map_err(|e| format!("{}: {e}", p.display()))?,
        None => {
            let mut so = std::io::stdout().lock();
            // A closed pipe (e.g. `| head`) is not an error worth reporting.
            let _ = so.write_all(out.as_bytes()).and_then(|_| so.flush());
        }
    }
    Ok(())
}

/// `--scan`: every program found in the input.
fn scan(cli: &Cli, file: &[u8], force: Option<Flavor>) -> Result<(), String> {
    let mut found = bytecode::value::scan_programs(file, force);
    eprintln!("info: {} byte code program(s) found", found.len());
    if let Some(dir) = &cli.extract {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let mut out = String::new();
    for (n, fd) in found.iter_mut().enumerate() {
        let prog = &mut fd.program;
        let funcs = prog.functions();
        let file_name = funcs
            .iter()
            .find_map(|f| f.debug.as_ref().map(|d| prog.atoms.text(d.filename)))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "?".into());
        let dialect = funcs.first().map_or("?", |f| f.dialect.name());
        let summary = format!(
            "#{n} at 0x{:x}: {} bytes, source {file_name}, atoms {}, opcodes {dialect}, {} functions",
            fd.offset,
            prog.size,
            prog.atoms.flavor.name(),
            funcs.len()
        );
        eprintln!("info: {summary}");
        if let Some(dir) = &cli.extract {
            let p = dir.join(format!("{:08x}.bin", fd.offset));
            std::fs::write(&p, &file[fd.offset..fd.offset + prog.size]).map_err(|e| format!("{}: {e}", p.display()))?;
        }
        if cli.atoms {
            eprint!("{}", disasm::atom_listing(prog));
        }
        if cli.decompile {
            out.push_str(&format!("/* ===== {summary} ===== */\n"));
            out.push_str(&decompiler::decompile_program(prog));
        } else {
            out.push_str(&format!("; ===== {summary} =====\n"));
            out.push_str(&disasm::disasm_text(prog));
        }
        out.push('\n');
        if cli.stats {
            eprint!("{}", disasm::stats(prog));
        }
    }
    match &cli.output {
        Some(p) => std::fs::write(p, out).map_err(|e| format!("{}: {e}", p.display()))?,
        None => {
            let mut so = std::io::stdout().lock();
            let _ = so.write_all(out.as_bytes()).and_then(|_| so.flush());
        }
    }
    if found.is_empty() {
        return Err("no byte code found".into());
    }
    Ok(())
}

/// tools/frida-dump.js itself (recognised by its log message; each
/// Frida script has a runtime, so an atom table of its own).
fn is_dump_script(prog: &bytecode::value::Program) -> bool {
    prog.atoms.user.iter().any(|s| s.to_string_lossy().starts_with("[jarona] wrote "))
}

/// `--heap`: the scripts held by the runtimes of a memory image.
fn heap(cli: &Cli, file: Vec<u8>) -> Result<(), String> {
    let map_path = cli.map.clone().unwrap_or_else(|| {
        let mut p = cli.input().as_os_str().to_owned();
        p.push(".map");
        PathBuf::from(p)
    });
    let map = std::fs::read_to_string(&map_path).map_err(|e| format!("{}: {e}", map_path.display()))?;
    let img = Image::from_dump(file, &map).map_err(|e| format!("{}: {e}", map_path.display()))?;
    report_heap(cli, &[img])
}

/// `--pid`: the scripts held by the runtimes of a running process.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn process(cli: &Cli, target: &str) -> Result<(), String> {
    let image = jarona::process::capture(target)?;
    eprintln!("info: {}", image.note);
    if let Some(path) = &cli.save_dump {
        image.save(path)?;
        eprintln!("info: memory saved: read it again with --heap {}", path.display());
    }
    report_heap(cli, &[image])
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn process(_: &Cli, _: &str) -> Result<(), String> {
    Err("--pid is supported on Linux and Android only".into())
}

/// `--runtime`: load the script in a Frida runtime, then read its memory.
/// The release follows `flavor`, the script's atom set; source text (`None`)
/// runs anywhere.
fn runtime(cli: &Cli, file: &[u8], flavor: Option<Flavor>) -> Result<Vec<Image>, String> {
    let local_gadget = cli.gadget.as_ref().is_some_and(|g| std::path::Path::new(g).is_file());
    if flavor.is_none() && !local_gadget {
        if file.first().is_some_and(|&b| b < 9) {
            if cli.gadget.is_none() {
                return Err("not byte code this tool can read: choose the Frida release with --gadget".into());
            }
        } else if file.contains(&0)
            || std::str::from_utf8(&file[..file.len().min(1 << 16)]).is_err_and(|e| e.error_len().is_some())
        {
            return Err("neither QuickJS byte code nor JavaScript source".into());
        }
    }
    if !(0.0..=3600.0).contains(&cli.wait) {
        return Err("--wait: between 0 and 3600 seconds".into());
    }
    let opts = jarona::runtime::Options {
        wait: std::time::Duration::from_secs_f64(cli.wait),
        allow_network: cli.allow_network,
        gadget: cli.gadget.clone(),
        host: cli.runtime_host.clone(),
        config_name: cli.gadget_config.clone(),
    };
    eprintln!(
        "info: requested Frida runtime {} for {} s, network {}",
        opts.gadget.as_deref().unwrap_or("(auto)"),
        cli.wait,
        if cli.allow_network { "ON" } else { "off" }
    );
    let run = jarona::runtime::run(cli.input(), flavor, &opts)?;
    let console: Vec<&str> = run.console.lines().filter(|l| !l.trim().is_empty()).collect();
    for l in console.iter().take(40) {
        eprintln!("[script] {l}");
    }
    if console.len() > 40 {
        eprintln!("[script] ... ({} more lines)", console.len() - 40);
    }
    Ok(run.images)
}

fn no_runtime(images: &[Image]) -> String {
    let what = "no QuickJS runtime this tool knows in the memory read";
    match images.last() {
        Some(img) if !img.note.is_empty() => format!("{what}: {}", img.note),
        _ => what.into(),
    }
}

/// The code in memory that a script's file does not hold: what it
/// decrypted, downloaded or evaluated.
fn memory_only(cli: &Cli, images: &[Image], known: &HashSet<u64>) -> String {
    let scan = bytecode::heap::recover_all(images, known);
    let empty = scan.runtimes == 0;
    let (out, shown) = heap_text(cli, scan, true);
    if empty {
        eprintln!("warning: {}", no_runtime(images));
        eprintln!("warning: nothing was read from memory: the output holds only the file");
        return String::new();
    }
    if shown == 0 {
        eprintln!("info: memory holds no code of the script beyond what is in the file");
        return String::new();
    }
    out
}

/// Print the scripts recovered from a memory image (`--heap`, `--runtime`).
fn report_heap(cli: &Cli, images: &[Image]) -> Result<(), String> {
    let scan = bytecode::heap::recover_all(images, &HashSet::new());
    if scan.runtimes == 0 {
        return Err(no_runtime(images));
    }
    let lost = |p: &bytecode::heap::Recovered| !p.complete && !is_frida_runtime(&p.file);
    if cli.runtime && !scan.programs.iter().any(|p| p.complete) && scan.programs.iter().any(lost) {
        eprintln!("info: the top level ended before it could be read: running this again may catch it");
    }
    let (out, shown) = heap_text(cli, scan, false);
    write_output(cli, &out)?;
    if shown == 0 {
        return Err("no script found in the image".into());
    }
    Ok(())
}

/// The scripts of `scan` as text, and their number.  `added`: they follow
/// the script that made them.
fn heap_text(cli: &Cli, mut scan: bytecode::heap::Scan, added: bool) -> (String, usize) {
    eprintln!(
        "info: {}-bit image: {} function object(s) in {} runtime(s), {} script(s)",
        scan.ptr * 8,
        scan.functions,
        scan.runtimes,
        scan.programs.len()
    );
    let mut out = String::new();
    let mut shown = 0;
    let title = if added { "only in memory: " } else { "" };
    if added {
        out.push('\n');
    }
    for (n, r) in scan.programs.iter_mut().enumerate() {
        let prog = &mut r.program;
        let funcs = prog.functions().len() - usize::from(!r.complete);
        let name = if r.file.is_empty() { "?" } else { &r.file };
        let dialect = prog.functions().first().map_or("?", |f| f.dialect.name());
        let summary = format!(
            "#{n} at 0x{:x}: source {name}, atoms {}, opcodes {dialect}, {funcs} functions{}",
            r.addr,
            prog.atoms.flavor.name(),
            if r.complete { "" } else { ", top level freed" }
        );
        let why = if is_frida_runtime(&r.file) {
            "Frida runtime"
        } else if is_dump_script(prog) {
            "frida-dump.js"
        } else {
            ""
        };
        let skip = !cli.all && !why.is_empty();
        eprintln!("info: {summary}{}", if skip { format!(" ({why}, skipped: --all)") } else { String::new() });
        if skip {
            continue;
        }
        if r.lost_values > 0 {
            eprintln!("warning: #{n}: {} constant(s) not recovered (objects, big numbers)", r.lost_values);
        }
        if r.unreadable > 0 {
            eprintln!(
                "warning: #{n}: the code of {} of {funcs} function(s) is not readable: the program keeps it encrypted \
                 or uses a modified QuickJS",
                r.unreadable
            );
        }
        shown += 1;
        if cli.atoms {
            eprint!("{}", disasm::atom_listing(prog));
        }
        if cli.decompile {
            out.push_str(&format!("/* ===== {title}{summary} ===== */\n"));
            let mut js = decompiler::decompile_program(prog);
            if added {
                // the script may be strict code: declare the names
                for name in &r.names {
                    let bare = format!("{name} = ");
                    if js.starts_with(&bare) {
                        js.insert_str(0, "var ");
                    } else {
                        js = js.replacen(&format!("\n{bare}"), &format!("\nvar {bare}"), 1);
                    }
                }
            }
            out.push_str(&js);
        } else {
            out.push_str(&format!("; ===== {title}{summary} =====\n"));
            out.push_str(&disasm::disasm_text(prog));
        }
        out.push('\n');
        if cli.stats {
            eprint!("{}", disasm::stats(prog));
        }
    }
    (out, shown)
}

fn main() -> ExitCode {
    // `--runtime` on Windows: this program hosts the Frida gadget
    #[cfg(windows)]
    {
        let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
        if args.len() == 3 && args[1] == "--runtime-host" {
            jarona::runtime::host(&args[2]);
        }
    }
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_line() {
        let ok = |args: &str| Cli::try_parse_from(format!("jarona-decompile {args}").split_whitespace()).is_ok();
        assert!(ok("x.bin") && ok("-d x.bin") && ok("--heap --all x.dump"));
        assert!(ok("--pid 12 -d") && ok("--pid com.game --all --save-dump m.dump -d -o out.js"));
        assert!(!ok("") && !ok("-d") && !ok("--all x.bin") && !ok("--pid"));
        assert!(!ok("--pid 12 x.bin") && !ok("--pid 12 --heap") && !ok("--pid 12 --runtime") && !ok("--pid 12 -j"));
    }
}
