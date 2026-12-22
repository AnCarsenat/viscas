//! Closed forms of sums and products with symbolic (or infinite) upper
//! bounds: polynomials (Faulhaber, by interpolation), geometric terms,
//! telescoping rational terms; products of constants, linear factors
//! (`Γ`) and powers.

use std::cmp::Ordering;

use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{Signed, ToPrimitive, Zero};

use super::algebra::{expand, numer_denom, partfrac};
use super::expr::{Func, Node, Sym};
use super::limit::{Dir, Lim, Point, as_infinity, limit};
use super::poly::{Poly, interpolate, sym_coeffs};
use super::simplify::simplify;
use super::steps::record;
use crate::syntax::CmpOp;

/// `Σ_{k=a}^{b} f(k)`; `b` may be the infinity symbol. `None` when no
/// closed form is known.
///
/// Errors: "no closed form …", or for an infinite sum "the series
/// diverges (…)" (terms not tending to 0, partial sums tending to ±∞ or
/// oscillating). Divergent series are never given a finite value.
pub fn summation(f: &Sym, k: &str, a: &Sym, b: &Sym) -> Result<Sym, String> {
    super::steps::op(|| {
        const NONE: &str = "no closed form found for this sum";
        if let Some(s) = as_infinity(b) {
            if s < 0 {
                return Err(NONE.into());
            }
            // Known series (ζ, η, power series of elementary functions,
            // arithmetico-geometric) before the term test: alternating terms
            // like (-1)^k/k have no limit as an expression in k.
            match known_series(f, k, a) {
                Some(TermSum::Value(v)) => {
                    let v = tidy(&v);
                    record("known series", || (f.clone(), v.clone()));
                    return Ok(v);
                }
                Some(TermSum::Diverges(m)) => return Err(m),
                None => {}
            }
            // Necessary condition: the terms tend to 0.
            match limit(f, k, &Point::PosInf, Dir::Both) {
                Ok(Lim::Fin(l)) if l.is_exact_zero() => {}
                Ok(Lim::Fin(l)) => {
                    return Err(match super::approx::sign(&l) {
                        Some(std::cmp::Ordering::Greater) => "the series diverges (→ ∞)".into(),
                        Some(std::cmp::Ordering::Less) => "the series diverges (→ -∞)".into(),
                        _ => "the series diverges (its terms do not tend to 0)".into(),
                    });
                }
                Ok(Lim::PosInf) => return Err("the series diverges (→ ∞)".into()),
                Ok(Lim::NegInf) => return Err("the series diverges (→ -∞)".into()),
                Err(e) if e.0.contains("does not exist") => {
                    return Err("the series diverges (it oscillates)".into());
                }
                Err(_) => {}
            }
            let n = Sym::var("_n");
            let partial = sum_closed(f, k, a, &n).ok_or(NONE)?;
            let r = match limit(&partial, "_n", &Point::PosInf, Dir::Both) {
                Ok(Lim::Fin(v)) => v,
                Ok(Lim::PosInf) => return Err("the series diverges (→ ∞)".into()),
                Ok(Lim::NegInf) => return Err("the series diverges (→ -∞)".into()),
                Err(e) if e.0.contains("does not exist") => {
                    return Err("the series diverges (it oscillates)".into());
                }
                Err(_) => return Err(NONE.into()),
            };
            record("limit of the partial sums", || (partial.clone(), r.clone()));
            return Ok(r);
        }
        let r = sum_closed(f, k, a, b).ok_or(NONE)?;
        let r = tidy(&r);
        record("closed form of the sum", || (f.clone(), r.clone()));
        Ok(r)
    })
}

fn tidy(r: &Sym) -> Sym {
    let s = simplify(r);
    let f = super::algebra::factor(&s);
    if f.size() < s.size() { f } else { s }
}

