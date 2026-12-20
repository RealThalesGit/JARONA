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
        jarona-decompile -j test.bin > out.json   # structured JSON"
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
    /// Write output to a file (default: stdout)
    #[arg(short = 'o', long, value_name = "FILE")]
    output: Option<PathBuf>,
    /// Byte code file
    input: PathBuf,
}

const MAX_FILE_SIZE: u64 = 1 << 30;

fn run(cli: Cli) -> Result<(), String> {
    let path = &cli.input;
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if meta.len() == 0 {
        return Err(format!("{}: empty file", path.display()));
    }
    if meta.len() > MAX_FILE_SIZE {
        return Err(format!("{}: file too large", path.display()));
    }
    let file = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;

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

    let force = if cli.vanilla {
        Some(Flavor::Vanilla)
    } else if cli.frida {
        Some(Flavor::Frida)
    } else {
        None
    };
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
