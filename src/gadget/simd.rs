//! The integer vector operations both ARM encodings share.  Compilers turn
//! plain loops over the characters of a string into these.
//!
//! A vector is a `u128`; `size` is the width of its lanes in bits.  Vectors
//! of 64 bits are the low half, and the caller drops the rest.

use super::crypto::multiply;
use super::fp::{self, Mode};

fn mask(size: u32) -> u64 {
    u64::MAX >> (64 - size)
}

pub(super) fn signed(v: u64, size: u32) -> i64 {
    (v << (64 - size)) as i64 >> (64 - size)
}

pub(super) fn lane(v: u128, size: u32, k: u32) -> u64 {
    (v >> (k * size)) as u64 & mask(size)
}

pub(super) fn with_lane(v: u128, size: u32, k: u32, x: u64) -> u128 {
    let m = u128::from(mask(size)) << (k * size);
    v & !m | u128::from(x & mask(size)) << (k * size)
}

pub(super) fn build(size: u32, f: impl Fn(u32) -> u64) -> u128 {
    (0..128 / size).fold(0, |v, k| v | u128::from(f(k) & mask(size)) << (k * size))
}

pub(super) fn repeat(v: u64, size: u32) -> u128 {
    build(size, |_| v)
}

pub(super) fn map(a: u128, size: u32, f: impl Fn(u64) -> u64) -> u128 {
    build(size, |k| f(lane(a, size, k)))
}

pub(super) fn map2(a: u128, b: u128, size: u32, f: impl Fn(u64, u64) -> u64) -> u128 {
    build(size, |k| f(lane(a, size, k), lane(b, size, k)))
}

fn all(v: bool) -> u64 {
    if v {
        u64::MAX
    } else {
        0
    }
}

/// Shift left by a signed amount.
fn shift(v: u64, by: u64, size: u32, keep_sign: bool) -> u64 {
    let by = i32::from(by as u8 as i8);
    match by.unsigned_abs() {
        n if by >= 0 && n < size => v << n,
        n if by < 0 && keep_sign => (signed(v, size) >> n.min(63)) as u64,
        n if by < 0 && n < size => v >> n,
        _ => 0,
    }
}

