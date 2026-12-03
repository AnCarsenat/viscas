//! The Riemann zeta function of a real argument: Euler–Maclaurin
//! summation for `s ≥ 1/2`, the functional equation below; Bernoulli
//! numbers for the exact values.

use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{One, ToPrimitive, Zero};

use super::gamma::bernoulli_even;
use super::{BigFloat, NumResult, Number, NumberError, Precision, check_interrupt};

/// The Bernoulli number `B_n` (`B_1 = -1/2`, odd `B_n = 0` for `n > 1`).
pub fn bernoulli(n: u64) -> NumResult<BigRational> {
    match n {
        0 => Ok(BigRational::one()),
        1 => Ok(BigRational::new(BigInt::from(-1), BigInt::from(2))),
        _ if n % 2 == 1 => Ok(BigRational::zero()),
        _ => {
            let k = usize::try_from(n / 2).map_err(|_| NumberError::Limit)?;
            if k > 2048 {
                return Err(NumberError::Limit);
            }
            Ok(bernoulli_even(k + 1)?.swap_remove(k))
        }
    }
}

/// `ζ(s)` in `f64` (Euler–Maclaurin with N = 10, functional equation
/// for `s < 1/2`); NaN at the pole `s = 1`.
pub(crate) fn zeta_f64(s: f64) -> f64 {
    use std::f64::consts::PI;
    if !s.is_finite() {
        return if s == f64::INFINITY { 1.0 } else { f64::NAN };
    }
    if s == 1.0 {
        return f64::NAN;
    }
    if s == 0.0 {
        // The reflection formula would multiply sin(0) by the pole ζ(1).
        return -0.5;
    }
    if s < 0.5 {
        if s.fract() == 0.0 && s < 0.0 && (s / 2.0).fract() == 0.0 {
            return 0.0;
        }
        let t = 1.0 - s;
        return 2f64.powf(s)
            * PI.powf(s - 1.0)
            * (PI * s / 2.0).sin()
            * super::gamma_f64(t)
            * zeta_f64(t);
    }
    if s > 60.0 {
        return 1.0 + 2f64.powf(-s);
    }
    // B_2k/(2k)! for k = 1..8.
    const B: [f64; 8] = [
        1.0 / 12.0,
        -1.0 / 720.0,
        1.0 / 30_240.0,
        -1.0 / 1_209_600.0,
        1.0 / 47_900_160.0,
        -691.0 / 1_307_674_368_000.0,
        1.0 / 74_724_249_600.0,
        -3617.0 / 10_670_622_842_880_000.0,
    ];
    let n = 10.0f64;
    let mut sum: f64 = (1..10).map(|k| (k as f64).powf(-s)).sum();
    sum += n.powf(1.0 - s) / (s - 1.0) + n.powf(-s) / 2.0;
    let mut rising = s; // s(s+1)…(s+2k-2)
    let mut power = n.powf(-s - 1.0);
    for (k, b) in B.iter().enumerate() {
        sum += b * rising * power;
        let j = 2.0 * k as f64 + 1.0;
        rising *= (s + j) * (s + j + 1.0);
        power /= n * n;
    }
    sum
}

