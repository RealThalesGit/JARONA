//! Opcode tables and dialect (stock QuickJS / Frida fork) detection.

use super::reader::{rd_u16, rd_u32};
pub use super::tables::{Fmt, Op, OpInfo, ATOMS_FRIDA, ATOMS_VANILLA, FRIDA, VANILLA};

/// First and last opcode number of the 19 temporary opcodes that Frida's
/// fork keeps in its opcode space.
pub const TEMP_OPCODE_FIRST: u16 = 0xB6;
pub const TEMP_OPCODE_LAST: u16 = 0xC8;
pub const TEMP_OPCODE_COUNT: u16 = 19;

/// The opcode numbering used by a byte code body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialect {
    /// Stock QuickJS.
    Vanilla,
    /// Frida's QuickJS fork.
    Frida,
}

impl Dialect {
    pub fn name(self) -> &'static str {
        match self {
            Dialect::Vanilla => "vanilla",
            Dialect::Frida => "frida",
        }
    }

    /// Description of an opcode byte.  Unused slots have `size == 0`.
    pub fn info(self, op: u8) -> &'static OpInfo {
        match self {
            Dialect::Vanilla => &VANILLA[op as usize],
            Dialect::Frida => &FRIDA[op as usize],
        }
    }
}

/// Jump target of a branch instruction at `pc`, or `None` when the opcode
/// has no label operand.  The offset of a label is relative to the position
/// of the label field itself.  The caller guarantees `pc + info.size <=
/// bc.len()`.
pub fn label_target(info: &OpInfo, bc: &[u8], pc: usize, be: bool) -> Option<i64> {
    let pc_i = pc as i64;
    match info.fmt {
        Fmt::label8 => Some(pc_i + 1 + (bc[pc + 1] as i8) as i64),
        Fmt::label16 => Some(pc_i + 1 + (rd_u16(&bc[pc + 1..], be) as i16) as i64),
        Fmt::label | Fmt::label_u16 => Some(pc_i + 1 + (rd_u32(&bc[pc + 1..], be) as i32) as i64),
        Fmt::atom_label_u8 | Fmt::atom_label_u16 => Some(pc_i + 5 + (rd_u32(&bc[pc + 5..], be) as i32) as i64),
        _ => None,
    }
}

/// Walk a byte code body with one opcode table and rate how plausible the
/// decoding is (higher is better).
fn score_walk(dialect: Dialect, bc: &[u8], be: bool) -> i32 {
    let len = bc.len();
    if len == 0 {
        return 0;
    }
    let mut boundary = vec![false; len + 1];
    let (mut n_invalid, mut n_trunc, mut n_temp, mut n_bad_target) = (0i32, 0i32, 0i32, 0i32);

    let mut pos = 0usize;
    while pos < len {
        let op = bc[pos];
        let info = dialect.info(op);
        if info.size == 0 {
            n_invalid += 1;
            pos += 1;
            continue;
        }
        if dialect == Dialect::Frida && (TEMP_OPCODE_FIRST..=TEMP_OPCODE_LAST).contains(&(op as u16)) {
            n_temp += 1;
        }
        if pos + info.size as usize > len {
            n_trunc += 1;
            break;
        }
        boundary[pos] = true;
        pos += info.size as usize;
    }

    let mut pos = 0usize;
    while pos < len {
        let info = dialect.info(bc[pos]);
        if info.size == 0 {
            pos += 1;
            continue;
        }
        if pos + info.size as usize > len {
            break;
        }
        if let Some(t) = label_target(info, bc, pos, be) {
            if t < 0 || t as usize >= len || !boundary[t as usize] {
                n_bad_target += 1;
            }
        }
        pos += info.size as usize;
    }

    let mut score = if pos == len && n_invalid == 0 && n_trunc == 0 {
        100
    } else if pos == len {
        40
    } else {
        -20
    };
    score -= 10 * n_invalid + 5 * n_trunc + 4 * n_bad_target;
    score + 2 * n_temp
}

/// Guess the dialect of a byte code body.  Stock QuickJS wins ties.
pub fn detect_dialect(bc: &[u8], be: bool) -> Dialect {
    if bc.is_empty() {
        return Dialect::Vanilla;
    }
    let s_vanilla = score_walk(Dialect::Vanilla, bc, be);
    let s_frida = score_walk(Dialect::Frida, bc, be);
    if s_frida > s_vanilla && s_vanilla < 90 {
        Dialect::Frida
    } else {
        Dialect::Vanilla
    }
}

/// Map an opcode byte of a dialect onto the stock QuickJS opcode, folding
/// Frida's temporary opcodes onto their stock equivalents where one exists.
pub fn normalize_op(dialect: Dialect, op: u8) -> Option<Op> {
    match dialect {
        Dialect::Vanilla => Op::from_vanilla(op),
        Dialect::Frida => {
            let o = op as u16;
            if o < TEMP_OPCODE_FIRST {
                Op::from_vanilla(op)
            } else if o <= TEMP_OPCODE_LAST {
                match FRIDA[op as usize].name {
                    "scope_get_var_undef" => Some(Op::GetVarUndef),
                    "scope_get_var" | "scope_get_var_checkthis" => Some(Op::GetVar),
                    "scope_put_var" => Some(Op::PutVar),
                    "scope_delete_var" => Some(Op::DeleteVar),
                    "scope_put_var_init" => Some(Op::PutVarInit),
                    "get_field_opt_chain" => Some(Op::GetField),
                    "get_array_el_opt_chain" => Some(Op::GetArrayEl),
                    _ => None,
                }
            } else {
                Op::from_vanilla((o - TEMP_OPCODE_COUNT) as u8)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_are_consistent() {
        assert_eq!(VANILLA[Op::PushI32 as usize].name, "push_i32");
        assert_eq!(Op::TypeofIsFunction as usize, 0xF7);
        assert_eq!(FRIDA[0xC9 + (Op::PushMinus1 as usize - 0xB6)].name, "push_minus1");
        for (i, info) in VANILLA.iter().enumerate().take(super::super::tables::VANILLA_OP_COUNT) {
            assert_eq!(Op::from_vanilla(i as u8).unwrap() as usize, i);
            assert!(info.size > 0, "{}", info.name);
        }
    }

    #[test]
    fn frida_short_opcodes_map_to_vanilla() {
        for b in 0xC9u16..=0xFF {
            let op = normalize_op(Dialect::Frida, b as u8).unwrap();
            assert_eq!(op.info().name, FRIDA[b as usize].name);
        }
    }

    #[test]
    fn detects_vanilla_for_simple_body() {
        // push_1, return
        let bc = [Op::Push1 as u8, Op::Return as u8];
        assert_eq!(detect_dialect(&bc, false), Dialect::Vanilla);
    }
}