/// Two vectors of the same shape: `what` is the operation of the ARM64
/// encoding, `u` its variant, `code` the lane size field, `d` the old result.
pub(super) fn same(what: u32, u: bool, code: u32, a: u128, b: u128, d: u128) -> Option<u128> {
    let size = 8 << code;
    if what == 3 {
        return Some(match (u, code) {
            (false, 0) => a & b,
            (false, 1) => a & !b,
            (false, 2) => a | b,
            (false, _) => a | !b,
            (true, 0) => a ^ b,
            (true, 1) => d & a | !d & b,
            (true, 2) => d & !b | a & b,
            (true, _) => d & b | a & !b,
        });
    }
    let order = |x: u64, y: u64| if u { x.cmp(&y) } else { signed(x, size).cmp(&signed(y, size)) };
    let long = size == 64;
    let apart = |x: u64, y: u64| if order(x, y).is_ge() { x.wrapping_sub(y) } else { y.wrapping_sub(x) };
    // sums and differences halved: they need one bit more
    let half = |b: u128, sign: i64, more: i64| {
        let whole = |x: u64| if u { x as i64 } else { signed(x, size) };
        map2(a, b, size, |x, y| ((whole(x) + sign * whole(y) + more) >> 1) as u64)
    };
    let limit = |v: i128| clamp(v, size, u);
    let number = |x: u64| if u { i128::from(x) } else { i128::from(signed(x, size)) };
    Some(match (what, u) {
        (1, _) => map2(a, b, size, |x, y| limit(number(x) + number(y))),
        (5, _) => map2(a, b, size, |x, y| limit(number(x) - number(y))),
        (9..=11, _) => map2(a, b, size, |x, y| {
            // by a signed amount: saturating (1), rounded (2)
            let by = i32::from(y as u8 as i8);
            let v = if by >= 0 {
                match by as u32 {
                    n if n < size => number(x) << n,
                    _ if number(x) == 0 => 0,
                    _ => number(x).signum() << 100,
                }
            } else {
                let n = by.unsigned_abs().min(100);
                let round = if what > 9 { 1 << (n - 1) } else { 0 };
                (number(x) + round) >> n
            };
            if what & 1 != 0 {
                limit(v)
            } else {
                v as u64
            }
        }),
        (22, _) if code == 1 || code == 2 => map2(a, b, size, |x, y| {
            let p = 2 * i128::from(signed(x, size)) * i128::from(signed(y, size));
            clamp((p + if u { 1 << (size - 1) } else { 0 }) >> size, size, false)
        }),
        (19, true) if code == 0 => map2(a, b, 8, |x, y| multiply(x, y) as u64),
        (0, _) if !long => half(b, 1, 0),
        (2, _) if !long => half(b, 1, 1),
        (4, _) if !long => half(b, -1, 0),
        (6, _) => map2(a, b, size, |x, y| all(order(x, y).is_gt())),
        (7, _) => map2(a, b, size, |x, y| all(order(x, y).is_ge())),
        (8, _) => map2(a, b, size, |x, y| shift(x, y, size, !u)),
        (12, _) if !long => map2(a, b, size, |x, y| if order(x, y).is_ge() { x } else { y }),
        (13, _) if !long => map2(a, b, size, |x, y| if order(x, y).is_ge() { y } else { x }),
        (14, _) if !long => map2(a, b, size, apart),
        (15, _) if !long => map2(d, map2(a, b, size, apart), size, u64::wrapping_add),
        (16, false) => map2(a, b, size, u64::wrapping_add),
        (16, true) => map2(a, b, size, u64::wrapping_sub),
        (17, false) => map2(a, b, size, |x, y| all(x & y != 0)),
        (17, true) => map2(a, b, size, |x, y| all(x == y)),
        (18, _) if !long => {
            let p = map2(a, b, size, u64::wrapping_mul);
            map2(d, p, size, if u { u64::wrapping_sub } else { u64::wrapping_add })
        }
        (19, false) if !long => map2(a, b, size, u64::wrapping_mul),
        _ => return None,
    })
}

/// `v` in `size` bits, or what comes closest.
pub(super) fn clamp(v: i128, size: u32, unsigned: bool) -> u64 {
    let (low, high) =
        if unsigned { (0, (1i128 << size) - 1) } else { (-(1i128 << (size - 1)), (1i128 << (size - 1)) - 1) };
    v.clamp(low, high) as u64
}

/// Neighbours combined: first those of `a`, then those of `b`, each `width`
/// bits wide.
pub(super) fn pairs(a: u128, b: u128, size: u32, width: u32) -> (u128, u128) {
    let half = width / size / 2;
    let side = |odd: u32| {
        build(size, |k| {
            let k = k % (2 * half);
            lane(if k < half { a } else { b }, size, 2 * (k % half) + odd)
        })
    };
    (side(0), side(1))
}

