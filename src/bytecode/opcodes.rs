//! Opcode tables and dialect (stock QuickJS / Frida fork) detection.

use super::reader::{rd_u16, rd_u32};
pub use super::tables::{
    Fmt, Op, OpInfo, ATOMS_2025_04, ATOMS_2025_09, ATOMS_2026, ATOMS_FRIDA, ATOMS_FRIDA_2020_09, ATOMS_FRIDA_2026,
    ATOMS_OLD_FRIDA, ATOMS_OLD_VANILLA, ATOMS_VANILLA, FRIDA, FRIDA_2020_09, FRIDA_2026, OLD_FRIDA, OLD_VANILLA,
    V2025_04, V2025_09, V2026, VANILLA,
};
use std::sync::OnceLock;

/// A QuickJS release family: one serialisation format, one opcode set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Era {
    Q2019,
    Q2020_04,
    Q2020_09,
    /// 2020-11-08 to 2023-12-09 (byte code version 1 or 2).
    Q2023,
    /// 2024-01-13 (version 1 or 2), Frida 16.2 to 17.23.
    Q2024,
    /// 2025-04-26 (version 4).
    Q2025_04,
    /// 2025-09-13 (version 5).
    Q2025_09,
    /// 2026-06-04 (version 5), Frida 17.24 and later.
    Q2026,
}

impl Era {
    /// The release of the format: byte code version 4 and later have no
    /// big-endian flag and no `bigfloat`/`bigdecimal`.
    pub fn is_2025(self) -> bool {
        self >= Era::Q2025_04
    }

    /// Does a blob of this era start with version byte `b`?
    pub fn accepts_version(self, b: u8) -> bool {
        match self {
            Era::Q2019 => b & !0x40 == 1,
            Era::Q2020_04 | Era::Q2020_09 => b & !0x40 == 2,
            Era::Q2023 | Era::Q2024 => matches!(b & !0x40, 1 | 2),
            Era::Q2025_04 => b == 4,
            Era::Q2025_09 | Era::Q2026 => b == 5,
        }
    }
}

/// The opcode numbering used by a byte code body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialect {
    /// Stock QuickJS 2024-01-13.
    Vanilla,
    /// Frida's QuickJS fork, 2024 opcode set.
    Frida,
    /// Stock QuickJS up to 2023-12-09.
    OldVanilla,
    /// Frida's QuickJS fork, opcode set of 2023-12-09 and earlier.
    OldFrida,
    /// Stock QuickJS 2025-04-26.
    V2025_04,
    /// Stock QuickJS 2025-09-13.
    V2025_09,
    /// QuickJS 2026-06-04 (also Frida 17.24 and later).
    V2026,
    /// QuickJS 2026-06-04 in file order (temporary opcodes kept).
    Frida2026,
    V2019,
    V2020_01,
    V2020_04,
    V2020_09,
    /// Frida's 2020-09 fork (Frida 14.0 to 14.2.17).
    Frida2020_09,
}

