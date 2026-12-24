//! Instruction decoding with operand normalisation.
//!
//! The short opcode forms (`get_loc0`, `push_3`, `if_false8`, `call1`, ...)
//! are folded onto their generic equivalents so that the decompiler only has
//! to know one spelling of every operation.

use super::opcodes::{label_target, normalize_op, Dialect, Era, Fmt, Op};
use super::reader::{rd_u16, rd_u32};
use super::value::{Function, CLOSURE_GLOBAL_DECL};

#[derive(Clone, Debug)]
pub struct Insn {
    pub pc: u32,
    /// Normalised opcode.
    pub op: Op,
    /// Integer operand: immediate value, local/argument/closure index,
    /// constant pool index, argument count or flags.
    pub arg: i32,
    /// Atom operand.
    pub atom: u32,
    /// Second integer operand (`atom_u8`, `atom_u16` formats).
    pub arg2: u32,
    /// Jump target (byte offset).
    pub target: Option<u32>,
}

impl Insn {
    /// Does the function (or its path) end here?
    pub fn leaves(&self) -> bool {
        matches!(
            self.op,
            Op::Return | Op::ReturnUndef | Op::ReturnAsync | Op::Throw | Op::TailCall | Op::TailCallMethod
        )
    }
    pub fn is_cond_jump(&self) -> bool {
        matches!(self.op, Op::IfFalse | Op::IfTrue)
    }
}

/// Decoded byte code of one function.
#[derive(Clone, Debug)]
pub struct Code {
    pub insns: Vec<Insn>,
    pub len: u32,
    /// The statements were scrambled, and are in order now.
    pub ordered: bool,
}

impl Code {
    pub fn decode(bc: &[u8], dialect: Dialect, be: bool) -> Code {
        let mut insns = Vec::new();
        let mut pc = 0usize;
        while pc < bc.len() {
            let raw = bc[pc];
            let info = dialect.info(raw);
            let size = info.size as usize;
            if size == 0 || pc + size > bc.len() {
                // Invalid or truncated: keep an inert placeholder so that the
                // instruction indices stay meaningful.
                insns.push(Insn { pc: pc as u32, op: Op::Invalid, arg: raw as i32, atom: 0, arg2: 0, target: None });
                pc += 1;
                continue;
            }
            let mut insn = Insn {
                pc: pc as u32,
                op: normalize_op(dialect, raw).unwrap_or(Op::Nop),
                arg: 0,
                atom: 0,
                arg2: 0,
                target: None,
            };
            let p = &bc[pc + 1..pc + size];
            match info.fmt {
                Fmt::u8 | Fmt::loc8 | Fmt::const8 => insn.arg = p[0] as i32,
                Fmt::i8 => insn.arg = p[0] as i8 as i32,
                Fmt::u16 | Fmt::loc | Fmt::arg | Fmt::var_ref | Fmt::npop => insn.arg = rd_u16(p, be) as i32,
                Fmt::i16 => insn.arg = rd_u16(p, be) as i16 as i32,
                Fmt::npop_u16 => {
                    insn.arg = rd_u16(p, be) as i32;
                    insn.arg2 = rd_u16(&p[2..], be) as u32;
                }
                Fmt::i32 | Fmt::u32 | Fmt::const_ => insn.arg = rd_u32(p, be) as i32,
                Fmt::atom => insn.atom = rd_u32(p, be),
                Fmt::atom_u8 => {
                    insn.atom = rd_u32(p, be);
                    insn.arg2 = p[4] as u32;
                }
                Fmt::atom_u16 => {
                    insn.atom = rd_u32(p, be);
                    insn.arg2 = rd_u16(&p[4..], be) as u32;
                }
                Fmt::atom_label_u8 | Fmt::atom_label_u16 => {
                    insn.atom = rd_u32(p, be);
                    insn.arg2 = p.get(8).map_or(0, |&b| u32::from(b));
                }
                _ => {}
            }
            if let Some(t) = label_target(info, bc, pc, be) {
                if t >= 0 && t as usize <= bc.len() {
                    insn.target = Some(t as u32);
                }
            }
            normalize(&mut insn);
            // Early QuickJS used is_undefined for both a regular test
            // and typeof on a possibly undeclared global. Only the latter
            // loads with get_var_undef and must avoid a ReferenceError.
            if insn.op == Op::IsUndefined && insns.last().is_some_and(|prev| prev.op == Op::GetVarUndef) {
                insn.op = Op::TypeofIsUndefined;
            }
            insns.push(insn);
            pc += size;
        }
        Code { insns, len: bc.len() as u32, ordered: false }
    }

    /// Index of the instruction at `pc` (or the first one after it).
    pub fn index_of(&self, pc: u32) -> usize {
        self.insns.partition_point(|i| i.pc < pc)
    }

    /// Program counter of instruction `idx` (the code length past the end).
    pub fn pc_of(&self, idx: usize) -> u32 {
        self.insns.get(idx).map_or(self.len, |i| i.pc)
    }
}