/// Floating point, three of the same shape.  `None` also for the rest.
pub(super) fn same_float(
    what: u32,
    u: bool,
    other: bool,
    size: u32,
    v: [u128; 3],
    width: u32,
    mode: Mode,
) -> Option<u128> {
    let [mut a, mut b, d] = v;
    if u && matches!((what, other), (24 | 30, _) | (26, false)) {
        (a, b) = pairs(a, b, size, width);
    }
    let two = |f: &dyn Fn(u64, u64) -> u64| map2(a, b, size, f);
    let order = |x: u64, y: u64| fp::compare(x, y, size, mode);
    let strip = |x: u64| if what == 29 { fp::abs(x, size) } else { x };
    Some(match (what, u, other) {
        (24, _, less) => two(&|x, y| fp::pick(x, y, !less, true, size, mode)),
        (30, _, less) => two(&|x, y| fp::pick(x, y, !less, false, size, mode)),
        (25, false, less) => {
            map3(d, a, b, size, |d, x, y| fp::fused(d, if less { fp::neg(x, size) } else { x }, y, size, mode))
        }
        (26, false, true) => two(&|x, y| fp::sub(x, y, size, mode)),
        (26, _, false) => two(&|x, y| fp::add(x, y, size, mode)),
        (26, true, true) => two(&|x, y| fp::abs(fp::sub(x, y, size, mode), size)),
        (27, true, false) => two(&|x, y| fp::mul(x, y, size, mode)),
        // (32 bits: rounded twice)
        (27, false, less) if mode == Mode::Simple => map3(d, a, b, size, |d, x, y| {
            let p = fp::mul(x, y, size, mode);
            fp::add(d, if less { fp::neg(p, size) } else { p }, size, mode)
        }),
        (27, false, false) => two(&|x, y| fp::mul_extended(x, y, size, mode)),
        (31, false, root) => two(&|x, y| fp::newton(x, y, root, size, mode)),
        (31, true, less) if mode == Mode::Simple => two(&|x, y| fp::pick(x, y, !less, true, size, mode)),
        (28, false, false) => two(&|x, y| all(order(x, y).is_some_and(|o| o.is_eq()))),
        (28 | 29, true, false) => two(&|x, y| all(order(strip(x), strip(y)).is_some_and(|o| o.is_ge()))),
        (28 | 29, true, true) => two(&|x, y| all(order(strip(x), strip(y)).is_some_and(|o| o.is_gt()))),
        (31, true, false) if mode == Mode::Usual => two(&|x, y| fp::div(x, y, size, mode)),
        _ => return None,
    })
}

/// Twice the products, their upper halves added to `d`.
pub(super) fn add_upper(d: u128, a: u128, b: u128, size: u32, subtract: bool) -> u128 {
    map3(d, a, b, size, |d, x, y| {
        let [d, x, y] = [d, x, y].map(|v| i128::from(signed(v, size)));
        let p = if subtract { -2 * x * y } else { 2 * x * y };
        clamp(((d << size) + p + (1 << (size - 1))) >> size, size, false)
    })
}

/// The products of four bytes each, added to `d`.
pub(super) fn dot(d: u128, a: u128, b: u128, u: bool) -> u128 {
    let number = |v: u128, k: u32| {
        let x = lane(v, 8, k);
        if u {
            x as i64
        } else {
            signed(x, 8)
        }
    };
    build(32, |k| {
        let sum: i64 = (4 * k..4 * k + 4).map(|k| number(a, k) * number(b, k)).sum();
        lane(d, 32, k).wrapping_add(sum as u64) & 0xffff_ffff
    })
}

/// The same with signed bytes in one of the two only: `u` for `a`.
pub(super) fn dot_mixed(d: u128, a: u128, b: u128, u: bool) -> u128 {
    let (x, y) = if u { (a, b) } else { (b, a) };
    build(32, |k| {
        let sum: i64 = (4 * k..4 * k + 4).map(|k| lane(x, 8, k) as i64 * signed(lane(y, 8, k), 8)).sum();
        lane(d, 32, k).wrapping_add(sum as u64) & 0xffff_ffff
    })
}

/// Products of matrices of bytes, two rows of eight, added to `d`.
pub(super) fn matrix(d: u128, a: u128, b: u128, u: [bool; 2]) -> u128 {
    let number = |v: u128, k: u32, u: bool| if u { lane(v, 8, k) as i64 } else { signed(lane(v, 8, k), 8) };
    build(32, |k| {
        let (row, column) = (k / 2 * 8, k % 2 * 8);
        let sum: i64 = (0..8).map(|k| number(a, row + k, u[0]) * number(b, column + k, u[1])).sum();
        lane(d, 32, k).wrapping_add(sum as u64) & 0xffff_ffff
    })
}

/// Products of the 16-bit lanes in the lower half, added to 32-bit ones.
pub(super) fn fused_long(d: u128, a: u128, b: u128, minus: bool, mode: Mode) -> u128 {
    build(32, |k| {
        let x = lane(a, 16, k);
        fp::fused_long(lane(d, 32, k), if minus { fp::neg(x, 16) } else { x }, lane(b, 16, k), mode)
    })
}