fn sum_closed(f: &Sym, k: &str, a: &Sym, b: &Sym) -> Option<Sym> {
    if !f.has_var(k) {
        return Some(f * (b - a + Sym::one()));
    }
    let ex = expand(f);
    let mut out = Vec::new();
    for t in ex.terms() {
        out.push(sum_term(&t, k, a, b)?);
    }
    // A sum whose terms individually fail may telescope as a whole.
    Some(Sym::add(out))
}

fn sum_term(t: &Sym, k: &str, a: &Sym, b: &Sym) -> Option<Sym> {
    if !t.has_var(k) {
        return Some(t * (b - a + Sym::one()));
    }
    // c·k^p
    if let Some(c) = sym_coeffs(t, k)
        && c.len() <= 30
    {
        let p = c.len() - 1;
        let s = power_sum(p, a, b)?;
        record("sum of powers", || (t.clone(), c[p].clone() * s.clone()));
        return Some(&c[p] * s);
    }
    // c·r^(m k + q)
    if let Some(g) = geometric(t, k, a, b) {
        return Some(g);
    }
    // P(k)·r^k
    if let Some(g) = arith_geometric(t, k, a, Some(b)) {
        return Some(g);
    }
    telescoping(t, k, a, b)
}

// ----- known series ------------------------------------------------------------------

/// Result of summing one term to ∞.
enum TermSum {
    Value(Sym),
    Diverges(String),
}

/// A term `c · P(k) · R^k · rest(k)`: `c` free of k, `P` a polynomial
/// (product of positive integer powers of polynomials), `R` the combined
/// ratio of the factors `b^(m k + q)`, `rest` the other factors.
struct Decomp {
    c: Sym,
    poly: Sym,
    ratio: Option<Sym>,
    rest: Vec<Sym>,
}

fn decompose(t: &Sym, k: &str) -> Decomp {
    let (mut c, mut poly, mut ratio, mut rest) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for f in t.factors() {
        if !f.has_var(k) {
            c.push(f);
            continue;
        }
        let (b, e) = f.base_exp();
        if !b.has_var(k) {
            if let Some(co) = sym_coeffs(&expand(&e), k)
                && co.len() == 2
            {
                c.push(Sym::pow(b.clone(), co[0].clone()));
                ratio.push(Sym::pow(b, co[1].clone()));
                continue;
            }
        } else if !e.has_var(k)
            && e.as_i64().is_some_and(|n| n > 0)
            && super::poly::is_poly_in(&b, k)
        {
            poly.push(f);
            continue;
        }
        rest.push(f);
    }
    Decomp {
        c: Sym::mul(c),
        poly: Sym::mul(poly),
        ratio: (!ratio.is_empty()).then(|| Sym::mul(ratio)),
        rest,
    }
}

/// `|v|` compared with 1 for a constant `v` (`None` if unknown).
fn abs_cmp_one(v: &Sym) -> Option<Ordering> {
    let n = super::approx::approx(v, super::expr::work_prec()).ok()?;
    let (re, im) = n.to_complex_f64();
    let m = re.hypot(im);
    if (m - 1.0).abs() <= 1e-15 {
        Some(Ordering::Equal)
    } else {
        Some(m.partial_cmp(&1.0)?)
    }
}

fn diverges(c: &Sym) -> TermSum {
    TermSum::Diverges(match super::approx::sign(c) {
        Some(Ordering::Less) => "the series diverges (→ -∞)".into(),
        Some(Ordering::Greater) => "the series diverges (→ ∞)".into(),
        _ => "the series diverges".into(),
    })
}

/// `Σ_{k=a}^{∞} f(k)` for known series, term by term. A divergent term
/// is reported only when `f` is a single term (otherwise divergent parts
/// might cancel, as in a telescoping sum).
fn known_series(f: &Sym, k: &str, a: &Sym) -> Option<TermSum> {
    // The term as written first (expanding 1/(2k + 1)^2 would hide the
    // linear base), then term by term.
    if !matches!(f.node(), Node::Add(_))
        && let Some(r) = known_term(f, k, a)
    {
        return Some(r);
    }
    let ex = expand(f);
    let terms = ex.terms();
    if terms.len() > 12 {
        return None;
    }
    let single = terms.len() == 1;
    let mut out = Vec::new();
    for t in &terms {
        if !t.has_var(k) {
            if t.is_exact_zero() {
                continue;
            }
            return single.then(|| diverges(t));
        }
        match known_term(t, k, a)? {
            TermSum::Value(v) => out.push(v),
            TermSum::Diverges(m) => return single.then_some(TermSum::Diverges(m)),
        }
    }
    Some(TermSum::Value(Sym::add(out)))
}