impl Dialect {
    pub fn name(self) -> &'static str {
        match self {
            Dialect::Vanilla => "vanilla",
            Dialect::Frida => "frida",
            Dialect::OldVanilla => "vanilla-2023",
            Dialect::OldFrida => "frida-2023",
            Dialect::V2025_04 => "vanilla-2025-04",
            Dialect::V2025_09 => "vanilla-2025-09",
            Dialect::V2026 => "vanilla-2026",
            Dialect::Frida2026 => "frida-2026",
            Dialect::V2019 => "vanilla-2019-12",
            Dialect::V2020_01 => "vanilla-2020-01",
            Dialect::V2020_04 => "vanilla-2020-04",
            Dialect::V2020_09 => "vanilla-2020-09",
            Dialect::Frida2020_09 => "frida-2020-09",
        }
    }

    pub const ALL: [Dialect; 13] = [
        Dialect::Vanilla,
        Dialect::Frida,
        Dialect::OldVanilla,
        Dialect::OldFrida,
        Dialect::V2025_04,
        Dialect::V2025_09,
        Dialect::V2026,
        Dialect::Frida2026,
        Dialect::V2019,
        Dialect::V2020_01,
        Dialect::V2020_04,
        Dialect::V2020_09,
        Dialect::Frida2020_09,
    ];

    pub fn era(self) -> Era {
        match self {
            Dialect::OldVanilla | Dialect::OldFrida => Era::Q2023,
            Dialect::V2019 => Era::Q2019,
            Dialect::V2020_01 | Dialect::V2020_04 => Era::Q2020_04,
            Dialect::V2020_09 | Dialect::Frida2020_09 => Era::Q2020_09,
            Dialect::Vanilla | Dialect::Frida => Era::Q2024,
            Dialect::V2025_04 => Era::Q2025_04,
            Dialect::V2025_09 => Era::Q2025_09,
            Dialect::V2026 | Dialect::Frida2026 => Era::Q2026,
        }
    }

    /// Frida's numbering (temporary opcodes kept in the opcode space).
    pub fn is_frida(self) -> bool {
        matches!(self, Dialect::Frida | Dialect::OldFrida | Dialect::Frida2020_09 | Dialect::Frida2026)
    }

    /// The Frida numbering of the same opcode set, if there is one.
    pub fn frida_variant(self) -> Dialect {
        match self {
            Dialect::Vanilla => Dialect::Frida,
            Dialect::OldVanilla => Dialect::OldFrida,
            Dialect::V2020_09 => Dialect::Frida2020_09,
            Dialect::V2026 => Dialect::Frida2026,
            d => d,
        }
    }

    /// Opcode set of QuickJS 2023-12-09 and earlier.
    pub fn is_old(self) -> bool {
        self.era() <= Era::Q2023
    }

    /// Description of an opcode byte.  Unused slots have `size == 0`.
    pub fn info(self, op: u8) -> &'static OpInfo {
        match self {
            Dialect::Vanilla => &VANILLA[op as usize],
            Dialect::Frida => &FRIDA[op as usize],
            Dialect::OldVanilla => &OLD_VANILLA[op as usize],
            Dialect::OldFrida => &OLD_FRIDA[op as usize],
            Dialect::V2019 => &super::tables::V2019[op as usize],
            Dialect::V2020_01 => &super::tables::V2020_01[op as usize],
            Dialect::V2020_04 => &super::tables::V2020_04[op as usize],
            Dialect::V2020_09 => &super::tables::V2020_09[op as usize],
            Dialect::Frida2020_09 => &FRIDA_2020_09[op as usize],
            Dialect::V2025_04 => &V2025_04[op as usize],
            Dialect::V2025_09 => &V2025_09[op as usize],
            Dialect::V2026 => &V2026[op as usize],
            Dialect::Frida2026 => &FRIDA_2026[op as usize],
        }
    }

    /// Whether an opcode byte is one of the temporary (phase 1) opcodes
    /// that only Frida's numbering keeps.
    pub fn is_temp(self, op: u8) -> bool {
        self.is_frida() && self.info(op).size > 0 && Op::by_name(self.info(op).name).is_none()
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

/// The opcode byte of instruction `name` in `dialect` (0 if absent).
pub fn opcode_of(dialect: Dialect, name: &str) -> u8 {
    (0..=255u8)
        .find(|&op| dialect.info(op).size != 0 && dialect.info(op).name == name && !dialect.is_temp(op))
        .unwrap_or(0)
}

pub fn score_walk(dialect: Dialect, bc: &[u8], be: bool) -> i32 {
    score_body(dialect, bc, be, None)
}

/// A wrong numbering may still give valid instruction boundaries. Check
/// slot references against the declared frame when it is available.
pub(super) fn score_body(dialect: Dialect, bc: &[u8], be: bool, frame: Option<&super::value::Function>) -> i32 {
    let len = bc.len();
    if len == 0 {
        return 0;
    }
    let mut boundary = vec![false; len + 1];
    let (mut n_invalid, mut n_trunc, mut n_temp, mut n_bad_target) = (0i32, 0i32, 0i32, 0i32);

    let mut pos = 0usize;
    let mut previous = "";
    while pos < len {
        let op = bc[pos];
        let info = dialect.info(op);
        if info.size == 0 {
            n_invalid += 1;
            previous = "";
            pos += 1;
            continue;
        }
        if dialect.is_temp(op) {
            n_temp += 1;
        }
        if pos + info.size as usize > len {
            n_trunc += 1;
            break;
        }
        if let Some(f) = frame {
            // September 2020 split typeof_is_undefined out of is_undefined.
            // The old sequence distinguishes July despite identical atoms.
            if dialect == Dialect::V2020_09 && previous == "get_var_undef" && info.name == "is_undefined" {
                n_invalid += 1;
            }
            let arg = &bc[pos + 1..];
            // A function starts with an empty operand stack.
            if pos == 0 && info.n_pop != 0 {
                n_invalid += 1;
            }
            let short = || info.name.as_bytes().last().map_or(usize::MAX, |b| b.saturating_sub(b'0') as usize);
            let valid = match info.fmt {
                Fmt::none_loc => short() < f.var_count as usize,
                Fmt::none_arg => short() < f.arg_count as usize,
                Fmt::none_var_ref => short() < f.closure_vars.len(),
                Fmt::loc8 => (arg[0] as u16) < f.var_count,
                Fmt::loc => rd_u16(arg, be) < f.var_count,
                Fmt::arg => rd_u16(arg, be) < f.arg_count,
                Fmt::var_ref => (rd_u16(arg, be) as usize) < f.closure_vars.len(),
                Fmt::const8 => (arg[0] as usize) < f.cpool.len(),
                Fmt::const_ => (rd_u32(arg, be) as usize) < f.cpool.len(),
                _ => true,
            };
            n_invalid += i32::from(!valid);
        }
        previous = info.name;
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

/// Guess the dialect of a byte code body of a release.  Stock QuickJS wins
/// ties.
pub fn detect_dialect(era: Era, bc: &[u8], be: bool) -> Dialect {
    let stock = match era {
        Era::Q2019 => Dialect::V2019,
        Era::Q2020_04 => Dialect::V2020_04,
        Era::Q2020_09 => Dialect::V2020_09,
        Era::Q2023 => Dialect::OldVanilla,
        Era::Q2024 => Dialect::Vanilla,
        Era::Q2025_04 => Dialect::V2025_04,
        Era::Q2025_09 => Dialect::V2025_09,
        Era::Q2026 => Dialect::V2026,
    };
    let frida = stock.frida_variant();
    if bc.is_empty() || frida == stock {
        return stock;
    }
    let s_vanilla = score_walk(stock, bc, be);
    let s_frida = score_walk(frida, bc, be);
    if s_frida > s_vanilla && s_vanilla < 90 {
        frida
    } else {
        stock
    }
}

/// Map an opcode byte of a dialect onto the stock QuickJS opcode, folding
/// Frida's temporary opcodes onto their stock equivalents where one exists.
pub fn normalize_op(dialect: Dialect, op: u8) -> Option<Op> {
    static MAPS: OnceLock<[[Option<Op>; 256]; Dialect::ALL.len()]> = OnceLock::new();
    let maps = MAPS.get_or_init(|| {
        let mut maps = [[None; 256]; Dialect::ALL.len()];
        for (map, d) in maps.iter_mut().zip(Dialect::ALL) {
            for (b, slot) in map.iter_mut().enumerate() {
                let info = d.info(b as u8);
                if info.size == 0 {
                    continue;
                }
                *slot = match info.name {
                    "scope_get_var_undef" => Some(Op::GetVarUndef),
                    "scope_get_var" | "scope_get_var_checkthis" => Some(Op::GetVar),
                    "scope_put_var" => Some(Op::PutVar),
                    "scope_delete_var" => Some(Op::DeleteVar),
                    "scope_put_var_init" => Some(Op::PutVarInit),
                    "get_field_opt_chain" => Some(Op::GetField),
                    "get_array_el_opt_chain" => Some(Op::GetArrayEl),
                    // an opcode whose operands or stack effect changed
                    // between releases has one `Op` per version
                    name => Op::all()
                        .find(|o| {
                            let i = o.info();
                            i.name == name
                                && i.size == info.size
                                && i.n_pop == info.n_pop
                                && i.n_push == info.n_push
                                && i.fmt == info.fmt
                        })
                        .or_else(|| Op::by_name(name)),
                };
            }
        }
        maps
    });
    let k = Dialect::ALL.iter().position(|&d| d == dialect).unwrap_or(0);
    maps[k][op as usize]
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
    fn old_dialects_decode() {
        // QuickJS 2023: `iterator_close_return` exists, `get_loc_checkthis` does not
        let icr = (0..=255u8).find(|&b| OLD_VANILLA[b as usize].name == "iterator_close_return").unwrap();
        assert_eq!(normalize_op(Dialect::OldVanilla, icr), Some(Op::IteratorCloseReturn));
        assert!(!OLD_VANILLA.iter().any(|i| i.name == "get_loc_checkthis"));
        for d in Dialect::ALL {
            for b in 0..=255u8 {
                if let Some(op) = normalize_op(d, b) {
                    if !d.is_temp(b) {
                        assert_eq!(op.info().name, d.info(b).name);
                    }
                }
            }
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
        assert_eq!(detect_dialect(Era::Q2024, &bc, false), Dialect::Vanilla);
    }
}