/// Complex numbers: a part of `d + a * b`, `turn` quarters of a turn.
pub(super) fn complex(d: u128, a: u128, b: u128, turn: u32, size: u32, mode: Mode) -> u128 {
    build(size, |k| {
        let (first, upper) = (k & !1, k & 1);
        let x = lane(a, size, first + (turn & 1));
        let y = lane(b, size, first + (upper ^ (turn & 1)));
        let minus = if upper == 0 { matches!(turn, 1 | 2) } else { turn > 1 };
        fp::fused(lane(d, size, k), x, if minus { fp::neg(y, size) } else { y }, size, mode)
    })
}

/// `a + b` after a quarter of a turn, or three.
pub(super) fn complex_add(a: u128, b: u128, three: bool, size: u32, mode: Mode) -> u128 {
    build(size, |k| {
        let y = lane(b, size, k ^ 1);
        let y = if (k & 1 == 0) != three { fp::neg(y, size) } else { y };
        fp::add(lane(a, size, k), y, size, mode)
    })
}

fn map3(a: u128, b: u128, c: u128, size: u32, f: impl Fn(u64, u64, u64) -> u64) -> u128 {
    build(size, |k| f(lane(a, size, k), lane(b, size, k), lane(c, size, k)))
}

/// Sums of neighbours: first those of `a`, then those of `b`, each `width`
/// bits wide.
pub(super) fn add_pairs(a: u128, b: u128, size: u32, width: u32) -> u128 {
    let half = width / size / 2;
    build(size, |k| {
        let (v, k) = if k % (2 * half) < half { (a, k % half) } else { (b, k % half) };
        lane(v, size, 2 * k).wrapping_add(lane(v, size, 2 * k + 1))
    })
}

/// Neighbours added into lanes twice as wide.
pub(super) fn add_pairs_long(a: u128, size: u32, u: bool) -> u128 {
    build(2 * size, |k| {
        let x = |k| if u { lane(a, size, k) } else { signed(lane(a, size, k), size) as u64 };
        x(2 * k).wrapping_add(x(2 * k + 1))
    })
}

/// Lanes of twice `size` saturated to `size`; the source may be signed when
/// the result is not.
pub(super) fn narrow_limited(v: u128, size: u32, from_signed: bool, unsigned: bool) -> u64 {
    let number = |x: u64| if from_signed { i128::from(signed(x, 2 * size)) } else { i128::from(x) };
    narrow(map(v, 2 * size, |x| clamp(number(x), size, unsigned)), size)
}

/// Leading bits equal to the sign, which does not count.
pub(super) fn leading_signs(v: u128, size: u32) -> u128 {
    map(v, size, |x| {
        let x = signed(x, size);
        u64::from((x ^ x >> 63).leading_zeros() + size - 65)
    })
}

/// Structures of `kinds` elements each (`ld2` to `ld4`), taken apart or put
/// together: calls `one(register, lane, position)` for every element.
pub(super) fn structures(kinds: usize, lanes: u32, mut one: impl FnMut(usize, u32, u64) -> Option<()>) -> Option<()> {
    let mut at = 0;
    for k in 0..lanes {
        for register in 0..kinds {
            one(register, k, at)?;
            at += 1;
        }
    }
    Some(())
}

/// The upper halves of the lanes of a sum or a difference; `size` is that of
/// the result.
pub(super) fn upper_halves(a: u128, b: u128, size: u32, subtract: bool, round: bool) -> u64 {
    let more = if round { 1 << (size - 1) } else { 0 };
    let sum = |x: u64, y: u64| if subtract { x.wrapping_sub(y) } else { x.wrapping_add(y) };
    let v = map2(a, b, 2 * size, |x, y| sum(x, y).wrapping_add(more));
    narrow(map(v, 2 * size, |x| x >> size), size)
}

/// Lanes made twice as wide.
pub(super) fn widen(v: u64, size: u32, keep_sign: bool) -> u128 {
    build(2 * size, |k| {
        let x = lane(u128::from(v), size, k);
        if keep_sign {
            signed(x, size) as u64
        } else {
            x
        }
    })
}

/// The low half of every lane; `size` is that of the result.
pub(super) fn narrow(v: u128, size: u32) -> u64 {
    (0..64 / size).fold(0, |r, k| r | (lane(v, 2 * size, k) & mask(size)) << (k * size))
}