fn known_term(t: &Sym, k: &str, a: &Sym) -> Option<TermSum> {
    if !t.has_var(k) {
        return None;
    }
    let d = decompose(t, k);
    zeta_series(&d, t, k, a)
        .or_else(|| power_series(&d, k, a))
        .or_else(|| arith_geometric(t, k, a, None).map(TermSum::Value))
}

/// `c·ρ^k / (m k + s)^p` with `ρ = ±1`: `ζ(p)`, the alternating
/// `η(p) = (1 − 2^(1−p)) ζ(p)` (`η(1) = ln 2`) and the odd-index sum
/// `(1 − 2^(−p)) ζ(p)`, minus the terms below the lower bound.
fn zeta_series(d: &Decomp, t: &Sym, k: &str, a: &Sym) -> Option<TermSum> {
    if !d.poly.is_one() || d.rest.len() != 1 {
        return None;
    }
    let (b, e) = d.rest[0].base_exp();
    let (m, s) = linear_index(&b, k)?;
    let p = -e.as_rational()?;
    let alternating = match &d.ratio {
        None => false,
        Some(r) if r.is_one() => false,
        Some(r) if *r == Sym::minus_one() => true,
        Some(_) => return None,
    };
    // Index j = m k + s runs from j0 in steps of m.
    let j0 = m.checked_mul(a.as_i64()?)?.checked_add(s)?;
    if !(1..=1000).contains(&j0) || (m == 2 && (s % 2 == 0 || alternating)) {
        // A zero (undefined) term, too many head terms, or a Dirichlet
        // β series.
        return None;
    }
    let one = BigRational::from_integer(1.into());
    let zero = BigRational::zero();
    let ps = Sym::ratio(p.clone());
    let zeta = Sym::func(Func::Zeta, ps.clone());
    let full = if alternating {
        if p <= zero {
            return Some(TermSum::Diverges(
                "the series diverges (it oscillates)".into(),
            ));
        }
        // Σ_{j≥1} (-1)^j/j^p = −η(p)
        let eta = if p == one {
            Sym::int(2).ln()
        } else {
            (Sym::one() - Sym::pow(Sym::int(2), Sym::one() - &ps)) * zeta
        };
        -eta
    } else if p <= one {
        return Some(diverges(&d.c));
    } else if m == 2 {
        (Sym::one() - Sym::pow(Sym::int(2), -&ps)) * zeta
    } else {
        zeta
    };
    record(
        if alternating {
            "alternating zeta series η(p)"
        } else {
            "zeta series ζ(p)"
        },
        || (t.clone(), full.clone()),
    );
    // ρ^k = ρ^j·ρ^(−s) (m = 1)
    let sign = if alternating && s % 2 != 0 {
        Sym::minus_one()
    } else {
        Sym::one()
    };
    let mut head = Vec::new();
    let mut j = 1;
    while j < j0 {
        let r = if alternating && j % 2 != 0 {
            Sym::minus_one()
        } else {
            Sym::one()
        };
        head.push(r * Sym::pow(Sym::int(j), -&ps));
        j += m;
    }
    Some(TermSum::Value(&d.c * sign * (full - Sym::add(head))))
}

/// `(m, s)` with `e = m·k + s`, `m` in {1, 2} and `s` an integer.
fn linear_index(e: &Sym, k: &str) -> Option<(i64, i64)> {
    let co = sym_coeffs(&expand(e), k)?;
    if co.len() != 2 {
        return None;
    }
    let m = co[1].as_i64().filter(|m| (1..=2).contains(m))?;
    Some((m, co[0].as_i64()?))
}

