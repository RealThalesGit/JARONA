//! Identifier validation and sanitisation.

/// Reserved words that cannot be used as binding names.
const RESERVED: &[&str] = &[
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "debugger",
    "default",
    "delete",
    "do",
    "else",
    "enum",
    "export",
    "extends",
    "false",
    "finally",
    "for",
    "function",
    "if",
    "import",
    "in",
    "instanceof",
    "new",
    "null",
    "return",
    "super",
    "switch",
    "this",
    "throw",
    "true",
    "try",
    "typeof",
    "var",
    "void",
    "while",
    "with",
    "yield",
    "await",
    "let",
    "static",
    "implements",
    "interface",
    "package",
    "private",
    "protected",
    "public",
];

pub fn is_reserved(s: &str) -> bool {
    RESERVED.contains(&s)
}

fn is_id_start(c: char) -> bool {
    c == '$' || c == '_' || c.is_alphabetic()
}

fn is_id_part(c: char) -> bool {
    c == '$' || c == '_' || c == '\u{200c}' || c == '\u{200d}' || c.is_alphanumeric()
}

/// Is `s` an IdentifierName (reserved words included)?
pub fn is_identifier_name(s: &str) -> bool {
    let mut it = s.chars();
    match it.next() {
        Some(c) if is_id_start(c) => it.all(is_id_part),
        _ => false,
    }
}

/// Is `s` usable as a binding identifier?
pub fn is_valid_binding(s: &str) -> bool {
    is_identifier_name(s) && !is_reserved(s)
}

/// Turn arbitrary text into a valid binding identifier.  Valid names are
/// returned unchanged; everything else is rewritten deterministically so
/// that every occurrence of one name maps to the same identifier.
pub fn sanitize(s: &str) -> String {
    if is_valid_binding(s) {
        return s.to_string();
    }
    if is_reserved(s) {
        return format!("{s}_");
    }
    let mut out = String::with_capacity(s.len() + 1);
    for (i, c) in s.chars().enumerate() {
        let ok = if i == 0 { is_id_start(c) } else { is_id_part(c) };
        if ok {
            out.push(c);
        } else if i == 0 && c.is_ascii_digit() {
            out.push('_');
            out.push(c);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        out.push('_');
    }
    if is_reserved(&out) {
        out.push('_');
    }
    out
}

/// Like [`sanitize`], for a global variable: outside strict mode it can have
/// some of the reserved names.
pub fn sanitize_global(s: &str) -> String {
    const SLOPPY: [&str; 7] = ["static", "implements", "interface", "package", "private", "protected", "public"];
    if SLOPPY.contains(&s) {
        return s.to_string();
    }
    sanitize(s)
}

/// Canonical array-index-like numeric string ("0", "123")?
pub fn is_index_string(s: &str) -> bool {
    !s.is_empty() && s.len() < 10 && s.bytes().all(|b| b.is_ascii_digit()) && (s == "0" || !s.starts_with('0'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes() {
        assert_eq!(sanitize("compu-t"), "compu_t");
        assert_eq!(sanitize("ok"), "ok");
        assert_eq!(sanitize("class"), "class_");
        assert_eq!(sanitize("1abc"), "_1abc");
        assert_eq!(sanitize(""), "_");
        assert_eq!(sanitize("a b"), "a_b");
        assert_eq!(sanitize("ação"), "ação");
    }

    #[test]
    fn identifier_names() {
        assert!(is_identifier_name("class"));
        assert!(!is_identifier_name("AIM-TEST"));
        assert!(!is_valid_binding("class"));
        assert!(is_index_string("123"));
        assert!(!is_index_string("0123"));
    }
}
