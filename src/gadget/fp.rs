//! Floating point as ARM does it: values are passed as their bits, `size`
//! is 16, 32 or 64.  Rounding is to nearest, as programs have it unless they ask
//! otherwise.

/// How the unit is set up.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Mode {
    /// NaNs are passed on.
    Usual,
    /// 32-bit NEON: one kind of NaN, and no numbers too small to be exact.
    Simple,
}

/// Rounding to an integer.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Round {
    Even,
    Up,
    Down,
    Zero,
    Away,
}

/// Bits of the fraction.
fn digits(size: u32) -> u32 {
    match size {
        16 => 10,
        32 => 23,
        _ => 52,
    }
}

fn quiet_bit(size: u32) -> u64 {
    1 << (digits(size) - 1)
}

fn infinity(size: u32) -> u64 {
    sign(size) - (1 << digits(size))
}

fn sign(size: u32) -> u64 {
    1 << (size - 1)
}

pub(super) fn default_nan(size: u32) -> u64 {
    infinity(size) | quiet_bit(size)
}

pub(super) fn abs(a: u64, size: u32) -> u64 {
    a & !sign(size)
}

pub(super) fn neg(a: u64, size: u32) -> u64 {
    a ^ sign(size)
}

pub(super) fn is_nan(a: u64, size: u32) -> bool {
    abs(a, size) > infinity(size)
}

fn signals(a: u64, size: u32) -> bool {
    is_nan(a, size) && a & quiet_bit(size) == 0
}

/// Numbers too small count as zero.
fn flush(a: u64, size: u32, mode: Mode) -> u64 {
    if mode == Mode::Simple && size != 16 && a & infinity(size) == 0 {
        a & sign(size)
    } else {
        a
    }
}

fn value(a: u64, size: u32) -> f64 {
    match size {
        16 => {
            let (e, fraction) = (a >> 10 & 31, (a & 0x3ff) as f64);
            let v = match e {
                0 => fraction * 2f64.powi(-24),
                31 if fraction != 0.0 => f64::NAN,
                31 => f64::INFINITY,
                _ => (fraction + 1024.0) * 2f64.powi(e as i32 - 25),
            };
            if a & sign(16) != 0 {
                -v
            } else {
                v
            }
        }
        32 => f64::from(f32::from_bits(a as u32)),
        _ => f64::from_bits(a),
    }
}

/// The nearest number of `size` bits (not for the payload of a NaN).
fn encode(v: f64, size: u32) -> u64 {
    match size {
        16 => {
            let (s, a) = (v.to_bits() >> 48 & sign(16), v.abs());
            s | if a.is_nan() {
                default_nan(16)
            } else if a >= 65520.0 {
                infinity(16)
            } else if a < 2f64.powi(-14) {
                rounded(a * 2f64.powi(24), Round::Even) as u64
            } else {
                // (the leading one, too, counts for the exponent)
                let e = (a.to_bits() >> 52) as i32 - 1023;
                (((e + 14) as u64) << 10) + rounded(a * 2f64.powi(10 - e), Round::Even) as u64
            }
        }
        32 => u64::from((v as f32).to_bits()),
        _ => v.to_bits(),
    }
}

/// `a + b`, but if it is not exact its last bit is set: rounding it again to
/// 16 bits then gives what rounding once would.
fn sum_odd(a: f64, b: f64) -> f64 {
    let s = a + b;
    if !s.is_finite() {
        return s;
    }
    let part = s - a;
    let lost = (a - (s - part)) + (b - part);
    if lost == 0.0 || s.to_bits() & 1 != 0 {
        s
    } else if (lost > 0.0) == (s > 0.0) {
        f64::from_bits(s.to_bits() + 1)
    } else {
        f64::from_bits(s.to_bits() - 1)
    }
}

/// The NaN that comes out if one goes in.
fn passed_on(v: &[u64], size: u32, mode: Mode) -> Option<u64> {
    let first = v.iter().find(|a| signals(**a, size)).or_else(|| v.iter().find(|a| is_nan(**a, size)))?;
    Some(if mode == Mode::Simple { default_nan(size) } else { first | quiet_bit(size) })
}

fn finish(v: u64, size: u32, mode: Mode) -> u64 {
    if is_nan(v, size) {
        default_nan(size)
    } else {
        flush(v, size, mode)
    }
}

