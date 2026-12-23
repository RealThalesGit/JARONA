//! The AES, SHA and polynomial instructions, the same in 32 and 64 bits.

use super::simd::{lane, map, map2, with_lane};

/// `sm3tt1a`, `sm3tt1b`, `sm3tt2a`, `sm3tt2b`; `word`: of the message.
pub(super) fn sm3_round(what: u32, d: u128, n: u128, word: u32) -> u128 {
    let (d, n) = (words(d), words(n));
    let f = match what {
        0 | 2 => d[1] ^ d[2] ^ d[3],
        1 => majority(d[1], d[2], d[3]),
        _ => choose(d[3], d[2], d[1]),
    };
    let sum = f.wrapping_add(d[0]).wrapping_add(word);
    if what < 2 {
        let t = sum.wrapping_add(n[3] ^ d[3].rotate_left(12));
        whole([d[1], d[2].rotate_left(9), d[3], t])
    } else {
        let t = sum.wrapping_add(n[3]);
        whole([d[1], d[2].rotate_left(19), d[3], t ^ t.rotate_left(9) ^ t.rotate_left(17)])
    }
}

/// `sm3ss1`
pub(super) fn sm3ss1(n: u128, m: u128, a: u128) -> u128 {
    let [n, m, a] = [n, m, a].map(|v| words(v)[3]);
    whole([0, 0, 0, n.rotate_left(12).wrapping_add(m).wrapping_add(a).rotate_left(7)])
}

/// `sm3partw1`, `sm3partw2`
pub(super) fn sm3_message(second: bool, d: u128, n: u128, m: u128) -> u128 {
    let mix = |v: u32| v ^ v.rotate_left(15) ^ v.rotate_left(23);
    if second {
        let t = words(n ^ map(m, 32, |x| u64::from((x as u32).rotate_left(7))));
        return d ^ whole(t) ^ whole([0, 0, 0, mix(t[0].rotate_left(15))]);
    }
    let (mut r, m) = (words(d ^ n), words(m));
    for k in 0..4 {
        let next = if k < 3 { m[k + 1] } else { r[0] };
        r[k] = mix(r[k] ^ next.rotate_left(15));
    }
    whole(r)
}

/// The substitution of SM4.
fn substitute_sm4(x: u8) -> u8 {
    let affine = |x: u8| [1, 3, 6, 7].iter().fold(x, |r, k| r ^ x.rotate_left(*k)) ^ 0xd3;
    // the inverse again, in another field
    let times = |a: u8, b: u8| {
        (0..8)
            .rev()
            .fold(0u8, |r, k| r << 1 ^ if r & 0x80 != 0 { 0xf5 } else { 0 } ^ if b >> k & 1 != 0 { a } else { 0 })
    };
    let v = affine(x);
    affine((0..7).fold((1, v), |(r, p), _| (times(r, times(p, p)), times(p, p))).0)
}

/// Four rounds of SM4 (`sm4e`), or of its keys (`sm4ekey`).
pub(super) fn sm4(state: u128, with: u128, keys: bool) -> u128 {
    let mut s = words(state);
    for k in words(with) {
        let v = (s[1] ^ s[2] ^ s[3] ^ k).to_le_bytes().map(substitute_sm4);
        let v = u32::from_le_bytes(v);
        let by: &[u32] = if keys { &[13, 23] } else { &[2, 10, 18, 24] };
        s = [s[1], s[2], s[3], s[0] ^ by.iter().fold(v, |r, k| r ^ v.rotate_left(*k))];
    }
    whole(s)
}

/// `a * b` without carries.
pub(super) fn multiply(a: u64, b: u64) -> u128 {
    (0..64).filter(|k| b >> k & 1 != 0).fold(0, |r, k| r ^ u128::from(a) << k)
}

/// The product of two bytes in the field of AES.
fn times(a: u8, b: u8) -> u8 {
    let (mut a, mut b, mut r) = (a, b, 0);
    while b != 0 {
        if b & 1 != 0 {
            r ^= a;
        }
        a = a << 1 ^ if a & 0x80 != 0 { 0x1b } else { 0 };
        b >>= 1;
    }
    r
}

fn substitute(x: u8) -> u8 {
    // the inverse is the 254th power
    let inverse = (0..7).fold((1, x), |(r, p), _| (times(r, times(p, p)), times(p, p))).0;
    (1..5).fold(inverse, |r, k| r ^ inverse.rotate_left(k)) ^ 0x63
}

fn restore(x: u8) -> u8 {
    let v = x.rotate_left(1) ^ x.rotate_left(3) ^ x.rotate_left(6) ^ 5;
    (0..7).fold((1, v), |(r, p), _| (times(r, times(p, p)), times(p, p))).0
}

/// `aese`, `aesd`: `v` is combined with the key already.
pub(super) fn aes_round(v: u128, decrypt: bool) -> u128 {
    let b = v.to_le_bytes();
    let mut r = [0; 16];
    for (k, r) in r.iter_mut().enumerate() {
        *r = if decrypt { restore(b[(k * 13) % 16]) } else { substitute(b[(k * 5) % 16]) };
    }
    u128::from_le_bytes(r)
}