impl BigFloat {
    /// `ζ(s)` at the precision of `self` (`s ≠ 1`).
    fn zeta(&self) -> NumResult<BigFloat> {
        let prec = self.prec();
        let wp = prec + 32;
        let s = self.with_prec(wp);
        let one = BigFloat::one(wp);
        if s.cmp_value(&one) == std::cmp::Ordering::Equal {
            return Err(NumberError::Domain("zeta pole at 1"));
        }
        if s.is_zero() {
            // ζ(0) = −1/2 (the reflection formula would meet the pole ζ(1)).
            return Ok(BigFloat::from_ratio(&(-1).into(), &2.into(), prec));
        }
        let half = BigFloat::from_ratio(&1.into(), &2.into(), wp);
        if s.cmp_value(&half) == std::cmp::Ordering::Less {
            // ζ(s) = 2^s π^(s−1) sin(πs/2) Γ(1−s) ζ(1−s)
            let t = one.sub(&s);
            let pi = BigFloat::pi(wp)?;
            let two = BigFloat::from_i64(2, wp);
            let a = two.pow(&s)?;
            let b = pi.pow(&s.sub(&one))?;
            let c = pi.mul_prec(&s, wp).mul_pow2(-1).sin()?;
            let g = t.gamma()?;
            let z = t.zeta()?;
            let r = a
                .mul_prec(&b, wp)
                .mul_prec(&c, wp)
                .mul_prec(&g, wp)
                .mul_prec(&z, wp);
            return Ok(r.with_prec(prec));
        }
        if s.magnitude() > 20 {
            // 2^(-s) is far below the precision for such s.
            return Ok(BigFloat::one(prec));
        }
        let digits = prec / 3 + 1;
        let n = (digits / 2 + 10) as i64;
        let neg_s = s.neg();
        let mut sum = BigFloat::zero(wp);
        for k in 1..n {
            check_interrupt()?;
            sum = sum.add(&BigFloat::from_i64(k, wp).pow(&neg_s)?);
        }
        let nf = BigFloat::from_i64(n, wp);
        let n_neg_s = nf.pow(&neg_s)?;
        // N^(1−s)/(s−1) + N^(−s)/2
        let tail = nf
            .mul_prec(&n_neg_s, wp)
            .div_prec(&s.sub(&one), wp)
            .ok_or(NumberError::DivisionByZero)?;
        sum = sum.add(&tail).add(&n_neg_s.mul_pow2(-1));
        let n2 = nf.mul_prec(&nf, wp);
        let mut power = n_neg_s.div_prec(&nf, wp).expect("N > 0");
        let mut rising = s.clone();
        let mut fact = BigInt::from(2); // (2k)!
        let tol = -((wp + 8) as i64);
        let mut count = 16;
        let mut k = 1usize;
        loop {
            let b = bernoulli_even(count)?;
            while k < count {
                check_interrupt()?;
                let coef = BigFloat::from_ratio(b[k].numer(), &(b[k].denom() * &fact), wp);
                let t = coef.mul_prec(&rising, wp).mul_prec(&power, wp);
                sum = sum.add(&t);
                if t.is_zero() || t.magnitude() < tol + sum.magnitude() {
                    return Ok(sum.with_prec(prec));
                }
                let j = 2 * k as i64 - 1;
                let f1 = s.add(&BigFloat::from_i64(j, wp));
                let f2 = s.add(&BigFloat::from_i64(j + 1, wp));
                rising = rising.mul_prec(&f1, wp).mul_prec(&f2, wp);
                power = power.div_prec(&n2, wp).expect("N > 0");
                fact *= (2 * k + 1) * (2 * k + 2);
                k += 1;
            }
            if count > 1024 {
                return Err(NumberError::Limit);
            }
            count *= 2;
        }
    }
}

impl Number {
    /// The Riemann zeta function `ζ(s)` of a real number: exact at
    /// non-positive integers (`ζ(0) = −1/2`, `ζ(−n) = (−1)^n B_(n+1)/(n+1)`),
    /// numeric elsewhere; `s = 1` is a pole (domain error).
    pub fn zeta(&self, prec: Precision) -> NumResult<Number> {
        let pole = || Err(NumberError::Domain("zeta pole at 1"));
        match self {
            Number::Complex(_) => Err(NumberError::NotReal),
            Number::Integer(n) if n.is_one() => pole(),
            Number::Integer(n) if *n <= BigInt::zero() => {
                let m = (-n).to_u64().ok_or(NumberError::Limit)?;
                let b = bernoulli(m + 1)?;
                let v = b / BigRational::from_integer(BigInt::from(m + 1));
                Ok(Number::from_ratio(if m % 2 == 1 { -v } else { v }))
            }
            Number::F64(x) => {
                if *x == 1.0 {
                    return pole();
                }
                let v = zeta_f64(*x);
                if v.is_finite() {
                    return Ok(Number::F64(v));
                }
                Err(NumberError::Overflow)
            }
            _ => {
                let bits = prec.bits();
                let b = self
                    .to_bigfloat(Precision::from_bits(bits + 16))
                    .ok_or(NumberError::NotReal)?;
                Ok(Number::Float(b.zeta()?.with_prec(bits)))
            }
        }
    }
}