fn apply(size: u32, mode: Mode, v: &[u64], f: impl Fn(&[f32]) -> f32, g: impl Fn(&[f64]) -> f64) -> u64 {
    if let Some(v) = passed_on(v, size, mode) {
        return v;
    }
    let v = v.iter().map(|a| flush(*a, size, mode));
    let r = if size == 32 {
        u64::from(f(&v.map(|a| f32::from_bits(a as u32)).collect::<Vec<_>>()).to_bits())
    } else {
        encode(g(&v.map(|a| value(a, size)).collect::<Vec<_>>()), size)
    };
    finish(r, size, mode)
}

pub(super) fn add(a: u64, b: u64, size: u32, mode: Mode) -> u64 {
    apply(size, mode, &[a, b], |v| v[0] + v[1], |v| v[0] + v[1])
}

pub(super) fn sub(a: u64, b: u64, size: u32, mode: Mode) -> u64 {
    apply(size, mode, &[a, b], |v| v[0] - v[1], |v| v[0] - v[1])
}

pub(super) fn mul(a: u64, b: u64, size: u32, mode: Mode) -> u64 {
    apply(size, mode, &[a, b], |v| v[0] * v[1], |v| v[0] * v[1])
}

pub(super) fn div(a: u64, b: u64, size: u32, mode: Mode) -> u64 {
    apply(size, mode, &[a, b], |v| v[0] / v[1], |v| v[0] / v[1])
}

pub(super) fn sqrt(a: u64, size: u32) -> u64 {
    apply(size, Mode::Usual, &[a], |v| v[0].sqrt(), |v| v[0].sqrt())
}

/// `a + b * c`, rounded once.
pub(super) fn fused(a: u64, b: u64, c: u64, size: u32, mode: Mode) -> u64 {
    // zero times infinity counts before a quiet NaN that would be added
    let (x, y) = (flush(abs(b, size), size, mode), flush(abs(c, size), size, mode));
    let undefined = x == 0 && y == infinity(size) || y == 0 && x == infinity(size);
    if undefined && is_nan(a, size) && !signals(a, size) {
        return default_nan(size);
    }
    let g = |v: &[f64]| if size == 16 { sum_odd(v[0], v[1] * v[2]) } else { v[1].mul_add(v[2], v[0]) };
    apply(size, mode, &[a, b, c], |v| v[1].mul_add(v[2], v[0]), g)
}

/// The same with `b` and `c` of 16 bits, and the others of 32.
pub(super) fn fused_long(a: u64, b: u64, c: u64, mode: Mode) -> u64 {
    if mode == Mode::Usual && !signals(a, 32) {
        if let Some(v) = [b, c].into_iter().find(|v| signals(*v, 16)) {
            return convert(v, 16, 32);
        }
    }
    fused(a, convert(b, 16, 32), convert(c, 16, 32), 32, mode)
}

/// The product, except that zero times infinity is two.
pub(super) fn mul_extended(a: u64, b: u64, size: u32, mode: Mode) -> u64 {
    match undefined_product(a, b, size, mode) {
        true => constant(0, size) | (a ^ b) & sign(size),
        false => mul(a, b, size, mode),
    }
}

/// Zero times infinity.
fn undefined_product(a: u64, b: u64, size: u32, mode: Mode) -> bool {
    let (x, y) = (flush(abs(a, size), size, mode), flush(abs(b, size), size, mode));
    x == 0 && y == infinity(size) || y == 0 && x == infinity(size)
}

/// A step of Newton's method for `1 / x`, or for `1 / sqrt(x)`.
pub(super) fn newton(a: u64, b: u64, root: bool, size: u32, mode: Mode) -> u64 {
    if undefined_product(a, b, size, mode) {
        // two, or one and a half
        return constant(if root { 0x78 } else { 0 }, size);
    }
    if mode == Mode::Simple {
        // (rounded twice)
        let p = mul(a, b, size, mode);
        return if root {
            div(sub(constant(8, size), p, size, mode), constant(0, size), size, mode)
        } else {
            sub(constant(0, size), p, size, mode)
        };
    }
    if let Some(v) = passed_on(&[if is_nan(a, size) { neg(a, size) } else { a }, b], size, mode) {
        return v;
    }
    // (the half is taken first, or a large result would overflow)
    let (k, half) = if root { (1.5, 0.5) } else { (2.0, 1.0) };
    let (a, b) = if abs(a, size) > abs(b, size) { (a, b) } else { (b, a) };
    if size == 16 {
        return encode(sum_odd(k / half, -(value(a, 16) * value(b, 16))) * half, 16);
    }
    if size == 64 {
        let v = |x| f64::from_bits(x);
        (v(a) * half).mul_add(-v(b), k).to_bits()
    } else {
        let v = |x| f32::from_bits(x as u32);
        u64::from((v(a) * half as f32).mul_add(-v(b), k as f32).to_bits())
    }
}