fn normalize(i: &mut Insn) {
    use Op::*;
    let (op, arg) = match i.op {
        ThrowVar => (ThrowError, i.arg),
        IsFunction => (TypeofIsFunction, i.arg),
        GetSuperCtor => (GetSuper, i.arg),
        AsyncIteratorNext => (IteratorNext, i.arg),
        PushMinus1 => (PushI32, -1),
        Push0 | Push1 | Push2 | Push3 | Push4 | Push5 | Push6 | Push7 => (PushI32, i.op as i32 - Push0 as i32),
        PushI8 | PushI16 => (PushI32, i.arg),
        PushConst8 => (PushConst, i.arg),
        Fclosure8 => (Fclosure, i.arg),
        GetLoc8 => (GetLoc, i.arg),
        PutLoc8 => (PutLoc, i.arg),
        SetLoc8 => (SetLoc, i.arg),
        GetLoc0 | GetLoc1 | GetLoc2 | GetLoc3 => (GetLoc, i.op as i32 - GetLoc0 as i32),
        PutLoc0 | PutLoc1 | PutLoc2 | PutLoc3 => (PutLoc, i.op as i32 - PutLoc0 as i32),
        SetLoc0 | SetLoc1 | SetLoc2 | SetLoc3 => (SetLoc, i.op as i32 - SetLoc0 as i32),
        // QuickJS 2026: `set_loc` with the TDZ check of `put_loc_check`
        SetLocCheck => (SetLoc, i.arg),
        GetArg0 | GetArg1 | GetArg2 | GetArg3 => (GetArg, i.op as i32 - GetArg0 as i32),
        PutArg0 | PutArg1 | PutArg2 | PutArg3 => (PutArg, i.op as i32 - PutArg0 as i32),
        SetArg0 | SetArg1 | SetArg2 | SetArg3 => (SetArg, i.op as i32 - SetArg0 as i32),
        GetVarRef0 | GetVarRef1 | GetVarRef2 | GetVarRef3 => (GetVarRef, i.op as i32 - GetVarRef0 as i32),
        PutVarRef0 | PutVarRef1 | PutVarRef2 | PutVarRef3 => (PutVarRef, i.op as i32 - PutVarRef0 as i32),
        SetVarRef0 | SetVarRef1 | SetVarRef2 | SetVarRef3 => (SetVarRef, i.op as i32 - SetVarRef0 as i32),
        IfFalse8 => (IfFalse, 0),
        IfTrue8 => (IfTrue, 0),
        Goto8 | Goto16 => (Goto, 0),
        Call0 | Call1 | Call2 | Call3 => (Call, i.op as i32 - Call0 as i32),
        _ => return,
    };
    i.op = op;
    i.arg = arg;
}

impl Code {
    /// Decode the byte code of `f`, in the spelling of QuickJS 2024 (see
    /// [`Code::globals_by_name`]).
    pub fn of(f: &Function, be: bool) -> Code {
        f.clean.clone().unwrap_or_else(|| Code::original(f, be))
    }

    /// The same, with the obfuscation it may have.
    pub fn original(f: &Function, be: bool) -> Code {
        let mut code = Code::decode(&f.bytecode, f.dialect, be);
        if f.dialect.era() == Era::Q2026 {
            code.globals_by_name(f);
        }
        code
    }

    /// QuickJS 2026 reaches global variables through closure variables
    /// (`get_var 3` names closure variable 3) and declares the globals of a
    /// script as closure variables instead of `define_var` / `define_func`.
    /// Rewrite those accesses into the QuickJS 2024 instructions, which
    /// carry the name: `get_var x`, `put_var x`, `define_func f`.
    fn globals_by_name(&mut self, f: &Function) {
        use Op::*;
        let cv = |k: i32| f.closure_vars.get(k as usize).filter(|c| c.is_global());
        for k in 0..self.insns.len() {
            let i = &self.insns[k];
            let new = match i.op {
                GetVarUndefV2 => Some(GetVarUndef),
                GetVarV2 => Some(GetVar),
                PutVarV2 => Some(PutVar),
                PutVarInitV2 => Some(PutVarInit),
                GetVarRef | GetVarRefCheck if cv(i.arg).is_some() => Some(GetVar),
                PutVarRef | PutVarRefCheck | PutVarRefCheckInit if cv(i.arg).is_some() => {
                    let c = cv(i.arg).unwrap();
                    let after_closure = k > 0 && self.insns[k - 1].op == Fclosure;
                    if c.closure_type == CLOSURE_GLOBAL_DECL && c.var_kind == VAR_GLOBAL_FUNCTION_DECL && after_closure
                    {
                        Some(DefineFunc)
                    } else if i.op == PutVarRefCheckInit {
                        Some(PutVarInit)
                    } else {
                        Some(PutVar)
                    }
                }
                _ => None,
            };
            let Some(op) = new else { continue };
            let Some(c) = f.closure_vars.get(self.insns[k].arg as usize) else { continue };
            let i = &mut self.insns[k];
            i.op = op;
            i.atom = c.name;
            i.arg = 0;
            i.arg2 = 0;
        }
    }
}

/// `var_kind` of a script's function declaration in QuickJS 2026.
pub const VAR_GLOBAL_FUNCTION_DECL: u8 = 10;