/// Halves combined into a whole: `what` as in ARM64.  `a` and `b` are the
/// vectors, of which the upper half is used if `upper`.
pub(super) fn long(what: u32, u: bool, code: u32, a: u128, b: u128, d: u128, upper: bool) -> Option<u128> {
    if code == 3 {
        return None;
    }
    let size = 8 << code;
    let half = |v: u128| widen(if upper { (v >> 64) as u64 } else { v as u64 }, size, !u);
    let wide = 2 * size;
    let product = || map2(half(a), half(b), wide, u64::wrapping_mul);
    Some(match what {
        0 => map2(half(a), half(b), wide, u64::wrapping_add),
        5 | 7 => {
            let apart = map2(half(a), half(b), wide, |x, y| signed(x, wide).abs_diff(signed(y, wide)));
            if what == 5 {
                map2(d, apart, wide, u64::wrapping_add)
            } else {
                apart
            }
        }
        // twice the product, saturated
        9 | 11 | 13 if !u && code > 0 => {
            let twice = map2(half(a), half(b), wide, |x, y| {
                clamp(2 * i128::from(signed(x, wide)) * i128::from(signed(y, wide)), wide, false)
            });
            let whole = |x: u64| i128::from(signed(x, wide));
            match what {
                9 => map2(d, twice, wide, |x, y| clamp(whole(x) + whole(y), wide, false)),
                11 => map2(d, twice, wide, |x, y| clamp(whole(x) - whole(y), wide, false)),
                _ => twice,
            }
        }
        14 if !u && code == 0 => {
            let half = |v: u128| widen(if upper { (v >> 64) as u64 } else { v as u64 }, 8, false);
            map2(half(a), half(b), 16, |x, y| multiply(x, y) as u64)
        }
        1 => map2(a, half(b), wide, u64::wrapping_add),
        2 => map2(half(a), half(b), wide, u64::wrapping_sub),
        3 => map2(a, half(b), wide, u64::wrapping_sub),
        8 => map2(d, product(), wide, u64::wrapping_add),
        10 => map2(d, product(), wide, u64::wrapping_sub),
        12 => product(),
        _ => return None,
    })
}

/// A shift by the constant `imm` (lane size and amount in one).
pub(super) enum Shifted {
    Whole(u128),
    Narrow(u64),
}

pub(super) fn shift_by(what: u32, u: bool, imm: u32, a: u128, d: u128, upper: bool) -> Option<Shifted> {
    let size = 8 << (imm >> 3).checked_ilog2()?;
    let (left, right) = (imm - size, 2 * size - imm);
    let down = |x: u64| {
        if u {
            x.checked_shr(right).unwrap_or(0)
        } else {
            (signed(x, size) >> right.min(63)) as u64
        }
    };
    let last = |x: u64| x >> (right - 1) & 1;
    Some(Shifted::Whole(match (what, u) {
        (4, _) => map(a, size, |x| down(x).wrapping_add(last(x))),
        (6, _) => map2(a, d, size, |x, y| down(x).wrapping_add(last(x)).wrapping_add(y)),
        (17, false) if size < 64 => {
            return Some(Shifted::Narrow(narrow(map(a, 2 * size, |x| (x >> right) + (x >> (right - 1) & 1)), size)))
        }
        (0, _) => map(a, size, down),
        (2, _) => map2(a, d, size, |x, y| down(x).wrapping_add(y)),
        (8, true) => {
            let m = mask(size).checked_shr(right).unwrap_or(0);
            map2(a, d, size, |x, y| x.checked_shr(right).unwrap_or(0) | y & !m)
        }
        (10, false) => map(a, size, |x| x << left),
        (10, true) => map2(a, d, size, |x, y| x << left | y & !(u64::MAX << left)),
        (16, false) if size < 64 => return Some(Shifted::Narrow(narrow(map(a, 2 * size, |x| x >> right), size))),
        // saturated: to unsigned, plain, and with half the size
        (12, true) => map(a, size, |x| clamp(i128::from(signed(x, size)) << left, size, true)),
        (14, _) => {
            map(a, size, |x| clamp(if u { i128::from(x) } else { i128::from(signed(x, size)) } << left, size, u))
        }
        (16..=19, _) if size < 64 => {
            let v = map(a, 2 * size, |x| {
                let x = if u && what > 17 { i128::from(x) } else { i128::from(signed(x, 2 * size)) };
                clamp((x + if what & 1 != 0 { 1 << (right - 1) } else { 0 }) >> right, size, u)
            });
            return Some(Shifted::Narrow(narrow(v, size)));
        }
        (20, _) if size < 64 => {
            let half = if upper { (a >> 64) as u64 } else { a as u64 };
            map(widen(half, size, !u), 2 * size, |x| x << left)
        }
        _ => return None,
    }))
}

