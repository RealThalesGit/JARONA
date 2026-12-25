//! JavaScript syntax tree produced by the decompiler.

use std::ops::{Deref, DerefMut};
use std::rc::Rc;

use crate::bytecode::JsString;

/// Part of the syntax tree that copies share until one of them changes: a
/// function is decompiled once, and tried in several places.
#[derive(Debug, Clone)]
pub struct Shared<T>(Rc<T>);

impl<T> Shared<T> {
    pub fn new(x: T) -> Self {
        Shared(Rc::new(x))
    }
}

impl<T: Clone> Shared<T> {
    pub fn into_inner(self) -> T {
        Rc::try_unwrap(self.0).unwrap_or_else(|x| (*x).clone())
    }
}

impl<T> Deref for Shared<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: Clone> DerefMut for Shared<T> {
    fn deref_mut(&mut self) -> &mut T {
        Rc::make_mut(&mut self.0)
    }
}

impl<T: PartialEq> PartialEq for Shared<T> {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0) || self.0 == other.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnOp {
    Not,
    BitNot,
    Neg,
    Plus,
    Typeof,
    Delete,
}

impl UnOp {
    pub fn text(self) -> &'static str {
        match self {
            UnOp::Not => "!",
            UnOp::BitNot => "~",
            UnOp::Neg => "-",
            UnOp::Plus => "+",
            UnOp::Typeof => "typeof ",
            UnOp::Delete => "delete ",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Pow,
    Shl,
    Sar,
    Shr,
    Lt,
    Lte,
    Gt,
    Gte,
    Instanceof,
    In,
    Eq,
    Neq,
    StrictEq,
    StrictNeq,
    BitAnd,
    BitXor,
    BitOr,
}

impl BinOp {
    pub fn text(self) -> &'static str {
        use BinOp::*;
        match self {
            Add => "+",
            Sub => "-",
            Mul => "*",
            Div => "/",
            Mod => "%",
            Pow => "**",
            Shl => "<<",
            Sar => ">>",
            Shr => ">>>",
            Lt => "<",
            Lte => "<=",
            Gt => ">",
            Gte => ">=",
            Instanceof => "instanceof",
            In => "in",
            Eq => "==",
            Neq => "!=",
            StrictEq => "===",
            StrictNeq => "!==",
            BitAnd => "&",
            BitXor => "^",
            BitOr => "|",
        }
    }

