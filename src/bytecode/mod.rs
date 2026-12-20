//! QuickJS byte code: binary reader, opcode tables and value parser.

pub mod heap;
pub mod insn;
pub mod jsstring;
pub mod numfmt;
pub mod opcodes;
pub mod reader;
#[allow(clippy::all)]
pub mod tables;
pub mod value;

pub use jsstring::JsString;
pub use opcodes::{Dialect, Fmt, Op, OpInfo};
pub use reader::ParseError;
pub use value::{AtomTable, Flavor, Function, Module, Program, Value};

/// Header of a byte code blob embedded in a compiled binary.
pub const QBCF_MAGIC: &[u8; 4] = b"QBCF";

/// Decode the C source written by `qjsc -c` / `qjsc -e`: the byte code is
/// stored as `const uint8_t qjsc_<name>[N] = { 0x02, 0x1f, ... };`.  All
/// such arrays are concatenated (one per module, in order).  Returns `None`
/// when the text does not look like qjsc output.
pub fn parse_qjsc_c_source(buf: &[u8]) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(buf).ok()?;
    if !text.contains("uint8_t qjsc_") {
        return None;
    }
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(p) = rest.find("uint8_t qjsc_") {
        rest = &rest[p..];
        let open = rest.find('{')?;
        let close = open + rest[open..].find('}')?;
        for tok in rest[open + 1..close].split(',') {
            let t = tok.trim();
            if t.is_empty() {
                continue;
            }
            let v = if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
                u8::from_str_radix(h, 16).ok()?
            } else {
                t.parse::<u8>().ok()?
            };
            out.push(v);
        }
        rest = &rest[close..];
    }
    (!out.is_empty()).then_some(out)
}

/// Locate a byte code payload inside an arbitrary binary: first look for a
/// "QBCF" header, then for anything that looks like a version byte.  Returns
/// the payload offset.
pub fn find_embedded_payload(buf: &[u8]) -> Option<usize> {
    const HDR_SIZES: [usize; 6] = [4, 8, 12, 16, 20, 24];
    for i in 0..buf.len().saturating_sub(3) {
        if &buf[i..i + 4] != QBCF_MAGIC {
            continue;
        }
        for h in HDR_SIZES {
            let start = i + h;
            if start < buf.len() && value::is_version_byte(buf[start]) {
                return Some(start);
            }
        }
    }
    (0..buf.len().saturating_sub(10)).find(|&i| value::is_version_byte(buf[i]) && buf[i + 1] != 0xff)
}