/// Nine bits of `1 / x`, for the nine bits of `x`.
fn estimate(x: u64) -> u64 {
    ((1 << 19) / (2 * x + 1) + 1) >> 1
}

/// The same of `1 / sqrt(x)`.
fn estimate_root(x: u64) -> u64 {
    let x = if x < 256 { 2 * x + 1 } else { ((x >> 1 << 1) + 1) * 2 };
    let b = (512..1024).take_while(|b| x * b * b < 1 << 28).last().unwrap_or(511) + 1;
    b >> 1
}

/// The processor's first guess of `1 / x` or `1 / sqrt(x)`.
pub(super) fn guess(a: u64, root: bool, size: u32, mode: Mode) -> u64 {
    if let Some(v) = passed_on(&[a], size, mode) {
        return v;
    }
    let a = flush(a, size, mode);
    let (s, a) = (a & sign(size), abs(a, size));
    if a == 0 {
        return s | infinity(size);
    }
    if root && s != 0 {
        return default_nan(size);
    }
    if a == infinity(size) {
        return s;
    }
    let bits = digits(size);
    let bias = (infinity(size) >> bits) as i64 / 2;
    // a leading one at `bits`
    let (mut exponent, mut fraction) = ((a >> bits) as i64, a & ((1 << bits) - 1));
    if exponent == 0 {
        let by = i64::from(fraction.leading_zeros()) - (63 - i64::from(bits));
        fraction = fraction << by & ((1 << bits) - 1);
        exponent = 1 - by;
    }
    if root {
        let odd = exponent & 1 != 0;
        let scaled = if odd { 128 | fraction >> (bits - 7) } else { 256 | fraction >> (bits - 8) };
        let e = (3 * bias - 1 - exponent).div_euclid(2) as u64;
        return e << bits | (estimate_root(scaled) & 255) << (bits - 8);
    }
    let e = 2 * bias - 1 - exponent;
    if e > 2 * bias {
        return s | infinity(size);
    }
    let r = (estimate(256 | fraction >> (bits - 8)) & 255) << (bits - 8);
    let r = match e {
        0 => (1 << bits | r) >> 1,
        -1 => (1 << bits | r) >> 2,
        _ => (e as u64) << bits | r,
    };
    s | flush(r, size, mode)
}

/// The same for numbers below one, all of their 32 bits after the point.
pub(super) fn guess_fraction(a: u64, root: bool) -> u64 {
    match (a >> 23, root) {
        (x @ 256.., false) => estimate(x) << 23,
        (x @ 128.., true) => estimate_root(x) << 23,
        _ => 0xffff_ffff,
    }
}

/// `2^-n`, roughly, for `x` around `2^n`.
pub(super) fn exponent_guess(a: u64, size: u32) -> u64 {
    if let Some(v) = passed_on(&[a], size, Mode::Usual) {
        return v;
    }
    let all = infinity(size);
    let e = match a & all {
        0 => all - (all & all.wrapping_neg()),
        e => !e & all,
    };
    a & sign(size) | e
}

/// The larger or the smaller one.  `number`: rather that than a NaN.
pub(super) fn pick(a: u64, b: u64, larger: bool, number: bool, size: u32, mode: Mode) -> u64 {
    if number && !signals(a, size) && !signals(b, size) && is_nan(a, size) != is_nan(b, size) {
        return flush(if is_nan(a, size) { b } else { a }, size, mode);
    }
    if let Some(v) = passed_on(&[a, b], size, mode) {
        return v;
    }
    let (a, b) = (flush(a, size, mode), flush(b, size, mode));
    let (x, y) = (value(a, size), value(b, size));
    if x == y {
        // zeros differ in their signs
        return if larger { a & b } else { a | b };
    }
    if (x > y) == larger {
        a
    } else {
        b
    }
}

/// `None`: not comparable.
pub(super) fn compare(a: u64, b: u64, size: u32, mode: Mode) -> Option<std::cmp::Ordering> {
    value(flush(a, size, mode), size).partial_cmp(&value(flush(b, size, mode), size))
}