/// The constants of `movi` and its kin: the vector, and what to do with it.
pub(super) enum Constant {
    Move(u128),
    Or(u128),
    Clear(u128),
}

pub(super) fn constant(cmode: u32, op: bool, imm: u32) -> Option<Constant> {
    let imm = u64::from(imm);
    let or = cmode & 1 != 0;
    let v = match cmode >> 1 {
        k @ 0..=3 => repeat(imm << (8 * k), 32),
        k @ (4 | 5) => repeat(imm << (8 * (k - 4)), 16),
        // ones shifted in
        6 => {
            let v = repeat(if or { imm << 16 | 0xffff } else { imm << 8 | 0xff }, 32);
            return Some(Constant::Move(if op { !v } else { v }));
        }
        // floating point
        _ if or => {
            let size = if op { 64 } else { 32 };
            return Some(Constant::Move(repeat(fp::constant(imm as u32, size), size)));
        }
        _ if op => {
            return Some(Constant::Move(repeat((0..8).fold(0, |v, k| v | ((imm >> k & 1) * 0xff) << (8 * k)), 64)))
        }
        _ => return Some(Constant::Move(repeat(imm, 8))),
    };
    Some(match (or, op) {
        (false, false) => Constant::Move(v),
        (false, true) => Constant::Move(!v),
        (true, false) => Constant::Or(v),
        (true, true) => Constant::Clear(v),
    })
}

/// Lanes of `size` in reverse order within groups of `group` bits.
pub(super) fn reverse(v: u128, size: u32, group: u32) -> u128 {
    build(size, |k| lane(v, size, k ^ (group / size - 1)))
}

pub(super) fn leading_zeros(v: u128, size: u32) -> u128 {
    map(v, size, |x| u64::from(x.leading_zeros() + size - 64))
}

pub(super) fn count_ones(v: u128) -> u128 {
    map(v, 8, |x| u64::from(x.count_ones()))
}

/// Interleave, take apart or transpose two vectors of `width` bits.  `what`:
/// 1 uzp, 2 trn, 3 zip; `second`: the second half of the outcome.
pub(super) fn permute(what: u32, second: bool, a: u128, b: u128, size: u32, width: u32) -> Option<u128> {
    let n = width / size;
    let part = u32::from(second);
    if !(1..=3).contains(&what) || n < 2 {
        return None;
    }
    Some(build(size, |k| {
        let k = k % n;
        let (v, k) = match what {
            1 => (if k < n / 2 { a } else { b }, 2 * (k % (n / 2)) + part),
            2 => (if k & 1 == 0 { a } else { b }, (k & !1) + part),
            _ => (if k & 1 == 0 { a } else { b }, k / 2 + part * n / 2),
        };
        lane(v, size, k)
    }))
}

/// Bytes `from` onwards of `a` followed by `b`, each `width` bits.
pub(super) fn extract(a: u128, b: u128, from: u32, width: u32) -> u128 {
    let n = width / 8;
    build(8, |k| {
        let k = k % n + from;
        if k < n {
            lane(a, 8, k)
        } else {
            lane(b, 8, (k - n) % n)
        }
    })
}

/// Bytes picked from `table` by `index`; those out of range come from `other`.
pub(super) fn look_up(table: &[u8], index: u128, other: u128) -> u128 {
    build(8, |k| table.get(lane(index, 8, k) as usize).map_or(lane(other, 8, k), |&b| u64::from(b)))
}
