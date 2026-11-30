//! Floating-point helpers for `no_std` (core lacks libm): floor, powers,
//! exp/log, trigonometry, and C-style `%e`/`%f`/`%g` formatting.

use alloc::format;
use alloc::string::String;

pub fn floor(x: f64) -> f64 {
    if !x.is_finite() || x.abs() >= 4.5e15 {
        return x;
    }
    let t = x as i64 as f64;
    if t > x {
        t - 1.0
    } else {
        t
    }
}

pub fn ceil(x: f64) -> f64 {
    -floor(-x)
}

pub fn trunc(x: f64) -> f64 {
    if x < 0.0 {
        ceil(x)
    } else {
        floor(x)
    }
}

pub fn fmod(a: f64, b: f64) -> f64 {
    if b == 0.0 {
        return f64::NAN;
    }
    a - b * trunc(a / b)
}

pub fn sqrt(x: f64) -> f64 {
    if x < 0.0 {
        return f64::NAN;
    }
    if x == 0.0 || !x.is_finite() {
        return x;
    }
    let mut g = if x > 1.0 { x / 2.0 } else { 1.0 };
    for _ in 0..200 {
        let n = 0.5 * (g + x / g);
        if (n - g).abs() <= 1e-15 * n {
            return n;
        }
        g = n;
    }
    g
}

const LN2: f64 = core::f64::consts::LN_2;

pub fn exp(x: f64) -> f64 {
    if x.is_nan() {
        return x;
    }
    if x > 709.0 {
        return f64::INFINITY;
    }
    if x < -745.0 {
        return 0.0;
    }
    // x = k*ln2 + r, |r| <= ln2/2
    let k = floor(x / LN2 + 0.5);
    let r = x - k * LN2;
    let mut term = 1.0;
    let mut sum = 1.0;
    for i in 1..30 {
        term *= r / i as f64;
        sum += term;
    }
    sum * powi(2.0, k as i32)
}

pub fn powi(mut b: f64, e: i32) -> f64 {
    let mut n = e.unsigned_abs();
    let mut r = 1.0;
    while n > 0 {
        if n & 1 == 1 {
            r *= b;
        }
        b *= b;
        n >>= 1;
    }
    if e < 0 {
        1.0 / r
    } else {
        r
    }
}

pub fn ln(x: f64) -> f64 {
    if x < 0.0 || x.is_nan() {
        return f64::NAN;
    }
    if x == 0.0 {
        return f64::NEG_INFINITY;
    }
    if !x.is_finite() {
        return x;
    }
    // x = m * 2^e with m in [1, 2)
    let bits = x.to_bits();
    let mut e = ((bits >> 52) & 0x7ff) as i32 - 1023;
    let mut m = f64::from_bits((bits & 0x000f_ffff_ffff_ffff) | 0x3ff0_0000_0000_0000);
    if e == -1023 {
        // subnormal
        return ln(x * powi(2.0, 60)) - 60.0 * LN2;
    }
    if m > core::f64::consts::SQRT_2 {
        m /= 2.0;
        e += 1;
    }
    // ln(m) = 2 atanh((m-1)/(m+1))
    let y = (m - 1.0) / (m + 1.0);
    let y2 = y * y;
    let mut term = y;
    let mut sum = 0.0;
    let mut k = 1.0;
    for _ in 0..40 {
        sum += term / k;
        term *= y2;
        k += 2.0;
    }
    2.0 * sum + e as f64 * LN2
}

pub fn pow(b: f64, e: f64) -> f64 {
    if e == trunc(e) && e.abs() < 1e9 {
        return powi(b, e as i32);
    }
    if b < 0.0 {
        return f64::NAN;
    }
    exp(e * ln(b))
}

pub fn log10(x: f64) -> f64 {
    ln(x) / core::f64::consts::LN_10
}

const PI: f64 = core::f64::consts::PI;

fn reduce(x: f64) -> f64 {
    let two_pi = 2.0 * PI;
    let mut r = fmod(x, two_pi);
    if r > PI {
        r -= two_pi;
    } else if r < -PI {
        r += two_pi;
    }
    r
}

pub fn sin(x: f64) -> f64 {
    let x = reduce(x);
    let mut term = x;
    let mut sum = x;
    for i in 1..25 {
        term *= -x * x / ((2 * i) as f64 * (2 * i + 1) as f64);
        sum += term;
    }
    sum
}

pub fn cos(x: f64) -> f64 {
    sin(x + PI / 2.0)
}

