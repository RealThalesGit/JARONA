//! `jarona-decompile`: command line front end.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use clap::{Parser, ValueEnum};

use jarona::bytecode::heap::{is_frida_runtime, Image};
use jarona::bytecode::{self, Flavor};
use jarona::gadget::{Gadget, Numbering};
use jarona::{decompiler, disasm, verify};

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
    /// Decompile, compile the result again with the `qjsc` of a QuickJS
    /// build directory (best: the release the script is for), and tell which
    /// functions differ from the original.  The script is not run
    #[arg(long, value_name = "QUICKJS",
        conflicts_with_all = ["json", "hex", "scan", "memory", "runtime"])]
    verify: Option<PathBuf>,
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
    /// With --pid or --runtime: also keep the memory that was read, for
    /// --heap (FILE and FILE.map)
    #[arg(long, value_name = "FILE")]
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
    /// The gadget library the script is made for: --runtime runs it,
    /// --arch-interpret only reads it.  With --runtime also the Frida
    /// release to download (e.g. 16.7.19; default: chosen from the script)
    #[arg(long, value_name = "RELEASE|FILE")]
    gadget: Option<String>,
    /// With --gadget FILE: undo the encrypted strings and renumbered opcodes
    /// of a modified gadget by interpreting its ARM code, on any computer
    /// and without running it (default: the processor the gadget is for)
    #[arg(long, value_name = "ARCH", value_enum, requires = "gadget", num_args = 0..=1,
          default_missing_value = "auto", conflicts_with_all = ["memory", "scan"])]
    arch_interpret: Option<Arch>,
    /// Linux/Android: compatible dynamic executable accepting a sleep duration
    #[arg(long, requires = "runtime")]
    runtime_host: Option<PathBuf>,
    /// The release of Frida the gadget is made from, such as 16.1.11, if it
    /// does not tell: its opcodes are compared with the original's.
    #[arg(long, value_name = "VERSION", requires = "gadget")]
    gadget_release: Option<String>,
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

/// The interpreters of `--arch-interpret`.
#[derive(Clone, Copy, PartialEq, clap::ValueEnum)]
enum Arch {
    Auto,
    #[value(alias = "aarch64")]
    Arm64,
    #[value(aliases = ["arm", "armhf", "armv7"])]
    Arm32,
}