/// The flags of a comparison, NZCV.
pub(super) fn flags(a: u64, b: u64, size: u32) -> u32 {
    match compare(a, b, size, Mode::Usual) {
        None => 0b0011,
        Some(std::cmp::Ordering::Equal) => 0b0110,
        Some(std::cmp::Ordering::Less) => 0b1000,
        Some(std::cmp::Ordering::Greater) => 0b0010,
    }
}

fn rounded(v: f64, how: Round) -> f64 {
    match how {
        Round::Up => v.ceil(),
        Round::Down => v.floor(),
        Round::Zero => v.trunc(),
        Round::Away => v.round(),
        Round::Even => {
            let r = v.round();
            if (v - v.trunc()).abs() == 0.5 && r % 2.0 != 0.0 {
                r - v.signum()
            } else {
                r
            }
        }
    }
}

/// To a whole number, still as floating point.
pub(super) fn round(a: u64, how: Round, size: u32, mode: Mode) -> u64 {
    if let Some(v) = passed_on(&[a], size, mode) {
        return v;
    }
    let a = flush(a, size, mode);
    encode(rounded(value(a, size), how).copysign(value(a, size)), size)
}

/// The same, for numbers that go into an integer of `bits` bits; the lowest
/// one of these for all others.
pub(super) fn round_limited(a: u64, how: Round, bits: u32, size: u32) -> u64 {
    let (v, end) = (value(a, size), 2f64.powi(bits as i32 - 1));
    let r = rounded(v, how).copysign(v);
    encode(if (-end..end).contains(&r) { r } else { -end }, size)
}

/// To 32 bits as JavaScript does it, and whether nothing was lost.
pub(super) fn to_int32(a: u64) -> (u32, bool) {
    let v = f64::from_bits(a);
    if !v.is_finite() {
        return (0, false);
    }
    let r = (v.trunc() % 2f64.powi(32)) as i64 as u32;
    (r, f64::from(r as i32) == v && a != sign(64))
}

/// To an integer of `to` bits with `fraction` bits after the point.
pub(super) fn to_integer(a: u64, size: u32, to: u32, unsigned: bool, fraction: u32, how: Round, mode: Mode) -> u64 {
    let v = value(flush(a, size, mode), size) * 2f64.powi(fraction as i32);
    let v = rounded(v, how);
    match (to, unsigned) {
        (16, false) => u64::from(v as i16 as u16),
        (16, true) => u64::from(v as u16),
        (32, false) => u64::from(v as i32 as u32),
        (32, true) => u64::from(v as u32),
        (_, false) => v as i64 as u64,
        (_, true) => v as u64,
    }
}

/// From an integer of `from` bits.
pub(super) fn from_integer(a: u64, from: u32, unsigned: bool, fraction: u32, size: u32) -> u64 {
    let signed = (a << (64 - from)) as i64 >> (64 - from);
    let a = a & u64::MAX >> (64 - from);
    if size == 16 {
        let (minus, v) = if unsigned { (false, a) } else { (signed < 0, signed.unsigned_abs()) };
        // (what is cut off sets the last bit, to round only once)
        let cut = 11u32.saturating_sub(v.leading_zeros());
        let v = (v >> cut | u64::from(v & ((1 << cut) - 1) != 0)) as f64;
        let v = v * 2f64.powi(cut as i32 - fraction as i32);
        return encode(if minus { -v } else { v }, 16);
    }
    if size == 64 {
        let v = if unsigned { a as f64 } else { signed as f64 };
        (v / 2f64.powi(fraction as i32)).to_bits()
    } else {
        let v = if unsigned { a as f32 } else { signed as f32 };
        u64::from(((f64::from(v) / 2f64.powi(fraction as i32)) as f32).to_bits())
    }
}

/// Only one kind of NaN, and nothing too small (32-bit NEON).
pub(super) fn plain(a: u64, size: u32) -> u64 {
    finish(a, size, Mode::Simple)
}

/// To another size.
pub(super) fn convert(a: u64, from: u32, to: u32) -> u64 {
    if is_nan(a, from) {
        // the sign and the upper bits of a NaN are kept
        let payload = (a & (quiet_bit(from) - 1)) << (63 - digits(from)) >> (63 - digits(to));
        let minus = if a & sign(from) != 0 { sign(to) } else { 0 };
        return minus | default_nan(to) | payload;
    }
    encode(value(a, from), to)
}