/// `aesmc`, `aesimc`
pub(super) fn aes_mix(v: u128, decrypt: bool) -> u128 {
    let b = v.to_le_bytes();
    let by = if decrypt { [14, 11, 13, 9] } else { [2, 3, 1, 1] };
    let mut r = [0; 16];
    for (k, r) in r.iter_mut().enumerate() {
        *r = (0..4).fold(0, |x, n| x ^ times(b[k / 4 * 4 + (k + n) % 4], by[n]));
    }
    u128::from_le_bytes(r)
}

fn words(v: u128) -> [u32; 4] {
    [0, 1, 2, 3].map(|k| lane(v, 32, k) as u32)
}

fn whole(w: [u32; 4]) -> u128 {
    w.iter().rev().fold(0, |r, w| r << 32 | u128::from(*w))
}

fn choose(x: u32, y: u32, z: u32) -> u32 {
    (y ^ z) & x ^ z
}

fn majority(x: u32, y: u32, z: u32) -> u32 {
    x & y | (x | y) & z
}

/// `sha1c`, `sha1p`, `sha1m` (0 to 2), `sha1su0`, `sha256h`, `sha256h2`,
/// `sha256su1`
pub(super) fn sha(what: u32, d: u128, n: u128, m: u128) -> Option<u128> {
    let (x, y, w) = (words(d), words(n), words(m));
    Some(match what {
        0..=2 => {
            let (mut x, mut e) = (x, y[0]);
            for w in w {
                let f = match what {
                    0 => choose(x[1], x[2], x[3]),
                    1 => x[1] ^ x[2] ^ x[3],
                    _ => majority(x[1], x[2], x[3]),
                };
                let t = e.wrapping_add(x[0].rotate_left(5)).wrapping_add(f).wrapping_add(w);
                e = x[3];
                x = [t, x[0], x[1].rotate_left(30), x[2]];
            }
            whole(x)
        }
        3 => (d >> 64 | n << 64) ^ d ^ m,
        4 | 5 => {
            let (mut x, mut y) = if what == 4 { (x, y) } else { (y, x) };
            for w in w {
                let s1 = y[0].rotate_right(6) ^ y[0].rotate_right(11) ^ y[0].rotate_right(25);
                let s0 = x[0].rotate_right(2) ^ x[0].rotate_right(13) ^ x[0].rotate_right(22);
                let t = y[3].wrapping_add(s1).wrapping_add(choose(y[0], y[1], y[2])).wrapping_add(w);
                let other = t.wrapping_add(s0).wrapping_add(majority(x[0], x[1], x[2]));
                (x, y) = ([other, x[0], x[1], x[2]], [t.wrapping_add(x[3]), y[0], y[1], y[2]]);
            }
            whole(if what == 4 { x } else { y })
        }
        6 => {
            let t = [y[1], y[2], y[3], w[0]];
            let s = |v: u32| v.rotate_right(17) ^ v.rotate_right(19) ^ v >> 10;
            let mut r = [0; 4];
            for k in 0..4 {
                let last = if k < 2 { w[k + 2] } else { r[k - 2] };
                r[k] = s(last).wrapping_add(x[k]).wrapping_add(t[k]);
            }
            whole(r)
        }
        _ => return None,
    })
}

pub(super) fn sha1h(n: u128) -> u128 {
    u128::from((n as u32).rotate_left(30))
}

pub(super) fn sha1su1(d: u128, n: u128) -> u128 {
    let t = d ^ n >> 32;
    let r = map(t, 32, |x| u64::from((x as u32).rotate_left(1)));
    r ^ u128::from((t as u32).rotate_left(2)) << 96
}

pub(super) fn sha256su0(d: u128, n: u128) -> u128 {
    let next = d >> 32 | n << 96;
    let s = |v: u32| v.rotate_right(7) ^ v.rotate_right(18) ^ v >> 3;
    map2(d, next, 32, |x, y| x.wrapping_add(u64::from(s(y as u32))))
}