    pub fn prec(self) -> u8 {
        use BinOp::*;
        match self {
            BitOr => 7,
            BitXor => 8,
            BitAnd => 9,
            Eq | Neq | StrictEq | StrictNeq => 10,
            Lt | Lte | Gt | Gte | Instanceof | In => 11,
            Shl | Sar | Shr => 12,
            Add | Sub => 13,
            Mul | Div | Mod => 14,
            Pow => 15,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogOp {
    And,
    Or,
    Nullish,
}

impl LogOp {
    pub fn text(self) -> &'static str {
        match self {
            LogOp::And => "&&",
            LogOp::Or => "||",
            LogOp::Nullish => "??",
        }
    }
    pub fn prec(self) -> u8 {
        match self {
            LogOp::Nullish => 4,
            LogOp::Or => 5,
            LogOp::And => 6,
        }
    }
}

/// Property key of an object literal, class member or destructuring
/// pattern.
#[derive(Clone, Debug, PartialEq)]
pub enum PropKey {
    /// Named key (printed bare when it is an identifier name).
    Name(JsString),
    Computed(Box<Expr>),
    Private(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MethodKind {
    Method,
    Get,
    Set,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Prop {
    KeyValue(PropKey, Expr),
    /// `{ x }`
    Shorthand(String),
    Method(PropKey, MethodKind, Shared<FuncDef>),
    Spread(Expr),
    /// `__proto__: value`
    Proto(Expr),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FuncStyle {
    Normal,
    Arrow,
    Method,
    Getter,
    Setter,
    ClassConstructor,
}

/// A function: parameters plus body.
#[derive(Clone, Debug, PartialEq)]
pub struct FuncDef {
    pub name: Option<String>,
    pub params: Vec<Param>,
    pub body: Vec<Stmt>,
    pub is_async: bool,
    pub is_generator: bool,
    pub style: FuncStyle,
    /// Its `.name`, if known.
    pub called: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    pub pat: Pattern,
    pub default: Option<Expr>,
    pub rest: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClassMember {
    pub is_static: bool,
    pub key: PropKey,
    pub kind: ClassMemberKind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ClassMemberKind {
    Method(MethodKind, Shared<FuncDef>),
    Field(Option<Expr>),
    /// `static { ... }`
    StaticBlock(Vec<Stmt>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClassDef {
    pub name: Option<String>,
    pub extends: Option<Box<Expr>>,
    pub constructor: Option<Shared<FuncDef>>,
    pub members: Vec<ClassMember>,
}

/// Destructuring pattern / assignment target.
#[derive(Clone, Debug, PartialEq)]
pub enum Pattern {
    /// An identifier or member expression.
    Target(Box<Expr>),
    Array(Vec<Option<PatElem>>, Option<Box<Pattern>>),
    Object(Vec<(PropKey, PatElem)>, Option<Box<Pattern>>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct PatElem {
    pub pat: Pattern,
    pub default: Option<Expr>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Undefined,
    Null,
    Bool(bool),
    Num(f64),
    BigInt(String),
    Str(JsString),
    This,
    Super,
    NewTarget,
    ImportMeta,
    Id(String),
    Template(Vec<JsString>, Vec<Expr>),
    Tagged(Box<Expr>, Vec<JsString>, Vec<Expr>),
    Regex(JsString, String),
    Array(Vec<Option<Expr>>),
    Object(Vec<Prop>),
    Spread(Box<Expr>),
    Func(Shared<FuncDef>),
    Class(Box<ClassDef>),
    Unary(UnOp, Box<Expr>),
    Update {
        inc: bool,
        prefix: bool,
        arg: Box<Expr>,
    },
    Bin(BinOp, Box<Expr>, Box<Expr>),
    Logical(LogOp, Box<Expr>, Box<Expr>),
    /// Assignment; the operator is "" for plain `=`, else the binary or
    /// logical operator text (`+`, `??`, ...).
    Assign(&'static str, Box<Pattern>, Box<Expr>),
    Cond(Box<Expr>, Box<Expr>, Box<Expr>),
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
        optional: bool,
    },
    New(Box<Expr>, Vec<Expr>),
    SuperCall(Vec<Expr>),
    /// `obj.name` (`optional`: `obj?.name`).
    Member {
        obj: Box<Expr>,
        name: JsString,
        optional: bool,
    },
    /// `obj[index]`
    Index {
        obj: Box<Expr>,
        index: Box<Expr>,
        optional: bool,
    },
    /// `obj.#name`
    Private {
        obj: Box<Expr>,
        name: String,
        optional: bool,
    },
    /// `#name in obj`
    PrivateIn(String, Box<Expr>),
    Seq(Vec<Expr>),
    Yield(Option<Box<Expr>>, bool),
    Await(Box<Expr>),
    DynImport(Box<Expr>),
    /// A complete optional chain (parenthesised when used as a base).
    OptChain(Box<Expr>),
    /// Text that could not be decompiled.
    Raw(String),
    /// Decompiler-internal value (stack marker); never printed in valid
    /// output.
    Internal(u32),
}

impl Expr {
    pub fn id(s: impl Into<String>) -> Expr {
        Expr::Id(s.into())
    }
    pub fn str(s: &str) -> Expr {
        Expr::Str(JsString::from_str(s))
    }

    /// True when evaluating the expression cannot have side effects.
    pub fn is_pure(&self) -> bool {
        match self {
            Expr::Undefined
            | Expr::Null
            | Expr::Bool(_)
            | Expr::Num(_)
            | Expr::BigInt(_)
            | Expr::Str(_)
            | Expr::This
            | Expr::Super
            | Expr::NewTarget
            | Expr::ImportMeta
            | Expr::Id(_)
            | Expr::Regex(..)
            | Expr::Func(_) => true,
            Expr::Unary(op, a) => !matches!(op, UnOp::Delete) && a.is_pure(),
            Expr::Bin(BinOp::StrictEq | BinOp::StrictNeq, a, b) => a.is_pure() && b.is_pure(),
            Expr::Template(_, es) => es.iter().all(|e| e.is_pure()),
            Expr::Array(items) => items.iter().all(|e| e.as_ref().map_or(true, |e| e.is_pure())),
            e => e.is_template_object(),
        }
    }

    /// The constant a tagged template passes to its function.
    pub fn is_template_object(&self) -> bool {
        matches!(self, Expr::Tagged(f, ..) if **f == Expr::Raw(TEMPLATE_OBJECT.into()))
    }

    pub fn is_literal(&self) -> bool {
        matches!(self, Expr::Undefined | Expr::Null | Expr::Bool(_) | Expr::Num(_) | Expr::BigInt(_) | Expr::Str(_))
    }
}

/// Stands for the function of a tagged template that is not called yet.
pub const TEMPLATE_OBJECT: &str = "/*template*/";

/// Logical negation with the usual simplifications.  Relational operators
/// are not inverted (NaN makes `!(a < b)` differ from `a >= b`).
pub fn negate(e: Expr) -> Expr {
    match e {
        Expr::Unary(UnOp::Not, inner) if is_boolean(&inner) => *inner,
        Expr::Bin(BinOp::StrictEq, a, b) => Expr::Bin(BinOp::StrictNeq, a, b),
        Expr::Bin(BinOp::StrictNeq, a, b) => Expr::Bin(BinOp::StrictEq, a, b),
        Expr::Bin(BinOp::Eq, a, b) => Expr::Bin(BinOp::Neq, a, b),
        Expr::Bin(BinOp::Neq, a, b) => Expr::Bin(BinOp::Eq, a, b),
        Expr::Bool(b) => Expr::Bool(!b),
        // `![]` (obfuscators): an array literal is always truthy
        Expr::Array(v) if v.is_empty() => Expr::Bool(false),
        Expr::Logical(LogOp::And, a, b) if is_boolean(&a) && is_boolean(&b) => {
            Expr::Logical(LogOp::Or, Box::new(negate(*a)), Box::new(negate(*b)))
        }
        Expr::Logical(LogOp::Or, a, b) if is_boolean(&a) && is_boolean(&b) => {
            Expr::Logical(LogOp::And, Box::new(negate(*a)), Box::new(negate(*b)))
        }
        e => Expr::Unary(UnOp::Not, Box::new(e)),
    }
}

/// `a op b`, computed when both operands are integer literals and the
/// result is an exact integer (obfuscators spell constants as
/// `-1423 * 3 + 2988 + 1281`).
pub fn fold_bin(op: BinOp, a: Expr, b: Expr) -> Expr {
    const SAFE: f64 = 9007199254740991.0;
    let int = |e: &Expr| match e {
        Expr::Num(n) if n.fract() == 0.0 && n.abs() <= SAFE && !(*n == 0.0 && n.is_sign_negative()) => Some(*n),
        _ => None,
    };
    if let (Some(x), Some(y)) = (int(&a), int(&b)) {
        let i32_of = |v: f64| v as i64 as i32;
        let r = match op {
            BinOp::Add => Some(x + y),
            BinOp::Sub => Some(x - y),
            BinOp::Mul => Some(x * y),
            BinOp::Mod if y != 0.0 => Some(x % y),
            BinOp::BitAnd => Some((i32_of(x) & i32_of(y)) as f64),
            BinOp::BitOr => Some((i32_of(x) | i32_of(y)) as f64),
            BinOp::BitXor => Some((i32_of(x) ^ i32_of(y)) as f64),
            BinOp::Shl => Some(i32_of(x).wrapping_shl(i32_of(y) as u32 & 31) as f64),
            BinOp::Sar => Some((i32_of(x) >> (i32_of(y) as u32 & 31)) as f64),
            BinOp::Shr => Some(((i32_of(x) as u32) >> (i32_of(y) as u32 & 31)) as f64),
            _ => None,
        };
        if let Some(r) = r {
            if r.is_finite() && r.abs() <= SAFE && !(r == 0.0 && r.is_sign_negative()) {
                return Expr::Num(r);
            }
        }
    }
    Expr::Bin(op, Box::new(a), Box::new(b))
}

/// True for expressions whose value is always a boolean.
pub fn is_boolean(e: &Expr) -> bool {
    match e {
        Expr::Bool(_) => true,
        Expr::Unary(UnOp::Not, _) | Expr::Unary(UnOp::Delete, _) => true,
        Expr::Bin(op, _, _) => matches!(
            op,
            BinOp::Lt
                | BinOp::Lte
                | BinOp::Gt
                | BinOp::Gte
                | BinOp::Eq
                | BinOp::Neq
                | BinOp::StrictEq
                | BinOp::StrictNeq
                | BinOp::Instanceof
                | BinOp::In
        ),
        Expr::PrivateIn(..) => true,
        Expr::Logical(LogOp::And | LogOp::Or, a, b) => is_boolean(a) && is_boolean(b),
        _ => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeclKind {
    Var,
    Let,
    Const,
}

impl DeclKind {
    pub fn text(self) -> &'static str {
        match self {
            DeclKind::Var => "var",
            DeclKind::Let => "let",
            DeclKind::Const => "const",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SwitchCase {
    pub test: Option<Expr>,
    pub body: Vec<Stmt>,
}

/// Left side of `for (... in/of ...)`.
#[derive(Clone, Debug, PartialEq)]
pub struct ForBinding {
    pub decl: Option<DeclKind>,
    pub pat: Pattern,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ImportSpec {
    /// Imported name (`None` = namespace import, "default" = default).
    pub imported: Option<String>,
    pub local: String,
}

/// `"m" with { type: "json" }`
#[derive(Clone, Debug, PartialEq)]
pub struct ModuleSource {
    pub name: String,
    pub attributes: Vec<(String, JsString)>,
}

/// `a = 1, b` in a declaration.
pub type Declarators = Vec<(Pattern, Option<Expr>)>;

/// What a `for (init; ...; ...)` loop starts with.
#[derive(Clone, Debug, PartialEq)]
pub enum ForInit {
    Decl(DeclKind, Declarators),
    /// `i = 0, n = a.length`
    Expr(Expr),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Stmt {
    Expr(Expr),
    Decl(DeclKind, Declarators),
    Return(Option<Expr>),
    Throw(Expr),
    If(Expr, Vec<Stmt>, Option<Vec<Stmt>>),
    While(Expr, Vec<Stmt>),
    DoWhile(Vec<Stmt>, Expr),
    For(Option<ForInit>, Option<Expr>, Option<Expr>, Vec<Stmt>),
    ForIn(ForBinding, Expr, Vec<Stmt>),
    ForOf(ForBinding, Expr, Vec<Stmt>, bool),
    Break(Option<String>),
    Continue(Option<String>),
    Labeled(String, Box<Stmt>),
    Block(Vec<Stmt>),
    Switch(Expr, Vec<SwitchCase>),
    Try(Vec<Stmt>, Option<(Option<Pattern>, Vec<Stmt>)>, Option<Vec<Stmt>>),
    Func(Shared<FuncDef>),
    Class(Box<ClassDef>),
    Import(ModuleSource, Vec<ImportSpec>),
    /// `export { a as b, ... } [from "m"]`
    ExportNames(Vec<(String, String)>, Option<ModuleSource>),
    /// `export * [as ns] from "m"`
    ExportAll(Option<String>, ModuleSource),
    ExportDefault(Expr),
    Comment(String),
}

impl Stmt {
    /// True when control never falls off the end of the statement.
    pub fn terminates(&self) -> bool {
        match self {
            Stmt::Return(_) | Stmt::Throw(_) | Stmt::Break(_) | Stmt::Continue(_) => true,
            Stmt::If(_, a, Some(b)) => block_terminates(a) && block_terminates(b),
            Stmt::Block(b) => block_terminates(b),
            _ => false,
        }
    }
}

pub fn block_terminates(b: &[Stmt]) -> bool {
    b.last().is_some_and(|s| s.terminates())
}
