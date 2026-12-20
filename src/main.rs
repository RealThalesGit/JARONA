//! `jarona-decompile`: command line front end.

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;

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
          fork, 2024 releases or 2020-11..2023-12 releases\n\n\
        Examples:\n  \
        jarona-decompile test.bin                 # disassemble raw byte code\n  \
        jarona-decompile -c program               # extract QBCF from a binary\n  \
        jarona-decompile -d test.bin > out.js     # decompile to JavaScript\n  \
        jarona-decompile -d app.c > out.js        # decompile qjsc C output\n  \
        jarona-decompile -j test.bin > out.json   # structured JSON\n  \
        jarona-decompile --scan -d mem.dump       # every script in a memory dump\n  \
        jarona-decompile --heap -d mem.dump       # scripts a running Frida holds (mem.dump.map)\n  \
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
    /// Force Frida's built-in atom table (any release)
    #[arg(long)]
    frida: bool,
    /// Search the whole input for byte code programs (memory dumps, unpacked
    /// binaries) and process every one found
    #[arg(long, conflicts_with_all = ["compiled", "json", "hex"])]
    scan: bool,
    /// Rebuild the scripts a running runtime holds from a memory image
    /// (INPUT, with its range list INPUT.map, as tools/frida-dump.js writes)
    #[arg(long, conflicts_with_all = ["compiled", "json", "hex", "scan"])]
    heap: bool,
    /// Run the script in the Frida runtime of its release (Linux, no root)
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
    /// With --heap: the range list (default: INPUT.map)
    #[arg(long, value_name = "FILE", requires = "heap")]
    map: Option<PathBuf>,
    /// With --heap: also print Frida's own runtime scripts
    #[arg(long, requires = "heap")]
    all: bool,
    /// With --scan: write every program found to DIR as <offset>.bin
    #[arg(long, value_name = "DIR", requires = "scan")]
    extract: Option<PathBuf>,
    /// Write output to a file (default: stdout)
    #[arg(short = 'o', long, value_name = "FILE")]
    output: Option<PathBuf>,
    /// Byte code file
    input: PathBuf,
}

const MAX_FILE_SIZE: u64 = 1 << 30;
/// Memory dumps may be larger.
const MAX_SCAN_SIZE: u64 = 1 << 33;

fn run(cli: Cli) -> Result<(), String> {
    let path = &cli.input;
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
        None
    };
    if cli.scan {
        return scan(&cli, &file, force);
    }
    if cli.heap {
        return heap(&cli, file);
    }
    if cli.runtime {
        return runtime(&cli, &file, force);
    }

    let c_source = bytecode::parse_qjsc_c_source(&file);
    let mut payload: &[u8] = &file;
    if let Some(bytes) = &c_source {
        payload = bytes;
        eprintln!("info: decoded qjsc C source: {} bytes of byte code", payload.len());
    } else if cli.compiled {
        match bytecode::find_embedded_payload(&file) {
            Some(off) => {
                payload = &file[off..];
                eprintln!("info: byte code payload found at offset {off}: {} bytes", payload.len());
            }
            None => eprintln!("warning: no QBCF magic or byte code found, using raw file"),
        }
    } else if file.len() >= 12 && &file[..4] == bytecode::QBCF_MAGIC {
        payload = &file[12..];
        eprintln!("info: auto-detected QBCF wrapper, payload: {} bytes", payload.len());
    }

    let prog = bytecode::value::parse_program(payload, force).map_err(|e| format!("failed to parse byte code: {e}"))?;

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
        out.push_str(&decompiler::decompile_program(&prog));
    } else {
        out.push_str("; ============================================\n");
        out.push_str(&format!("; JARONA QuickJS Bytecode Decompiler v{}\n", env!("CARGO_PKG_VERSION")));
        out.push_str(&format!("; File: {shown}\n"));
        out.push_str(&format!("; Size: {} bytes ({} bytes bytecode payload)\n", file.len(), payload.len()));
        out.push_str("; ============================================\n\n");
        out.push_str(&disasm::disasm_text(&prog));
    }

    match &cli.output {
        Some(p) => std::fs::write(p, out).map_err(|e| format!("{}: {e}", p.display()))?,
        None => {
            let mut so = std::io::stdout().lock();
            // A closed pipe (e.g. `| head`) is not an error worth reporting.
            let _ = so.write_all(out.as_bytes()).and_then(|_| so.flush());
        }
    }
    if cli.stats {
        eprint!("{}", disasm::stats(&prog));
    }
    Ok(())
}