pub fn atan(x: f64) -> f64 {
    if x.is_nan() {
        return x;
    }
    if x.abs() > 1.0 {
        let s = if x > 0.0 { 1.0 } else { -1.0 };
        return s * PI / 2.0 - atan(1.0 / x);
    }
    // Reduce further: atan(x) = 2 atan(x / (1 + sqrt(1 + x^2)))
    let y = x / (1.0 + sqrt(1.0 + x * x));
    let y2 = y * y;
    let mut term = y;
    let mut sum = 0.0;
    let mut k = 1.0;
    for i in 0..60 {
        let t = term / k;
        sum += if i % 2 == 0 { t } else { -t };
        term *= y2;
        k += 2.0;
    }
    2.0 * sum
}

pub fn atan2(y: f64, x: f64) -> f64 {
    if x > 0.0 {
        atan(y / x)
    } else if x < 0.0 {
        if y >= 0.0 {
            atan(y / x) + PI
        } else {
            atan(y / x) - PI
        }
    } else if y > 0.0 {
        PI / 2.0
    } else if y < 0.0 {
        -PI / 2.0
    } else {
        0.0
    }
}

/// Decimal exponent of |v| (v != 0), after rounding to `prec` digits.
fn exponent(v: f64, prec: usize) -> i32 {
    let s = format!("{:.*e}", prec.saturating_sub(1), v.abs());
    s.rsplit('e')
        .next()
        .and_then(|e| e.parse().ok())
        .unwrap_or(0)
}

/// C `%.{prec}e` (exponent with at least two digits).
pub fn fmt_e(v: f64, prec: usize, upper: bool) -> String {
    if !v.is_finite() {
        return fmt_special(v, upper);
    }
    let s = format!("{v:.prec$e}");
    let (mant, exp) = s.split_once('e').unwrap();
    let e: i32 = exp.parse().unwrap_or(0);
    let sign = if e < 0 { '-' } else { '+' };
    let r = format!("{mant}e{sign}{:02}", e.abs());
    if upper {
        r.to_uppercase()
    } else {
        r
    }
}

fn fmt_special(v: f64, upper: bool) -> String {
    let s = if v.is_nan() {
        "nan"
    } else if v > 0.0 {
        "inf"
    } else {
        "-inf"
    };
    if upper {
        s.to_uppercase()
    } else {
        String::from(s)
    }
}

/// C `%.{prec}g` (without the `#` flag).
pub fn fmt_g(v: f64, prec: usize, upper: bool) -> String {
    if !v.is_finite() {
        return fmt_special(v, upper);
    }
    let p = prec.max(1);
    if v == 0.0 {
        return String::from(if v.is_sign_negative() { "-0" } else { "0" });
    }
    let x = exponent(v, p);
    let s = if x < -4 || x >= p as i32 {
        let e = fmt_e(v, p - 1, upper);
        let (m, ex) = e.split_once(if upper { 'E' } else { 'e' }).unwrap();
        let m = trim_zeros(m);
        format!("{m}{}{ex}", if upper { 'E' } else { 'e' })
    } else {
        let decimals = (p as i32 - 1 - x).max(0) as usize;
        trim_zeros(&format!("{v:.decimals$}"))
    };
    s
}

fn trim_zeros(s: &str) -> String {
    if s.contains('.') {
        String::from(s.trim_end_matches('0').trim_end_matches('.'))
    } else {
        String::from(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() <= 1e-12 * b.abs().max(1.0)
    }

    #[test]
    fn math() {
        assert_eq!(floor(-1.5), -2.0);
        assert_eq!(floor(2.0), 2.0);
        assert!(close(sqrt(2.0), core::f64::consts::SQRT_2));
        assert!(close(exp(1.0), core::f64::consts::E));
        assert!(close(ln(10.0), core::f64::consts::LN_10));
        assert!(close(pow(2.0, 0.5), core::f64::consts::SQRT_2));
        assert!(close(sin(PI / 6.0), 0.5));
        assert!(close(cos(0.0), 1.0));
        assert!(close(atan2(1.0, 1.0), PI / 4.0));
        assert!(close(atan2(-1.0, -1.0), -3.0 * PI / 4.0));
    }

    #[test]
    fn formatting() {
        assert_eq!(fmt_g(0.1, 6, false), "0.1");
        assert_eq!(fmt_g(123456.0, 6, false), "123456");
        assert_eq!(fmt_g(1234567.0, 6, false), "1.23457e+06");
        assert_eq!(fmt_g(0.0001, 6, false), "0.0001");
        assert_eq!(fmt_g(0.00001, 6, false), "1e-05");
        assert_eq!(fmt_g(1.234_567_8, 6, false), "1.23457");
        assert_eq!(fmt_g(100.0, 2, false), "1e+02");
        assert_eq!(fmt_e(12345.678, 2, false), "1.23e+04");
    }
}