/// From 64 bits to 32, the last bit set if that is not exact.
pub(super) fn convert_odd(a: u64) -> u64 {
    let (r, v) = (convert(a, 64, 32), f64::from_bits(a));
    let back = value(r, 32);
    if v.is_nan() || back == v {
        r
    } else if back.abs() > v.abs() {
        (r - 1) | 1
    } else {
        r | 1
    }
}

/// The constants of `fmov`.
pub(super) fn constant(imm: u32, size: u32) -> u64 {
    let imm = u64::from(imm);
    let (minus, low, rest) = (imm >> 7, imm >> 6 & 1, imm & 0x3f);
    let bits = digits(size);
    // the first bit of the exponent, then copies of its opposite
    let ones = (sign(size) >> 1) - (1 << (bits + 2));
    minus << (size - 1) | (1 - low) << (size - 2) | (ones * low) | rest << (bits - 4)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAN: u64 = 0x7ff8_0000_0000_0000;

    #[test]
    fn numbers() {
        let b = f64::to_bits;
        assert_eq!(add(b(0.1), b(0.2), 64, Mode::Usual), b(0.1 + 0.2));
        assert_eq!(fused(b(-1.0), b(1.0 + f64::EPSILON), b(1.0), 64, Mode::Usual), b(f64::EPSILON));
        // infinity minus infinity; a quiet NaN goes on with its payload
        assert_eq!(sub(b(f64::INFINITY), b(f64::INFINITY), 64, Mode::Usual), NAN);
        assert_eq!(add(b(1.0), NAN | 5, 64, Mode::Usual), NAN | 5);
        assert_eq!(constant(0x78, 64), b(1.5));
        assert_eq!(convert(u64::from(1.5f32.to_bits()), 32, 64), b(1.5));
    }

    #[test]
    fn whole_numbers() {
        let to = |v: f64, unsigned, how| to_integer(v.to_bits(), 64, 32, unsigned, 0, how, Mode::Usual) as u32;
        assert_eq!(to(2.5, false, Round::Even), 2);
        assert_eq!(to(2.5, false, Round::Away), 3);
        assert_eq!(to(-2.5, false, Round::Down) as i32, -3);
        assert_eq!(to(-2.5, true, Round::Zero), 0);
        assert_eq!(to(1e10, false, Round::Zero), i32::MAX as u32);
        assert_eq!(to(f64::NAN, false, Round::Zero), 0);
        let v = from_integer((1 << 53) + 1, 64, false, 0, 64);
        assert_eq!(v, ((1u64 << 53) as f64).to_bits());
    }

    #[test]
    fn halves() {
        // every one of them, there and back
        for a in (0..0x1_0000).filter(|a| !is_nan(*a, 16)) {
            assert_eq!((encode(value(a, 16), 16), convert(convert(a, 16, 32), 32, 16)), (a, a));
        }
        assert_eq!((encode(1.0, 16), encode(65519.9, 16), encode(65520.0, 16)), (0x3c00, 0x7bff, 0x7c00));
        assert_eq!((encode(2f64.powi(-25), 16), encode(-2f64.powi(-25) * 1.01, 16)), (0, 0x8001));
        // 1 + 2^-11 + 2^-48: rounded once
        assert_eq!(fused(0x3c00, 0x1000, 0x3c00, 16, Mode::Usual), 0x3c00);
        assert_eq!(encode(sum_odd(1.0 + 2f64.powi(-11), 2f64.powi(-60)), 16), 0x3c01);
        assert_eq!(from_integer((1 << 60) + (1 << 49) + 1, 64, true, 60, 16), 0x3c01);
        assert_eq!((constant(0x78, 16), constant(0, 16), constant(0x70, 32)), (0x3e00, 0x4000, 0x3f80_0000));
    }

    #[test]
    fn like_javascript() {
        let to = |v: f64| to_int32(v.to_bits());
        assert_eq!((to(-1.0), to(1.5), to(-0.0)), ((u32::MAX, true), (1, false), (0, false)));
        assert_eq!(
            (to(4294967301.0), to(f64::NAN), to(-4294967301.0)),
            ((5, false), (0, false), (5u32.wrapping_neg(), false))
        );
        assert_eq!(convert_odd((1.0 + 2f64.powi(-40)).to_bits()), 0x3f80_0001);
        assert_eq!(convert_odd(1e300f64.to_bits()), 0x7f7f_ffff);
        assert_eq!(round_limited(3e9f64.to_bits(), Round::Zero, 32, 64), (-2147483648f64).to_bits());
    }
}
