//! JavaScript `Number::toString(10)` formatting.

/// Format a double exactly like JavaScript does: the shortest digit string
/// that reads back as the same value, laid out with the ECMAScript rules for
/// choosing between plain and exponential notation.
pub fn js_number(d: f64) -> String {
    if d.is_nan() {
        return "NaN".into();
    }
    if d.is_infinite() {
        return if d < 0.0 { "-Infinity".into() } else { "Infinity".into() };
    }
    if d == 0.0 {
        return "0".into();
    }
    let neg = d < 0.0;
    // Rust's exponent formatting yields the shortest round-trip digits.
    let e = format!("{:e}", d.abs());
    let (mant, exp) = e.split_once('e').unwrap();
    let digits: String = mant.chars().filter(|c| *c != '.').collect();
    let exp10: i32 = exp.parse().unwrap();
    let k = digits.len() as i32;
    let n = exp10 + 1;

    let body = if k <= n && n <= 21 {
        let mut s = digits.clone();
        s.extend(std::iter::repeat('0').take((n - k) as usize));
        s
    } else if 0 < n && n <= 21 {
        format!("{}.{}", &digits[..n as usize], &digits[n as usize..])
    } else if -6 < n && n <= 0 {
        format!("0.{}{}", "0".repeat((-n) as usize), digits)
    } else {
        let sign = if n - 1 < 0 { '-' } else { '+' };
        if k == 1 {
            format!("{}e{}{}", digits, sign, (n - 1).abs())
        } else {
            format!("{}.{}e{}{}", &digits[..1], &digits[1..], sign, (n - 1).abs())
        }
    };
    if neg {
        format!("-{body}")
    } else {
        body
    }
}

#[cfg(test)]
mod tests {
    use super::js_number;

    #[test]
    fn formats_like_javascript() {
        assert_eq!(js_number(0.1 + 0.2), "0.30000000000000004");
        assert_eq!(js_number(1e21), "1e+21");
        assert_eq!(js_number(1e20), "100000000000000000000");
        assert_eq!(js_number(1.5e-7), "1.5e-7");
        assert_eq!(js_number(0.000001), "0.000001");
        assert_eq!(js_number(-2.5), "-2.5");
        assert_eq!(js_number(123.0), "123");
        assert_eq!(js_number(f64::NAN), "NaN");
        assert_eq!(js_number(-f64::INFINITY), "-Infinity");
        assert_eq!(js_number(5e-324), "5e-324");
        assert_eq!(js_number(1.7976931348623157e308), "1.7976931348623157e+308");
    }
}