/// `R = σ·u^m` with `σ = ±1` (`m = 1`: `σ = 1`, `u = R`).
fn root_of_ratio(r: &Sym, m: i64) -> Option<(i64, Sym)> {
    if m == 1 {
        return Some((1, r.clone()));
    }
    let (c, rest) = r.coeff_rest();
    let c = c.to_rational().filter(|_| c.is_exact())?;
    if c.is_zero() {
        return None;
    }
    let sigma = if c < BigRational::zero() { -1 } else { 1 };
    let mut u = vec![Sym::pow(Sym::ratio(c.abs()), Sym::half())];
    for f in rest.factors() {
        if f.is_one() {
            continue;
        }
        let (b, e) = f.base_exp();
        let n = e.as_i64().filter(|n| n % 2 == 0)?;
        u.push(Sym::pow(b, Sym::int(n / 2)));
    }
    Some((sigma, Sym::mul(u)))
}

/// Power series of elementary functions, `t = c·R^k·g(N)` with
/// `N = m·k + q` and `g(N) = 1/N!` (exp, sin, cos, sinh, cosh) or `1/N`
/// (ln, atan, atanh): `Σ_N σ^⌊N/2⌋ u^N g(N)` over `N ≡ q (mod m)`.
fn power_series(d: &Decomp, k: &str, a: &Sym) -> Option<TermSum> {
    if d.rest.len() != 1 {
        return None;
    }
    let ratio = d.ratio.clone().unwrap_or_else(Sym::one);
    let (b, e) = d.rest[0].base_exp();
    if e != Sym::minus_one() {
        return None;
    }
    // (factorial?, m, q)
    let (fact, m, q) = match b.node() {
        Node::Fn(Func::Gamma, l) => {
            let (m, s) = linear_index(l, k)?;
            (true, m, s - 1)
        }
        _ => {
            let (m, s) = linear_index(&b, k)?;
            (false, m, s)
        }
    };
    if !fact && m == 1 && (ratio.is_one() || ratio == Sym::minus_one()) {
        // ζ / η territory (handled by zeta_series).
        return None;
    }
    if !d.poly.is_one() && m != 1 {
        return None;
    }
    let (sigma, uval) = root_of_ratio(&ratio, m)?;
    // Built in a placeholder `_u` (differentiated for a polynomial factor).
    let u = Sym::var("_u");
    let lo = a.as_i64()?;
    let n0 = m * lo + q;
    let nmin = if fact { 0 } else { 1 };
    let nstart = (nmin..nmin + m).find(|n| (n - q).rem_euclid(m) == 0)?;
    if n0 < nstart || n0 - nstart > 60 * m {
        return None;
    }
    let weight = |n: i64| -> Sym {
        if m == 2 && sigma < 0 && n.div_euclid(2) % 2 != 0 {
            Sym::minus_one()
        } else {
            Sym::one()
        }
    };
    let g = |n: i64| -> Sym {
        if fact {
            Sym::func(Func::Gamma, Sym::int(n + 1)).recip()
        } else {
            Sym::rat(1, n)
        }
    };
    let odd = q.rem_euclid(2) == 1;
    let u2 = u.powi(2);
    let (full, name, needs_disc) = match (fact, m, odd, sigma) {
        (true, 1, _, _) => (u.exp(), "exponential series", false),
        (true, 2, false, 1) => (u.apply(Func::Cosh), "cosh series", false),
        (true, 2, false, _) => (u.apply(Func::Cos), "cosine series", false),
        (true, 2, true, 1) => (u.apply(Func::Sinh), "sinh series", false),
        (true, 2, true, _) => (u.apply(Func::Sin), "sine series", false),
        (false, 1, _, _) => (-(Sym::one() - &u).ln(), "logarithm series", true),
        (false, 2, true, 1) => (u.apply(Func::Atanh), "atanh series", true),
        (false, 2, true, _) => (u.apply(Func::Atan), "arctangent series", true),
        (false, 2, false, 1) => (
            -(Sym::one() - &u2).ln() / Sym::int(2),
            "logarithm series",
            true,
        ),
        (false, 2, false, _) => (
            -(Sym::one() + &u2).ln() / Sym::int(2),
            "logarithm series",
            true,
        ),
        _ => return None,
    };
    let at = |e: &Sym| e.subs("_u", &uval);
    if needs_disc {
        if uval.is_constant() {
            match abs_cmp_one(&uval)? {
                Ordering::Greater => return Some(TermSum::Diverges("the series diverges".into())),
                Ordering::Equal if at(&full).has_undefined() => {
                    return Some(TermSum::Diverges("the series diverges".into()));
                }
                _ => {}
            }
        } else {
            record("converges for |u| < 1", || {
                (
                    uval.clone(),
                    Sym::rel(
                        vec![Sym::func(Func::Abs, uval.clone()), Sym::one()],
                        vec![CmpOp::Lt],
                    ),
                )
            });
        }
    }
    if at(&full).has_undefined() {
        return None;
    }
    let mut head = Vec::new();
    let mut n = nstart;
    while n < n0 {
        head.push(weight(n) * Sym::pow(u.clone(), Sym::int(n)) * g(n));
        n += m;
    }
    // t = c·u^(−q)·σ^⌊q/2⌋ · σ^⌊N/2⌋ u^N g(N)
    let mut pre = &d.c * Sym::pow(u.clone(), Sym::int(-q));
    if m == 2 && sigma < 0 && q.div_euclid(2) % 2 != 0 {
        pre = -pre;
    }
    let mut series = full.clone() - Sym::add(head);
    if !d.poly.is_one() {
        // Σ P(k) u^N g(N) with k = N − q: (u d/du)^j for each N^j.
        let pn = expand(&d.poly.subs(k, &(Sym::var("_N") - Sym::int(q))));
        let coefs = sym_coeffs(&pn, "_N")?;
        if coefs.len() > 8 {
            return None;
        }
        let mut dj = series.clone();
        let mut out = Vec::new();
        for (j, cj) in coefs.iter().enumerate() {
            if j > 0 {
                dj = &u * super::diff::diff(&dj, "_u").ok()?;
            }
            out.push(cj * &dj);
        }
        series = Sym::add(out);
    }
    let v = at(&(pre * series));
    if v.has_undefined() {
        return None;
    }
    record(name, || (d.rest[0].clone(), at(&full)));
    Some(TermSum::Value(v))
}