/// `--scan`: every program found in the input.
fn scan(cli: &Cli, file: &[u8], force: Option<Flavor>) -> Result<(), String> {
    let found = bytecode::value::scan_programs(file, force);
    eprintln!("info: {} byte code program(s) found", found.len());
    if let Some(dir) = &cli.extract {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let mut out = String::new();
    for (n, fd) in found.iter().enumerate() {
        let prog = &fd.program;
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

/// Frida's own runtime scripts, loaded into every script's runtime.
fn is_frida_runtime(file: &str) -> bool {
    let f = file.trim_start_matches('/');
    f.starts_with('_') || f.starts_with("frida/")
}

/// tools/frida-dump.js itself (recognised by its log message; each
/// Frida script has a runtime, so an atom table of its own).
fn is_dump_script(prog: &bytecode::value::Program) -> bool {
    prog.atoms.user.iter().any(|s| s.to_string_lossy().starts_with("[jarona] wrote "))
}

/// `--heap`: the scripts held by the runtimes of a memory image.
fn heap(cli: &Cli, file: Vec<u8>) -> Result<(), String> {
    let map_path = cli.map.clone().unwrap_or_else(|| {
        let mut p = cli.input.clone().into_os_string();
        p.push(".map");
        PathBuf::from(p)
    });
    let map = std::fs::read_to_string(&map_path).map_err(|e| format!("{}: {e}", map_path.display()))?;
    let img = bytecode::heap::Image::from_dump(file, &map).map_err(|e| format!("{}: {e}", map_path.display()))?;
    report_heap(cli, &img)
}

/// `--runtime`: load the script in a Frida runtime, then read its memory.
fn runtime(cli: &Cli, file: &[u8], force: Option<Flavor>) -> Result<(), String> {
    // the release follows the script's atom set; source text runs anywhere
    let flavor = bytecode::value::parse_program(file, force).ok().map(|p| p.atoms.flavor);
    let v5 = flavor.is_none() && file.first() == Some(&5);
    if flavor.is_none() && !v5 {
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
    if v5 {
        eprintln!(
            "warning: QuickJS 2025 byte code (Frida 17.24 and later): it runs, but its functions \
             cannot be decompiled yet"
        );
    }
    if !(0.0..=3600.0).contains(&cli.wait) {
        return Err("--wait: between 0 and 3600 seconds".into());
    }
    let default_release = if v5 {
        jarona::runtime::GADGET_2025
    } else {
        flavor.map_or(jarona::runtime::GADGET_2024, jarona::runtime::release_for)
    };
    let opts = jarona::runtime::Options {
        wait: std::time::Duration::from_secs_f64(cli.wait),
        allow_network: cli.allow_network,
        gadget: Some(cli.gadget.clone().unwrap_or_else(|| default_release.to_string())),
    };
    eprintln!(
        "info: running in Frida {} for {} s, network {}",
        opts.gadget.as_deref().unwrap_or(default_release),
        cli.wait,
        if cli.allow_network { "ON" } else { "off" }
    );
    let release = opts.gadget.clone().unwrap_or_default();
    let run = jarona::runtime::run(&cli.input, flavor, &opts)?;
    let console: Vec<&str> = run.console.lines().filter(|l| !l.trim().is_empty()).collect();
    for l in console.iter().take(40) {
        eprintln!("[script] {l}");
    }
    if console.len() > 40 {
        eprintln!("[script] ... ({} more lines)", console.len() - 40);
    }
    report_heap(cli, &run.image).map_err(|e| {
        if jarona::runtime::is_2025(&release) {
            format!("{e}: Frida {release} uses QuickJS 2025, whose memory layout is not supported yet; Frida up to 17.23 works")
        } else {
            e
        }
    })
}

/// Print the scripts recovered from a memory image (`--heap`, `--runtime`).
fn report_heap(cli: &Cli, img: &bytecode::heap::Image) -> Result<(), String> {
    let scan = bytecode::heap::recover(img);
    eprintln!(
        "info: {}-bit image: {} function object(s) in {} runtime(s), {} script(s)",
        scan.ptr * 8,
        scan.functions,
        scan.runtimes,
        scan.programs.len()
    );
    let mut out = String::new();
    let mut shown = 0;
    for (n, r) in scan.programs.iter().enumerate() {
        let prog = &r.program;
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
        shown += 1;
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
    if shown == 0 {
        return Err("no script found in the image".into());
    }
    Ok(())
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