/// The command line, where a file may follow `--arch-interpret` directly.
fn arguments(args: impl Iterator<Item = OsString>) -> Vec<OsString> {
    let mut args: Vec<OsString> = args.collect();
    if let Some(k) = args.iter().position(|a| a == "--arch-interpret") {
        let named = args.get(k + 1).and_then(|a| a.to_str()).is_some_and(|a| Arch::from_str(a, true).is_ok());
        if !named {
            args[k] = "--arch-interpret=auto".into();
        }
    }
    args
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

fn run(mut cli: Cli) -> Result<(), String> {
    // (a wrong directory is told before the work)
    let qjsc = cli.verify.as_deref().map(verify::compiler).transpose()?;
    cli.decompile |= qjsc.is_some();
    if let Some(target) = &cli.pid {
        return process(&cli, target);
    }
    if cli.save_dump.is_some() && !cli.runtime {
        return Err("--save-dump is for --pid and --runtime".into());
    }
    let path = cli.input();
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let most = if cli.scan || cli.heap { MAX_SCAN_SIZE } else { MAX_FILE_SIZE };
    // (a pipe does not tell its size)
    let mut file = Vec::new();
    if meta.len() <= most {
        std::fs::File::open(path)
            .and_then(|f| f.take(most + 1).read_to_end(&mut file))
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    if meta.len().max(file.len() as u64) > most {
        return Err(format!("{}: file too large", path.display()));
    }
    if file.is_empty() {
        return Err(format!("{}: empty file", path.display()));
    }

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
    if let (Some(name), false, None) = (&cli.gadget, cli.heap || cli.runtime, cli.arch_interpret) {
        return Err(format!(
            "--gadget {name}: add --arch-interpret to read the script with the gadget's code (any computer, nothing \
             is run), or --runtime to run it in the gadget (same processor as this device)"
        ));
    }
    let numbering = gadget_numbering(&cli)?;
    if cli.heap {
        return heap(&cli, file, numbering);
    }
    if let (Some(name), Some(_)) = (&cli.gadget, cli.arch_interpret) {
        let library = std::fs::read(name).map_err(|e| format!("{name}: {e}"))?;
        let gadget = Gadget::new(&library).ok_or_else(|| format!("{name}: not an ARM library"))?;
        // the length of an atom table, not the start of a text
        let rewritten = match &numbering {
            Some((_, n)) if matches!(file.first(), Some(1 | 2)) => gadget.rewrite(&file, n).ok(),
            _ => None,
        };
        if let Some(script) = rewritten {
            if script.decrypted {
                eprintln!("info: the strings of the script were decrypted with the gadget");
            }
            if !script.unsure.is_empty() {
                eprintln!(
                    "warning: these instructions may have been taken for similar ones: {}",
                    script.unsure.join(", ")
                );
            }
            file = script.data;
        } else {
            // the format is not the usual one, or this release is not known
            // well enough: let the gadget's own reader do it
            match gadget.load(&file) {
                Ok(mut image) => {
                    eprintln!("info: the script was read by the gadget's own loader, interpreted");
                    if qjsc.is_some() {
                        return Err("--verify cannot check a script that only the gadget's loader reads".into());
                    }
                    if let Some((_, n)) = &numbering {
                        if n.unsure() > 0 {
                            eprintln!(
                                "warning: {} opcode(s) of the gadget may have been taken for similar ones",
                                n.unsure()
                            );
                        }
                        image.numbering = Some(n.clone());
                    }
                    if cli.json {
                        return loaded_json(&cli, &image, &file);
                    }
                    let mut images = vec![image];
                    if cli.runtime {
                        images.extend(runtime(&cli, &file, None, &numbering)?);
                    }
                    return report_heap(&cli, &images, if cli.hex { disasm::hex_dump(&file) } else { String::new() });
                }
                Err(e) => eprintln!("warning: the script does not seem to be made for this gadget: {e}"),
            }
        }
    }
    // what a run leaves in memory: all there is for source text, added to
    // the script itself for byte code
    let mut added = None;
    if cli.runtime {
        let parsed = bytecode::value::parse_program(&file, force);
        let local = cli.gadget.as_ref().is_some_and(|g| Path::new(g).is_file());
        // a file that only its own gadget understands is not worth printing
        let renumbered = cli.arch_interpret.is_none() && numbering.as_ref().is_some_and(|n| !n.1.is_usual());
        let Some(prog) = parsed.ok().filter(|p| !renumbered && p.consistent || !local) else {
            let images = runtime(&cli, &file, None, &numbering)?;
            return report_heap(&cli, &images, String::new());
        };
        added = Some(match runtime(&cli, &file, Some(prog.atoms.flavor), &numbering) {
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
             damaged file): names and code in the output may be wrong{}",
            if cli.gadget.is_none() {
                "; if it comes with its own gadget, add --gadget FILE --arch-interpret"
            } else {
                ""
            }
        );
    }
    let rest = &payload[prog.size.min(payload.len())..];
    if rest.iter().any(|&b| b != 0) {
        eprintln!(
            "warning: the last {} bytes, from offset {}, are not byte code that can be read (cut or damaged file, or \
             other data): the output is without them",
            rest.len(),
            prog.size
        );
    }
    if prog.unclear_typeof {
        eprintln!(
            "warning: this file may come from QuickJS 2020-09-06 or 2020-07-05, and nothing in it tells which: \
             `typeof x === \"undefined\"` in the output is `typeof x === \"function\"` in the second case; if it \
             looks wrong, add --legacy-quickjs 2020-07-05"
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
    let mut scripts = Vec::new();
    if cli.json {
        let j = disasm::disasm_json(&prog, &shown, file.len(), payload.len());
        out.push_str(&serde_json::to_string_pretty(&j).map_err(|e| e.to_string())?);
        out.push('\n');
    } else if qjsc.is_some() {
        scripts = decompiler::decompile_values(&mut prog).ok_or("internal decompiler error")?;
        out.push_str(&scripts.join("\n"));
    } else if cli.decompile {
        out.push_str(&decompiler::decompile_program(&mut prog));
    } else {
        out.push_str("; ============================================\n");
        let _ = writeln!(out, "; JARONA QuickJS Bytecode Decompiler v{}", env!("CARGO_PKG_VERSION"));
        let _ = writeln!(out, "; File: {shown}");
        let _ = writeln!(out, "; Size: {} bytes ({} bytes bytecode payload)", file.len(), payload.len());
        out.push_str("; ============================================\n\n");
        out.push_str(&disasm::disasm_text(&prog));
    }
    out.push_str(added.as_deref().unwrap_or_default());

    write_output(&cli, &out)?;
    if cli.stats {
        eprint!("{}", disasm::stats(&prog));
    }
    match qjsc {
        Some(qjsc) => report(&verify::verify(&prog, &scripts, &qjsc).map_err(|e| format!("--verify: {e}"))?),
        None => Ok(()),
    }
}

/// What `--verify` found.
fn report(r: &verify::Report) -> Result<(), String> {
    const SHOWN: usize = 20;
    const ITEMS: usize = 12;
    let short = |s: &str| {
        if s.chars().count() > 60 {
            s.chars().take(57).chain("...".chars()).collect()
        } else {
            s.to_string()
        }
    };
    eprintln!(
        "info: --verify: {} function(s): {} with the same instructions, {} with others that do the same",
        r.functions, r.same, r.alike
    );
    if r.cleaned > 0 {
        eprintln!("info: --verify: {} of them once their obfuscation is undone", r.cleaned);
    }
    if r.other_release {
        eprintln!(
            "info: --verify: this qjsc is of another release than the script, so fewer instructions are the same"
        );
    }
    for d in r.different.iter().take(SHOWN) {
        eprintln!("warning: --verify: {}", d.name);
        for (title, list) in [("only in the original", &d.lost), ("only in the output", &d.added)] {
            if !list.is_empty() {
                let more = if list.len() > ITEMS { "; ..." } else { "" };
                let list: Vec<String> = list.iter().take(ITEMS).map(|i| short(i)).collect();
                eprintln!("    {title}: {}{more}", list.join("; "));
            }
        }
    }
    if r.different.len() > SHOWN {
        eprintln!("warning: --verify: ... and {} more", r.different.len() - SHOWN);
    }
    if r.unreadable > 0 {
        eprintln!("warning: --verify: {} function(s) are encrypted: nothing to compare", r.unreadable);
    }
    if r.is_ok() {
        return Ok(());
    }
    Err(format!(
        "--verify: {} function(s) to look at: a difference may be an error, or the same thing in other words",
        r.different.len() + r.unreadable
    ))
}

fn write_output(cli: &Cli, out: &str) -> Result<(), String> {
    match &cli.output {
        Some(p) => std::fs::write(p, out).map_err(|e| format!("{}: {e}", p.display()))?,
        None => {
            let mut so = std::io::stdout().lock();
            match so.write_all(out.as_bytes()).and_then(|_| so.flush()) {
                // A closed pipe (e.g. `| head`) is not an error worth reporting.
                Err(e) if e.kind() != ErrorKind::BrokenPipe => return Err(format!("standard output: {e}")),
                _ => {}
            }
        }
    }
    Ok(())
}

/// A name from the input, for the comment that goes before a script.
fn in_comment(name: &str) -> String {
    name.replace("*/", "*_").replace(char::is_control, "_")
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
            .map_or("?".into(), |s| in_comment(&s));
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
    write_output(cli, &out)?;
    if found.is_empty() {
        return Err("no byte code found".into());
    }
    Ok(())
}

/// A gadget library that is not one of Frida's own, and its opcodes.
type Modified = (Vec<u8>, Arc<Numbering>);

/// What `--gadget FILE` says about the script's byte code.  `None` for a
/// gadget that is not of the kind [`Gadget`] reads.
fn gadget_numbering(cli: &Cli) -> Result<Option<Modified>, String> {
    let Some(name) = &cli.gadget else { return Ok(None) };
    let path = Path::new(name);
    if !path.is_file() {
        return if cli.runtime && cli.arch_interpret.is_none() {
            Ok(None)
        } else {
            Err(format!("--gadget {name}: no such file"))
        };
    }
    let data = std::fs::read(path).map_err(|e| format!("{name}: {e}"))?;
    if let (Some(arch), Some(gadget)) = (cli.arch_interpret, Gadget::new(&data)) {
        let own = if gadget.is_32_bit() { Arch::Arm32 } else { Arch::Arm64 };
        if arch != Arch::Auto && arch != own {
            let own = if own == Arch::Arm32 { "arm32" } else { "arm64" };
            return Err(format!("{name}: this gadget is for {own}: use --arch-interpret {own}"));
        }
    }
    if cli.arch_interpret.is_some() {
        let arch = Gadget::new(&data).map_or("ARM", |g| if g.is_32_bit() { "ARM32" } else { "ARM64" });
        eprintln!("info: interpreting the {arch} code of the gadget to read the script: this runs nothing");
    }
    let found = (|| {
        let gadget = Gadget::new(&data).ok_or("not an ARM library")?;
        if let Some(n) = gadget.stock_numbering() {
            return Ok(n);
        }
        let (mut releases, target) = gadget.releases();
        if let (Some(release), false) = (&cli.gadget_release, releases.is_empty()) {
            if !release.split('.').all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) {
                return Err(format!("--gadget-release {release}: not a version like 16.1.11"));
            }
            releases = vec![release.clone()];
        }
        if releases.is_empty() {
            return Err("its QuickJS is not known".into());
        }
        // the one it is most like, if it does not tell
        let mut best: Result<jarona::gadget::Numbering, String> = Err(String::new());
        for release in &releases {
            eprintln!("info: {name}: a modified gadget: comparing it with that of Frida {release}");
            let got = jarona::runtime::fetch_stock(release, target).and_then(|stock| {
                let data = std::fs::read(&stock).map_err(|e| format!("{}: {e}", stock.display()))?;
                gadget.numbering(&Gadget::new(&data).ok_or("the original gadget is damaged")?)
            });
            best = match (best, got) {
                (Ok(a), Ok(b)) => Ok(if b.unsure() < a.unsure() { b } else { a }),
                (Ok(a), Err(_)) => Ok(a),
                (Err(_), got) => got,
            };
        }
        best
    })();
    match found {
        Ok(n) => Ok(Some((data, Arc::new(n)))),
        Err(e) => {
            let e: String = e;
            if cli.arch_interpret.is_some() {
                eprintln!("warning: {name}: {e}: if its opcodes are renumbered, the output is wrong");
                return Ok(None);
            }
            // (--runtime can do without, and x86 gadgets are common there)
            if !cli.runtime || Gadget::new(&data).is_some_and(|g| !g.releases().0.is_empty()) {
                eprintln!("warning: {name}: {e}: the gadget is not used to read the script");
            }
            Ok(None)
        }
    }
}

/// tools/frida-dump.js itself (recognised by its log message; each
/// Frida script has a runtime, so an atom table of its own).
fn is_dump_script(prog: &bytecode::value::Program) -> bool {
    prog.atoms.user.iter().any(|s| s.to_string_lossy().starts_with("[jarona] wrote "))
}

/// `--heap`: the scripts held by the runtimes of a memory image.
fn heap(cli: &Cli, file: Vec<u8>, numbering: Option<Modified>) -> Result<(), String> {
    let map_path = cli.map.clone().unwrap_or_else(|| {
        let mut p = cli.input().as_os_str().to_owned();
        p.push(".map");
        PathBuf::from(p)
    });
    let map = std::fs::read_to_string(&map_path).map_err(|e| format!("{}: {e}", map_path.display()))?;
    let mut img = Image::from_dump(file, &map).map_err(|e| format!("{}: {e}", map_path.display()))?;
    img.numbering = numbering.map(|n| n.1);
    report_heap(cli, &[img], String::new())
}

/// `--pid`: the scripts held by the runtimes of a running process.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn process(cli: &Cli, target: &str) -> Result<(), String> {
    let mut image = jarona::process::capture(target)?;
    image.numbering = gadget_numbering(cli)?.map(|n| n.1);
    eprintln!("info: {}", image.note);
    if let Some(path) = &cli.save_dump {
        image.save(path)?;
        eprintln!("info: memory saved: read it again with --heap {}", path.display());
    }
    report_heap(cli, &[image], String::new())
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn process(_: &Cli, _: &str) -> Result<(), String> {
    Err("--pid is supported on Linux and Android only".into())
}

/// `--runtime`: load the script in a Frida runtime, then read its memory.
/// The release follows `flavor`, the script's atom set; source text (`None`)
/// runs anywhere.
fn runtime(cli: &Cli, file: &[u8], flavor: Option<Flavor>, numbering: &Option<Modified>) -> Result<Vec<Image>, String> {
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
        "info: running the script on this device ({}): Frida runtime {} for {} s, network {}",
        std::env::consts::ARCH,
        opts.gadget.as_deref().unwrap_or("(auto)"),
        cli.wait,
        if cli.allow_network { "ON" } else { "off" }
    );
    let mut run = jarona::runtime::run(cli.input(), flavor, &opts)?;
    if let (Some(path), Some(image)) = (&cli.save_dump, run.images.last()) {
        image.save(path)?;
        eprintln!("info: memory saved: read it again with --heap {}", path.display());
    }
    for image in &mut run.images {
        image.numbering = numbering.as_ref().map(|n| n.1.clone());
    }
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

/// A script that a gadget's own loader has read, as JSON.
fn loaded_json(cli: &Cli, image: &Image, file: &[u8]) -> Result<(), String> {
    let scan = bytecode::heap::recover(image);
    let shown = cli.input.as_ref().map_or("-".to_string(), |p| p.display().to_string());
    let mut all: Vec<_> =
        scan.programs.iter().map(|p| disasm::disasm_json(&p.program, &shown, file.len(), file.len())).collect();
    // one script: the same as for any other file
    let json = match all.len() {
        0 => return Err("no script found in the image".into()),
        1 => all.remove(0),
        _ => all.into(),
    };
    write_output(cli, &(serde_json::to_string_pretty(&json).map_err(|e| e.to_string())? + "\n"))
}

/// Print the scripts recovered from a memory image (`--heap`, `--runtime`).
/// `head`: goes before the scripts.
fn report_heap(cli: &Cli, images: &[Image], head: String) -> Result<(), String> {
    let scan = bytecode::heap::recover_all(images, &HashSet::new());
    if scan.runtimes == 0 {
        return Err(no_runtime(images));
    }
    let lost = |p: &bytecode::heap::Recovered| !p.complete && !is_frida_runtime(&p.file);
    if cli.runtime && !scan.programs.iter().any(|p| p.complete) && scan.programs.iter().any(lost) {
        eprintln!("info: the top level ended before it could be read: running this again may catch it");
    }
    let (out, shown) = heap_text(cli, scan, false);
    let mut full = head;
    full.push_str(&out);
    write_output(cli, &full)?;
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
        let name = if r.file.is_empty() { "?".into() } else { in_comment(&r.file) };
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
            eprintln!("warning: #{n}: {} constant(s) not recovered (objects, BigFloat)", r.lost_values);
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
            out.push_str("/* ===== ");
            out.push_str(title);
            out.push_str(&summary);
            out.push_str(" ===== */\n");
            let mut js = decompiler::decompile_program(prog);
            if added {
                // the script may be strict code: declare the names
                for name in &r.names {
                    let bare = format!("{name} = ");
                    if js.starts_with(&bare) {
                        js.insert_str(0, "var ");
                    } else {
                        let needle = format!("\n{bare}");
                        if let Some(pos) = js.find(&needle) {
                            js.insert_str(pos + 1, "var ");
                        }
                    }
                }
            }
            out.push_str(&js);
        } else {
            out.push_str("; ===== ");
            out.push_str(title);
            out.push_str(&summary);
            out.push_str(" =====\n");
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
    let cli = Cli::parse_from(arguments(std::env::args_os()));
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
        assert!(ok("--gadget g.so --arch-interpret arm64 x.bin") && ok("--gadget g.so --arch-interpret=arm32 x.bin"));
        assert!(ok("--runtime --gadget g.so --arch-interpret arm x.bin") && ok("--gadget g.so x.bin --arch-interpret"));
        assert!(!ok("--arch-interpret arm64 x.bin") && !ok("--gadget g.so --arch-interpret=x86 x.bin"));
        let args = |s: &str| arguments(s.split(' ').map(OsString::from)).join(std::ffi::OsStr::new(" "));
        assert_eq!(args("j --arch-interpret x.bin"), "j --arch-interpret=auto x.bin");
        assert_eq!(args("j --arch-interpret arm64 x.bin"), "j --arch-interpret arm64 x.bin");
        assert!(ok("--verify qjs x.bin") && ok("-d --verify qjs x.bin -o x.js") && !ok("--verify qjs -j x.bin"));
        assert!(!ok("--verify qjs --heap x.dump") && !ok("--verify qjs --pid 12") && !ok("--verify qjs --scan x"));
        assert!(!ok("--pid 12 x.bin") && !ok("--pid 12 --heap") && !ok("--pid 12 --runtime") && !ok("--pid 12 -j"));
    }
}