/// `Σ_{k=a}^{b} P(k)·R^k` (b = `None` for ∞, which needs |R| < 1) by
/// applying `(r d/dr)^j` to the geometric sum.
fn arith_geometric(t: &Sym, k: &str, a: &Sym, b: Option<&Sym>) -> Option<Sym> {
    let d = decompose(t, k);
    if !d.rest.is_empty() {
        return None;
    }
    let ratio = d.ratio.clone()?;
    if ratio.is_one() {
        return None;
    }
    if b.is_none() && ratio.is_constant() && abs_cmp_one(&ratio)? != Ordering::Less {
        return None;
    }
    let coefs = sym_coeffs(&expand(&d.poly), k)?;
    if coefs.len() > 12 {
        return None;
    }
    // T = r^b is kept as a symbol (d/dr T = b·T/r) so that the result has
    // a single power R^b.
    let r = Sym::var("_r");
    let tt = Sym::var("_T");
    let mut s = match b {
        Some(_) => (&r * &tt - Sym::pow(r.clone(), a.clone())) / (&r - Sym::one()),
        None => Sym::pow(r.clone(), a.clone()) / (Sym::one() - &r),
    };
    let mut out = Vec::new();
    for (j, cj) in coefs.iter().enumerate() {
        if j > 0 {
            let dr = super::diff::diff(&s, "_r").ok()?;
            let dt = super::diff::diff(&s, "_T").ok()?;
            let next = match b {
                Some(b) => &r * dr + b * &tt * dt,
                None => &r * dr,
            };
            s = super::algebra::cancel(&next);
        }
        if !cj.is_exact_zero() {
            out.push(cj * &s);
        }
    }
    let mut total = super::algebra::cancel(&Sym::add(out));
    if let Some(b) = b {
        total = total.subs("_T", &Sym::pow(ratio.clone(), b.clone()));
    }
    let v = &d.c * total.subs("_r", &ratio);
    if v.has_undefined() {
        return None;
    }
    if b.is_none() && !ratio.is_constant() {
        record("converges for |r| < 1", || {
            (
                ratio.clone(),
                Sym::rel(
                    vec![Sym::func(Func::Abs, ratio.clone()), Sym::one()],
                    vec![CmpOp::Lt],
                ),
            )
        });
    }
    record("arithmetico-geometric sum", || (t.clone(), v.clone()));
    Some(v)
}