/// `sha512h`, `sha512h2`, `sha512su1` (0 to 2), `rax1`, `sha512su0`
pub(super) fn sha512(what: u32, d: u128, n: u128, m: u128) -> Option<u128> {
    let part = |v: u128, k: u32| lane(v, 64, k);
    let turned = |v: u64, by: [u32; 3]| by.iter().fold(0, |r, k| r ^ v.rotate_right(*k));
    let choose = |x: u64, y: u64, z: u64| x & y ^ !x & z;
    let majority = |x: u64, y: u64, z: u64| x & y ^ x & z ^ y & z;
    let both = |low: u64, high: u64| with_lane(u128::from(low), 64, 1, high);
    Some(match what {
        0 => {
            let by = [14, 18, 41];
            let high = turned(part(m, 1), by)
                .wrapping_add(choose(part(m, 1), part(n, 0), part(n, 1)))
                .wrapping_add(part(d, 1));
            let t = high.wrapping_add(part(m, 0));
            let low = turned(t, by).wrapping_add(choose(t, part(m, 1), part(n, 0))).wrapping_add(part(d, 0));
            both(low, high)
        }
        1 => {
            let by = [28, 34, 39];
            let high = turned(part(m, 0), by)
                .wrapping_add(majority(part(n, 0), part(m, 1), part(m, 0)))
                .wrapping_add(part(d, 1));
            let low = turned(high, by).wrapping_add(majority(high, part(m, 0), part(m, 1))).wrapping_add(part(d, 0));
            both(low, high)
        }
        2 => {
            let s = |v: u64| v.rotate_right(19) ^ v.rotate_right(61) ^ v >> 6;
            let one = |k| part(d, k).wrapping_add(part(m, k)).wrapping_add(s(part(n, k)));
            both(one(0), one(1))
        }
        3 => map2(n, m, 64, |x, y| x ^ y.rotate_left(1)),
        4 => {
            let s = |v: u64| v.rotate_right(1) ^ v.rotate_right(8) ^ v >> 7;
            both(part(d, 0).wrapping_add(s(part(d, 1))), part(d, 1).wrapping_add(s(part(n, 0))))
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The example of FIPS 197.
    #[test]
    fn aes() {
        let key = 0x0f0e_0d0c_0b0a_0908_0706_0504_0302_0100u128;
        let text = 0xffee_ddcc_bbaa_9988_7766_5544_3322_1100u128;
        let word = |v: u128, k: u32| (v >> (32 * k)) as u32;
        let mut keys = vec![key];
        let mut round = 1u32;
        for _ in 0..10 {
            let old = keys[keys.len() - 1];
            // (four equal columns: moving the rows changes nothing)
            let last = u128::from(word(old, 3)) * 0x1_0000_0001_0000_0001_0000_0001;
            let mut w = (aes_round(last, false) as u32).rotate_right(8) ^ round;
            round = if round == 0x80 { 0x1b } else { round * 2 };
            keys.push((0..4).fold(0, |v, k| {
                w ^= word(old, k);
                v | u128::from(w) << (32 * k)
            }));
        }
        let mut v = text;
        for k in &keys[..9] {
            v = aes_mix(aes_round(v ^ k, false), false);
        }
        v = aes_round(v ^ keys[9], false) ^ keys[10];
        assert_eq!(v, 0x5ac5_b470_80b7_cdd8_3004_7b6a_d8e0_c469);
        v = aes_round(v ^ keys[10], true) ^ keys[9];
        for k in keys[..9].iter().rev() {
            v = aes_round(aes_mix(v, true), true) ^ k;
        }
        assert_eq!(v, text);
    }

    /// The digest of `abc`.
    #[test]
    fn sha256() {
        // the constants: from the roots of the first primes
        let primes: Vec<u128> = (2..312).filter(|n| (2..*n).all(|k| n % k != 0)).collect();
        let root = |power: u32, n: u128| {
            let (mut low, mut high) = (0u128, 1 << 36);
            while high - low > 1 {
                let half = (low + high) / 2;
                if half.pow(power) <= n << (32 * power) {
                    low = half;
                } else {
                    high = half;
                }
            }
            low as u32
        };
        let four = |w: &[u32]| (0..4).fold(0, |v, k| v | u128::from(w[k]) << (32 * k));
        let start: Vec<u32> = primes[..8].iter().map(|p| root(2, *p)).collect();
        let mut w = [four(&[0x6162_6380, 0, 0, 0]), 0, 0, four(&[0, 0, 0, 24])];
        let (mut a, mut e) = (four(&start), four(&start[4..]));
        for k in primes[..64].chunks(4) {
            let k: Vec<u32> = k.iter().map(|p| root(3, *p)).collect();
            let v: Vec<u32> = (0..4).map(|n| k[n].wrapping_add((w[0] >> (32 * n)) as u32)).collect();
            let old = a;
            a = sha(4, a, e, four(&v)).unwrap();
            e = sha(5, e, old, four(&v)).unwrap();
            let next = sha(6, sha256su0(w[0], w[1]), w[2], w[3]).unwrap();
            w = [w[1], w[2], w[3], next];
        }
        let word = |v: u128, k: usize| (v >> (32 * (k % 4))) as u32;
        let digest: Vec<u32> = (0..8).map(|k| start[k].wrapping_add(word(if k < 4 { a } else { e }, k))).collect();
        assert_eq!(digest[..4], [0xba78_16bf, 0x8f01_cfea, 0x4141_40de, 0x5dae_2223]);
        assert_eq!(digest[4..], [0xb003_61a3, 0x9617_7a9c, 0xb410_ff61, 0xf200_15ad]);
    }

    #[test]
    fn product_without_carries() {
        assert_eq!(multiply(0b1011, 0b110), 0b11_1010);
        assert_eq!(multiply(1 << 63, 1 << 63), 1 << 126);
    }
}
