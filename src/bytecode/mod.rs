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
pub use value::Flavor;

/// Header of a byte code blob embedded in a compiled binary.
pub const QBCF_MAGIC: &[u8; 4] = b"QBCF";

/// Decode the C source written by `qjsc -c` / `qjsc -e`: the byte code is
/// stored as `const uint8_t qjsc_<name>[N] = { 0x02, 0x1f, ... };` (`-N` and
/// `-p` choose other names).  All such arrays are concatenated (one per
/// module, in order).  Returns `None` when the text does not look like qjsc
/// output.
pub fn parse_qjsc_c_source(buf: &[u8]) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(buf).ok()?;
    if !text.contains("uint8_t qjsc_") && !text.contains("generated automatically by the QuickJS compiler") {
        return None;
    }
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(p) = rest.find("uint8_t ") {
        let own = rest[..p].ends_with("static const ");
        rest = &rest[p + 8..];
        let Some(open) = rest.find(['{', ';']).filter(|&k| rest[k..].starts_with('{')) else { continue };
        let name = rest[..open].split('[').next().unwrap_or("").trim();
        // the name of a JSON module goes before its value
        if own && name.ends_with("_module_name") {
            continue;
        }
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

/// Is `file` a function dumped by Duktape 2.x, the engine of Frida before
/// 14.0?  The marker is followed by big-endian counts (instructions,
/// constants, functions), the registers and arguments (16 bits each) and
/// the first and last line.
pub fn is_duktape(file: &[u8]) -> bool {
    let u32_at = |k: usize| file.get(k..k + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let (Some(code), Some(consts), Some(funcs), Some(first), Some(last)) =
        (u32_at(1), u32_at(5), u32_at(9), u32_at(17), u32_at(21))
    else {
        return false;
    };
    file[0] == 0xbf
        && code > 0
        && code <= file.len() / 4
        && consts <= file.len() / 5
        && funcs <= file.len() / 29
        && first <= last
}

#[cfg(test)]
mod tests {
    #[test]
    fn c_source_with_any_names() {
        let head = "/* File generated automatically by the QuickJS compiler. */\n#include <inttypes.h>\n";
        let parse = |text: &str| super::parse_qjsc_c_source(text.as_bytes());
        for name in ["qjsc_a", "my_a", "foo"] {
            let text = format!(
                "{head}const uint32_t {name}_size = 3;\n\nconst uint8_t {name}[3] = {{\n 0x02, 0x00,\n 0x0e,\n}};\n"
            );
            assert_eq!(parse(&text), Some(vec![2, 0, 14]), "{name}");
        }
        // JSON modules (2025 and later) have their name first
        let text = "static const uint8_t qjsc_d_module_name[] = {\n 0x64, 0x00,\n};\nconst uint8_t qjsc_d[2] = { 5, 0x01 };\nextern const uint8_t qjsc_x[];\nconst uint8_t qjsc_j[1] = { 0x07, };\n";
        assert_eq!(parse(text), Some(vec![5, 1, 7]));
        assert_eq!(parse("const uint8_t foo[1] = { 0x02 };"), None);
    }

    #[test]
    fn duktape_is_recognised() {
        let mut f = vec![0xbf, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 11, 0, 0, 0, 0, 0, 1, 0, 0, 0, 9];
        f.resize(80, 0);
        assert!(super::is_duktape(&f));
        assert!(!super::is_duktape(&f[..20]));
        f[1] = 0xff;
        assert!(!super::is_duktape(&f));
        assert!(!super::is_duktape(b""));
    }
}
