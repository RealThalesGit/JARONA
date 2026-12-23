//! JavaScript strings: sequences of UTF-16 code units.
//!
//! QuickJS serialises 8-bit strings as Latin-1 bytes and wide strings as
//! UTF-16 code units.  Both are kept as code units so that no information is
//! lost (lone surrogates included); conversion to Rust text happens only for
//! display.

use std::fmt;

#[derive(Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct JsString {
    pub units: Vec<u16>,
    /// The string was serialised as a wide (16-bit) string.
    pub wide: bool,
}

impl JsString {
    pub fn from_latin1(bytes: &[u8]) -> Self {
        JsString { units: bytes.iter().map(|&b| b as u16).collect(), wide: false }
    }

    pub fn from_utf16(units: Vec<u16>) -> Self {
        JsString { units, wide: true }
    }

    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Self {
        let units: Vec<u16> = s.encode_utf16().collect();
        let wide = units.iter().any(|&u| u > 0xff);
        JsString { units, wide }
    }

    pub fn len(&self) -> usize {
        self.units.len()
    }

    pub fn concat(&self, other: &JsString) -> JsString {
        JsString { units: [&self.units[..], &other.units[..]].concat(), wide: self.wide || other.wide }
    }

    pub fn is_empty(&self) -> bool {
        self.units.is_empty()
    }

    /// Text with lone surrogates replaced by U+FFFD.
    pub fn to_string_lossy(&self) -> String {
        String::from_utf16_lossy(&self.units)
    }

    /// True when the string is valid UTF-16 (no lone surrogates).
    pub fn is_well_formed(&self) -> bool {
        char::decode_utf16(self.units.iter().copied()).all(|c| c.is_ok())
    }

    pub fn eq_str(&self, s: &str) -> bool {
        self.units.iter().copied().eq(s.encode_utf16())
    }

    /// Iterate over the string as characters; lone surrogates are reported
    /// as `Err(unit)`.
    pub fn chars(&self) -> impl Iterator<Item = Result<char, u16>> + '_ {
        char::decode_utf16(self.units.iter().copied()).map(|r| r.map_err(|e| e.unpaired_surrogate()))
    }
}

impl fmt::Debug for JsString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.to_string_lossy())
    }
}

impl fmt::Display for JsString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_string_lossy())
    }
}

/// Which quote style a string literal uses.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Quote {
    Double,
    Single,
    Backtick,
}

/// Escape `s` as the body of a JavaScript string literal delimited by `q`.
/// Printable characters (non-ASCII included) are kept verbatim; control
/// characters, lone surrogates and line terminators are escaped.
pub fn escape_js(s: &JsString, q: Quote) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    let units = &s.units;
    let mut chars = s.chars().peekable();
    let _ = units;
    while let Some(c) = chars.next() {
        match c {
            Err(u) => out.push_str(&format!("\\u{u:04x}")),
            Ok(c) => match c {
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                '\u{8}' => out.push_str("\\b"),
                '\u{c}' => out.push_str("\\f"),
                '\u{b}' => out.push_str("\\v"),
                '\0' => {
                    // "\0" followed by a digit would be a legacy octal escape.
                    let next_digit = matches!(chars.peek(), Some(Ok(d)) if d.is_ascii_digit());
                    out.push_str(if next_digit { "\\x00" } else { "\\0" });
                }
                '"' if q == Quote::Double => out.push_str("\\\""),
                '\'' if q == Quote::Single => out.push_str("\\'"),
                '`' if q == Quote::Backtick => out.push_str("\\`"),
                '$' if q == Quote::Backtick && matches!(chars.peek(), Some(Ok('{'))) => out.push_str("\\$"),
                '\u{2028}' => out.push_str("\\u2028"),
                '\u{2029}' => out.push_str("\\u2029"),
                c if (c as u32) < 0x20 || c == '\u{7f}' => out.push_str(&format!("\\x{:02x}", c as u32)),
                c if is_invisible(c) => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
                c => out.push(c),
            },
        }
    }
    out
}

/// Characters that are better shown as escapes: other control characters,
/// format characters and non-characters that would be invisible in a
/// listing.
fn is_invisible(c: char) -> bool {
    let u = c as u32;
    (0x80..0xa0).contains(&u)
        || u == 0xad
        || (0x200b..=0x200f).contains(&u)
        || (0x202a..=0x202e).contains(&u)
        || (0x2060..=0x206f).contains(&u)
        || u == 0xfeff
        || (0xfff0..=0xfffb).contains(&u)
        || (0xe000..=0xf8ff).contains(&u)
}

/// A double-quoted JavaScript string literal (single quotes when that needs
/// fewer escapes).
pub fn quote_js(s: &JsString) -> String {
    let dq = s.units.iter().filter(|&&u| u == '"' as u16).count();
    let sq = s.units.iter().filter(|&&u| u == '\'' as u16).count();
    if dq > sq {
        format!("'{}'", escape_js(s, Quote::Single))
    } else {
        format!("\"{}\"", escape_js(s, Quote::Double))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latin1_is_decoded() {
        let s = JsString::from_latin1(&[b'o', b'\'', b'l', 0xe1]);
        assert_eq!(s.to_string_lossy(), "o'lá");
        assert_eq!(quote_js(&s), "\"o'lá\"");
    }

    #[test]
    fn escapes() {
        let s = JsString::from_str("a\0b\n\"");
        assert_eq!(quote_js(&s), "'a\\0b\\n\"'");
        let s = JsString::from_str("a\u{0}1");
        assert_eq!(escape_js(&s, Quote::Double), "a\\x001");
    }

    #[test]
    fn lone_surrogate() {
        let s = JsString::from_utf16(vec![0xd800, 'x' as u16]);
        assert_eq!(quote_js(&s), "\"\\ud800x\"");
    }

    #[test]
    fn template_escapes() {
        let s = JsString::from_str("`${x}`");
        assert_eq!(escape_js(&s, Quote::Backtick), "\\`\\${x}\\`");
    }
}