/// `Σ_{k=a}^{b} k^p` via the degree-(p+1) polynomial through exact
/// partial sums.
fn power_sum(p: usize, a: &Sym, b: &Sym) -> Option<Sym> {
    // S(n) = Σ_{k=0}^{n} k^p is a polynomial in n.
    let pts: Vec<BigRational> = (0..=p as i64 + 1)
        .map(|i| BigRational::from_integer(i.into()))
        .collect();
    let mut acc = BigRational::zero();
    let mut vals = Vec::new();
    for n in 0..=p as i64 + 1 {
        acc += num_traits::pow(BigRational::from_integer(BigInt::from(n)), p);
        vals.push(acc.clone());
    }
    let s = interpolate(&pts, &vals);
    let n = Sym::var("_n");
    let poly = s.to_sym(&n);
    let upper = poly.subs("_n", b);
    let lower = poly.subs("_n", &(a - Sym::one()));
    Some(expand(&(upper - lower)))
}

fn geometric(t: &Sym, k: &str, a: &Sym, b: &Sym) -> Option<Sym> {
    let mut konst = Vec::new();
    let mut ratio: Option<Sym> = None;
    for f in t.factors() {
        if !f.has_var(k) {
            konst.push(f);
            continue;
        }
        let (base, e) = f.base_exp();
        if base.has_var(k) || ratio.is_some() {
            return None;
        }
        let c = sym_coeffs(&expand(&e), k)?;
        if c.len() != 2 {
            return None;
        }
        // base^(m k + q) = base^q · (base^m)^k
        konst.push(Sym::pow(base.clone(), c[0].clone()));
        ratio = Some(Sym::pow(base, c[1].clone()));
    }
    let r = ratio?;
    let c = Sym::mul(konst);
    if r.is_one() {
        return Some(c * (b - a + Sym::one()));
    }
    let s = c * (Sym::pow(r.clone(), b + &Sym::one()) - Sym::pow(r.clone(), a.clone()))
        / (&r - Sym::one());
    record("geometric series", || (t.clone(), s.clone()));
    Some(s)
}

/// Rational terms `Σ A_i/(k + α_i)` with `Σ A_i = 0` and integer shifts.
fn telescoping(t: &Sym, k: &str, a: &Sym, b: &Sym) -> Option<Sym> {
    let (_, d) = numer_denom(t);
    Poly::from_sym(&expand(&d), k)?;
    let pf = partfrac(t, k)?;
    let mut parts: Vec<(Sym, BigRational)> = Vec::new();
    for term in pf.terms() {
        let (n, d) = numer_denom(&term);
        if n.has_var(k) {
            return None;
        }
        let dp = Poly::from_sym(&expand(&d), k)?;
        if dp.deg() != 1 {
            return None;
        }
        // n/(c1 k + c0) = (n/c1)/(k + c0/c1)
        let c1 = dp.c[1].clone();
        let alpha = &dp.c[0] / &c1;
        parts.push((n / Sym::ratio(c1), alpha));
    }
    let total = simplify(&Sym::add(parts.iter().map(|p| p.0.clone()).collect()));
    if !total.is_exact_zero() {
        return None;
    }
    let alpha0 = parts.iter().map(|p| p.1.clone()).min()?;
    // A pole k = −α inside the range has no closed form.
    if let Some(lo) = a.as_rational() {
        for (_, alpha) in &parts {
            let pole = -alpha.clone();
            let below_hi = b.as_rational().is_none_or(|hi| pole <= hi);
            if pole.is_integer() && pole >= lo && below_hi {
                return None;
            }
        }
    }
    let kv = Sym::var(k);
    let mut out = Vec::new();
    for (coef, alpha) in &parts {
        let d = alpha - &alpha0;
        if !d.is_integer() {
            return None;
        }
        let d = d.to_integer().to_i64()?;
        if !(0..=50).contains(&d) {
            return None;
        }
        // Σ_{k=a}^{b} 1/(k + α0 + d) − Σ_{k=a}^{b} 1/(k + α0)
        //   = Σ_{j=1}^{d} 1/(b + α0 + j) − Σ_{j=0}^{d−1} 1/(a + α0 + j)
        let base = |s: &Sym, j: i64| (s + Sym::ratio(alpha0.clone()) + Sym::int(j)).recip();
        let mut terms = Vec::new();
        for j in 1..=d {
            terms.push(base(b, j));
        }
        for j in 0..d {
            terms.push(-base(a, j));
        }
        out.push(coef * Sym::add(terms));
    }
    let _ = kv;
    let r = Sym::add(out);
    record("telescoping sum", || (t.clone(), r.clone()));
    Some(r)
}

/// `∏_{k=a}^{b} f(k)`.
pub fn product(f: &Sym, k: &str, a: &Sym, b: &Sym) -> Result<Sym, String> {
    super::steps::op(|| {
        const NONE: &str = "no closed form found for this product";
        if as_infinity(b).is_some() {
            let n = Sym::var("_n");
            let partial = product(f, k, a, &n)?;
            return match limit(&partial, "_n", &Point::PosInf, Dir::Both) {
                Ok(Lim::Fin(s)) => Ok(s),
                Ok(_) => Err("the product diverges".into()),
                Err(e) if e.0.contains("does not exist") => {
                    Err("the product diverges (it oscillates)".into())
                }
                Err(_) => Err(NONE.into()),
            };
        }
        product_closed(f, k, a, b).ok_or_else(|| NONE.to_string())
    })
}

fn product_closed(f: &Sym, k: &str, a: &Sym, b: &Sym) -> Option<Sym> {
    let count = b - a + Sym::one();
    let mut out = Vec::new();
    for fac in f.factors() {
        if !fac.has_var(k) {
            out.push(Sym::pow(fac, count.clone()));
            continue;
        }
        let (base, e) = fac.base_exp();
        if !base.has_var(k) {
            // ∏ base^(e(k)) = base^(Σ e(k))
            let s = summation(&e, k, a, b).ok()?;
            out.push(Sym::pow(base, s));
            continue;
        }
        let ek = e.as_i64()?;
        // (c1 k + c0)^e: c1^count · Γ(b + α + 1)/Γ(a + α), α = c0/c1
        let p = Poly::from_sym(&expand(&base), k)?;
        if p.deg() != 1 {
            return None;
        }
        let c1 = Sym::ratio(p.c[1].clone());
        // A zero factor k = −α in the range makes the product 0.
        let root = -(&p.c[0] / &p.c[1]);
        if root.is_integer()
            && a.as_rational().is_some_and(|lo| root >= lo)
            && b.as_rational().is_none_or(|hi| root <= hi)
        {
            record("zero factor", || (f.clone(), Sym::zero()));
            return Some(Sym::zero());
        }
        let alpha = Sym::ratio(&p.c[0] / &p.c[1]);
        let g =
            Sym::func(Func::Gamma, b + &alpha + Sym::one()) / Sym::func(Func::Gamma, a + &alpha);
        out.push(Sym::pow(Sym::pow(c1, count.clone()) * g, Sym::int(ek)));
    }
    let r = Sym::mul(out);
    record("closed form of the product", || (f.clone(), r.clone()));
    Some(r)
}
