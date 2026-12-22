//! Symbolic integration (indefinite).
//!
//! Strategy, in order: linearity and constant factors; the table of
//! elementary antiderivatives (also for linear arguments `f(ax + b)`);
//! rational functions by partial fractions (logs, arctangents, and a
//! Hermite-style reduction for powers of irreducible quadratics);
//! `√(ax² + bx + c)`, `1/√(…)` and `(px + q)/√(…)` by completing the
//! square;
//! substitution `u = g(x)` when the integrand is `h(u)·u'`; integration
//! by parts for `P(x)·{e^x, sin, cos, sinh, cosh}` and
//! `P(x)·{ln, atan, asin, acos}`; power reduction of trig products.
//! The result has no constant of integration. Every result is checked
//! by differentiation at sample points before it is returned.

use num_rational::BigRational;
use num_traits::{One, Signed, Zero};

use super::algebra::{cancel, expand, numer_denom, partfrac};
use super::diff::diff;
use super::expr::{Const, Func, Node, Sym};
use super::poly::{Poly, sym_coeffs};
use super::simplify::simplify;
use super::steps::{Term, attempt, capture, extend, quiet, record, record_note};

const MAX_DEPTH: u32 = 8;

/// `∫ e dx`, or `None` when no antiderivative was found.
pub fn integrate(e: &Sym, x: &str) -> Option<Sym> {
    super::steps::op(|| integrate_op(e, x))
}

fn integrate_op(e: &Sym, x: &str) -> Option<Sym> {
    BUDGET.with(|b| b.set(0));
    let (r, steps) = capture(|| {
        let r = int_rec(e, x, 0)?;
        Some(tidy(&r))
    });
    let r = r?;
    if !quiet(|| derivative_matches(&r, e, x)) {
        return None;
    }
    if steps.is_empty() {
        record("antiderivative", || (Term::integral(e, x), r.clone()));
    } else {
        // Pre-order steps end on a piece of the result: assemble it.
        let first = steps[0].after.clone();
        let ends_at_result = steps
            .last()
            .is_some_and(|s| s.after.to_text() == r.to_string());
        extend(steps);
        if !ends_at_result {
            record("combine the results", || (first, r.clone()));
        }
    }
    Some(r)
}

/// Checks `F' = f` numerically: at least three sample points where both
/// sides are finite must agree, within a tolerance relative to the
/// magnitudes of their terms. Other symbols get fixed positive values.
/// Anything that cannot be checked is rejected.
fn derivative_matches(big_f: &Sym, f: &Sym, x: &str) -> bool {
    use super::approx::eval_f64;
    let Ok(d) = diff(big_f, x) else {
        return false;
    };
    // Parameters → distinct positive values.
    let mut vars: Vec<String> = d.free_vars().into_iter().collect();
    for v in f.free_vars() {
        if !vars.contains(&v) {
            vars.push(v);
        }
    }
    let (mut d, mut f) = (d, f.clone());
    for (k, v) in vars.iter().filter(|v| *v != x).enumerate() {
        let val = Sym::rat(137 + 61 * k as i64, 100);
        d = d.subs(v, &val);
        f = f.subs(v, &val);
    }
    let scale = |e: &Sym, t: f64| -> f64 {
        e.terms()
            .iter()
            .map(|term| eval_f64(term, x, t).abs())
            .filter(|v| v.is_finite())
            .sum::<f64>()
    };
    const POINTS: [f64; 24] = [
        0.37, 0.81, 1.43, 2.71, -0.53, -1.29, 4.1, -3.3, 0.13, 0.59, -0.21, 1.07, 1.9, 3.6, 7.3,
        -0.77, 0.031, -0.047, 0.012, 0.91, 12.5, -9.1, 0.0071, 25.3,
    ];
    let mut checked = 0;
    for t in POINTS {
        let (a, b) = (eval_f64(&d, x, t), eval_f64(&f, x, t));
        if !a.is_finite() || !b.is_finite() {
            continue;
        }
        let tol = 1e-7
            * a.abs()
                .max(b.abs())
                .max(scale(&d, t))
                .max(scale(&f, t))
                .max(1.0);
        if (a - b).abs() > tol {
            return false;
        }
        checked += 1;
        if checked >= 6 {
            break;
        }
    }
    checked >= 3
}

fn tidy(r: &Sym) -> Sym {
    if r.size() > 400 {
        return r.clone();
    }
    let s = quiet(|| simplify(r));
    if s.size() <= r.size() {
        record("simplify", || (r.clone(), s.clone()));
        s
    } else {
        r.clone()
    }
}

/// `(a, b)` with `u = a·x + b`, a ≠ 0 free of x.
fn linear(u: &Sym, x: &str) -> Option<(Sym, Sym)> {
    let c = sym_coeffs(&expand(u), x)?;
    if c.len() != 2 || c[1].is_exact_zero() {
        return None;
    }
    Some((c[1].clone(), c[0].clone()))
}

thread_local! {
    /// Work budget of the current `integrate` call.
    static BUDGET: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

const MAX_CALLS: u32 = 3000;

fn int_rec(e: &Sym, x: &str, depth: u32) -> Option<Sym> {
    attempt(|| int_rec_inner(e, x, depth))
}

fn int_rec_inner(e: &Sym, x: &str, depth: u32) -> Option<Sym> {
    if depth > MAX_DEPTH {
        return None;
    }
    let used = BUDGET.with(|b| {
        let v = b.get() + 1;
        b.set(v);
        v
    });
    if used > MAX_CALLS {
        return None;
    }
    crate::number::check_interrupt().ok()?;
    let xv = Sym::var(x);
    if !e.has_var(x) {
        return Some(e * &xv);
    }
    match e.node() {
        Node::Add(ts) => {
            record_note("linearity", || {
                (
                    Term::integral(e, x),
                    integral_sum(ts, x),
                    "∫ (f + g) = ∫ f + ∫ g".to_string(),
                )
            });
            let mut out = Vec::with_capacity(ts.len());
            for t in ts {
                out.push(int_rec(t, x, depth + 1)?);
            }
            return Some(Sym::add(out));
        }
        Node::Mul(fs) => {
            let (k, v): (Vec<Sym>, Vec<Sym>) = fs.iter().cloned().partition(|f| !f.has_var(x));
            if !k.is_empty() {
                let inner = Sym::mul(v);
                let k = Sym::mul(k);
                if inner.size() > 1 || k.as_i64() == Some(-1) {
                    record("constant factor", || {
                        let pulled = if k.as_i64() == Some(-1) {
                            Term::Combo(vec![(true, Term::integral(&inner, x))])
                        } else {
                            Term::Scaled(k.clone(), Box::new(Term::integral(&inner, x)))
                        };
                        (Term::integral(e, x), pulled)
                    });
                }
                let r = k * int_rec(&inner, x, depth + 1)?;
                return Some(r);
            }
        }
        _ => {}
    }
    if let Some(r) = table(e, x) {
        record("table of integrals", || (Term::integral(e, x), r.clone()));
        return Some(r);
    }
    if let Some(r) = exp_trig(e, x) {
        record("cyclic integration by parts", || {
            (Term::integral(e, x), r.clone())
        });
        return Some(r);
    }
    if let Some(r) = sqrt_quadratic(e, x) {
        record("trigonometric substitution", || {
            (Term::integral(e, x), r.clone())
        });
        return Some(r);
    }
    if let Some(r) = attempt(|| linear_over_sqrt_quadratic(e, x)) {
        return Some(r);
    }
    if let Some(r) = attempt(|| rational(e, x)) {
        return Some(r);
    }
    if let Some(r) = substitution(e, x, depth) {
        return Some(r);
    }
    if let Some(r) = attempt(|| by_parts(e, x, depth)) {
        return Some(r);
    }
    // Expanding products of sums can expose simpler terms.
    let ex = quiet(|| expand(e));
    if ex != *e && matches!(ex.node(), Node::Add(_)) {
        return attempt(|| {
            record("expand the integrand", || {
                (Term::integral(e, x), Term::integral(&ex, x))
            });
            int_rec(&ex, x, depth + 1)
        });
    }
    attempt(|| trig_powers(e, x, depth))
}

/// Elementary antiderivatives, with linear inner arguments.
fn table(e: &Sym, x: &str) -> Option<Sym> {
    if let Some(r) = reciprocal_squares(e, x) {
        return Some(r);
    }
    let xv = Sym::var(x);
    match e.node() {
        Node::Var(_) => Some(xv.powi(2) / Sym::int(2)),
        Node::Pow(b, n) if !n.has_var(x) => {
            let (a, _) = linear(b, x)?;
            if n.as_i64() == Some(-1) {
                return Some(Sym::func(Func::Abs, b.clone()).ln() / a);
            }
            let n1 = n + &Sym::one();
            Some(Sym::pow(b.clone(), n1.clone()) / (n1 * a))
        }
        Node::Pow(b, u) if !b.has_var(x) => {
            let (a, _) = linear(u, x)?;
            let lnb = if matches!(b.node(), Node::Const(Const::E)) {
                Sym::one()
            } else {
                b.ln()
            };
            Some(e / (a * lnb))
        }
        Node::Fn(f, u) => {
            let (a, _) = linear(u, x)?;
            let u = u.clone();
            let r = match f {
                Func::Sin => -u.apply(Func::Cos),
                Func::Cos => u.apply(Func::Sin),
                Func::Tan => -Sym::func(Func::Abs, u.apply(Func::Cos)).ln(),
                Func::Sinh => u.apply(Func::Cosh),
                Func::Cosh => u.apply(Func::Sinh),
                Func::Tanh => u.apply(Func::Cosh).ln(),
                Func::Ln => &u * u.ln() - &u,
                Func::Asin => &u * u.apply(Func::Asin) + (Sym::one() - u.powi(2)).sqrt(),
                Func::Acos => &u * u.apply(Func::Acos) - (Sym::one() - u.powi(2)).sqrt(),
                Func::Atan => {
                    &u * u.apply(Func::Atan) - (Sym::one() + u.powi(2)).ln() / Sym::int(2)
                }
                Func::Asinh => &u * u.apply(Func::Asinh) - (u.powi(2) + Sym::one()).sqrt(),
                Func::Acosh => &u * u.apply(Func::Acosh) - (u.powi(2) - Sym::one()).sqrt(),
                Func::Atanh => {
                    &u * u.apply(Func::Atanh) + (Sym::one() - u.powi(2)).ln() / Sym::int(2)
                }
                Func::Abs => &u * Sym::func(Func::Abs, u.clone()) / Sym::int(2),
                Func::Sign => Sym::func(Func::Abs, u.clone()),
                _ => return None,
            };
            Some(r / a)
        }
        _ => None,
    }
}

/// `1/cos²u`, `1/sin²u`, `1/cosh²u`.
fn reciprocal_squares(e: &Sym, x: &str) -> Option<Sym> {
    let (b, n) = e.base_exp();
    if n.as_i64() != Some(-2) {
        return None;
    }
    let Node::Fn(f, u) = b.node() else {
        return None;
    };
    let (a, _) = linear(u, x)?;
    match f {
        Func::Cos => Some(u.apply(Func::Tan) / a),
        Func::Sin => Some(-(u.apply(Func::Tan).recip()) / a),
        Func::Cosh => Some(u.apply(Func::Tanh) / a),
        _ => None,
    }
}

/// `1/√(quadratic)` forms and rational functions with rational
/// coefficients (partial fractions).
fn rational(e: &Sym, x: &str) -> Option<Sym> {
    if let Some(r) = inverse_sqrt_quadratic(e, x) {
        return Some(r);
    }
    let (n, d) = numer_denom(e);
    let pn = Poly::from_sym(&expand(&n), x)?;
    let pd = Poly::from_sym(&expand(&d), x)?;
    if pd.deg() == 0 {
        return None;
    }
    let pf = quiet(|| partfrac(e, x))?;
    record("partial fractions", || {
        (Term::integral(e, x), integral_sum(&pf.terms(), x))
    });
    let _ = pn;
    let xv = Sym::var(x);
    let mut out = Vec::new();
    for t in pf.terms() {
        if let Some(p) = Poly::from_sym(&t, x) {
            // Polynomial part.
            let mut terms = Vec::new();
            for (i, c) in p.c.iter().enumerate() {
                let k = BigRational::from_integer((i as i64 + 1).into());
                terms.push(Sym::ratio(c / &k) * xv.powi(i as i64 + 1));
            }
            out.push(Sym::add(terms));
            continue;
        }
        out.push(partial_term(&t, x)?);
    }
    let r = Sym::add(out);
    record_note("integrate term by term", || {
        (
            integral_sum(&pf.terms(), x),
            r.clone(),
            "∫ A/(x − a) dx = A·ln|x − a|; quadratic factors give arctangents".to_string(),
        )
    });
    Some(r)
}

/// `∫ A/(x − r)^k` and `∫ (Bx + C)/(x² + px + q)`.
fn partial_term(t: &Sym, x: &str) -> Option<Sym> {
    let (n, d) = numer_denom(t);
    // Constant factors of the denominator go to the numerator.
    let (dk, dv): (Vec<Sym>, Vec<Sym>) = d.factors().into_iter().partition(|f| !f.has_var(x));
    let (n, d) = (expand(&(n / Sym::mul(dk))), Sym::mul(dv));
    let pn = Poly::from_sym(&expand(&n), x)?;
    // d = f^k with f irreducible.
    let (base, k) = match d.node() {
        Node::Pow(b, k) => (b.clone(), k.as_i64()?),
        _ => (d.clone(), 1),
    };
    let (dc, base_poly) = {
        let pd = Poly::from_sym(&expand(&base), x)?;
        (BigRational::one(), pd)
    };
    let _ = dc;
    let xv = Sym::var(x);
    let fsym = base_poly.to_sym(&xv);
    match base_poly.deg() {
        1 => {
            let a = Sym::ratio(base_poly.c[1].clone());
            let num = Sym::ratio(pn.coeff(0));
            if k == 1 {
                Some(num * Sym::func(Func::Abs, fsym).ln() / a)
            } else {
                Some(num * Sym::pow(fsym, Sym::int(1 - k)) / (a * Sym::int(1 - k)))
            }
        }
        2 if k == 1 => {
            // (Bx + C)/(a x² + b x + c)
            let (a, b, c) = (
                base_poly.c[2].clone(),
                base_poly.c[1].clone(),
                base_poly.c[0].clone(),
            );
            let bb = pn.coeff(1);
            let cc = pn.coeff(0);
            // B/(2a) · ln|f| + (C − B b/(2a)) ∫ 1/f
            let two = BigRational::from_integer(2.into());
            let log_coef = &bb / (&two * &a);
            let rest = &cc - &bb * &b / (&two * &a);
            let disc = &b * &b - BigRational::from_integer(4.into()) * &a * &c;
            let mut out = Vec::new();
            if !log_coef.is_zero() {
                out.push(Sym::ratio(log_coef) * Sym::func(Func::Abs, fsym.clone()).ln());
            }
            if !rest.is_zero() {
                if disc.is_negative() {
                    // ∫ 1/f = 2/√(−Δ) · atan((2a x + b)/√(−Δ))
                    let s = Sym::ratio(-disc).sqrt();
                    let arg = (Sym::ratio(&two * &a) * &xv + Sym::ratio(b)) / &s;
                    out.push(Sym::ratio(rest) * Sym::int(2) / &s * arg.apply(Func::Atan));
                } else {
                    return None;
                }
            }
            Some(Sym::add(out))
        }
        2 => {
            // (Bx + C)/f^k, f = a x² + b x + c irreducible, k ≥ 2:
            // B/(2a)·f^(1−k)/(1−k) + (C − B b/(2a))·I_k with the reduction
            // I_k = (2ax + b)/((k−1)Δ f^(k−1)) + 2(2k−3)a/((k−1)Δ)·I_(k−1),
            // Δ = 4ac − b² > 0 (Hermite reduction for one quadratic).
            let (a, b, c) = (
                base_poly.c[2].clone(),
                base_poly.c[1].clone(),
                base_poly.c[0].clone(),
            );
            let q = |n: i64| BigRational::from_integer(n.into());
            let delta = q(4) * &a * &c - &b * &b;
            if !delta.is_positive() || !(2..=12).contains(&k) {
                return None;
            }
            let (bb, cc) = (pn.coeff(1), pn.coeff(0));
            let log_coef = &bb / (q(2) * &a);
            let rest = &cc - &bb * &b / (q(2) * &a);
            let lin = Sym::ratio(q(2) * &a) * &xv + Sym::ratio(b.clone());
            let s = Sym::ratio(delta.clone()).sqrt();
            let mut ik = Sym::int(2) / &s * (&lin / &s).apply(Func::Atan);
            for j in 2..=k {
                let jj = q(j - 1);
                ik = &lin / (Sym::ratio(&jj * &delta) * fsym.powi(j - 1))
                    + Sym::ratio(q(2) * q(2 * j - 3) * &a / (&jj * &delta)) * ik;
            }
            let mut out = Vec::new();
            if !log_coef.is_zero() {
                out.push(Sym::ratio(log_coef) * fsym.powi(1 - k) / Sym::int(1 - k));
            }
            if !rest.is_zero() {
                out.push(Sym::ratio(rest) * ik);
            }
            record("reduction for powers of a quadratic (Hermite)", || {
                (Term::integral(t, x), Sym::add(out.clone()))
            });
            Some(Sym::add(out))
        }
        _ => None,
    }
}

/// `a x² + b x + c = a (x + h)² + k` with rational coefficients:
/// `(a, h, k)`.
fn complete_square(q: &Sym, x: &str) -> Option<(BigRational, BigRational, BigRational)> {
    let c = sym_coeffs(&expand(q), x)?;
    if c.len() != 3 {
        return None;
    }
    let (a, b, k0) = (
        c[2].as_rational()?,
        c[1].as_rational()?,
        c[0].as_rational()?,
    );
    if a.is_zero() {
        return None;
    }
    let two = BigRational::from_integer(2.into());
    let h = &b / (&two * &a);
    let k = &k0 - &a * &h * &h;
    Some((a, h, k))
}

/// `∫ (p x + q)/√(a x² + b x + c) = (p/a)·√(…) + (q − p b/(2a))·∫ 1/√(…)`.
fn linear_over_sqrt_quadratic(e: &Sym, x: &str) -> Option<Sym> {
    let mut lin = Vec::new();
    let mut root = None;
    for f in e.factors() {
        let (b, n) = f.base_exp();
        if n.as_rational() == Some(BigRational::new((-1).into(), 2.into())) && b.has_var(x) {
            if root.replace(b).is_some() {
                return None;
            }
        } else {
            lin.push(f);
        }
    }
    let quad = root?;
    let l = Sym::mul(lin);
    let lc = sym_coeffs(&expand(&l), x)?;
    if lc.len() != 2 {
        return None;
    }
    let (p, q0) = (lc[1].as_rational()?, lc[0].as_rational()?);
    let (a, h, _) = complete_square(&quad, x)?;
    // q − p b/(2a) with b = 2 a h
    let rest = &q0 - &p * &h;
    let mut out = vec![Sym::ratio(&p / &a) * quad.sqrt()];
    if !rest.is_zero() {
        out.push(Sym::ratio(rest) * inverse_sqrt_quadratic(&quad.sqrt().recip(), x)?);
    }
    let r = Sym::add(out);
    record("linear over the root of a quadratic", || {
        (Term::integral(e, x), r.clone())
    });
    Some(r)
}

/// `∫ 1/√(a x² + b x + c)` → asin / asinh / acosh forms of the completed
/// square `a (x + h)² + k`.
fn inverse_sqrt_quadratic(e: &Sym, x: &str) -> Option<Sym> {
    let (b, n) = e.base_exp();
    if n.as_rational()? != BigRational::new((-1).into(), 2.into()) {
        return None;
    }
    let (a, h, k) = complete_square(&b, x)?;
    if k.is_zero() {
        return None;
    }
    let xv = Sym::var(x) + Sym::ratio(h);
    let sa = Sym::ratio(a.abs()).sqrt();
    let sk = Sym::ratio(k.abs()).sqrt();
    let t = &sa * &xv / &sk;
    let r = match (a.is_positive(), k.is_positive()) {
        (false, true) => t.apply(Func::Asin) / sa,
        (true, true) => t.apply(Func::Asinh) / sa,
        (true, false) => t.apply(Func::Acosh) / sa,
        _ => return None,
    };
    record("inverse trigonometric form", || {
        (Term::integral(e, x), r.clone())
    });
    Some(r)
}

/// `∫ e^(ax+b)·sin(cx+d)` and `cos` (cyclic integration by parts):
/// `e^u (a sin v − c cos v)/(a² + c²)`, `e^u (a cos v + c sin v)/(a² + c²)`.
fn exp_trig(e: &Sym, x: &str) -> Option<Sym> {
    let fs = e.factors();
    let mut konst = Vec::new();
    let mut ex: Option<(Sym, Sym)> = None;
    let mut tr: Option<(Func, Sym)> = None;
    for f in fs {
        if !f.has_var(x) {
            konst.push(f);
            continue;
        }
        match f.node() {
            Node::Pow(b, u) if matches!(b.node(), Node::Const(Const::E)) && ex.is_none() => {
                ex = Some((f.clone(), u.clone()));
            }
            Node::Fn(g @ (Func::Sin | Func::Cos), v) if tr.is_none() => tr = Some((*g, v.clone())),
            _ => return None,
        }
    }
    let ((ef, u), (g, v)) = (ex?, tr?);
    let (a, _) = linear(&u, x)?;
    let (c, _) = linear(&v, x)?;
    let den = a.powi(2) + c.powi(2);
    let (s, co) = (v.apply(Func::Sin), v.apply(Func::Cos));
    let inner = if g == Func::Sin {
        &a * &s - &c * &co
    } else {
        &a * &co + &c * &s
    };
    Some(Sym::mul(konst) * ef * inner / den)
}

/// `∫ √(k + a x²)` for rational `a`, `k` (trigonometric / hyperbolic
/// substitution).
fn sqrt_quadratic(e: &Sym, x: &str) -> Option<Sym> {
    let (konst, rest): (Vec<Sym>, Vec<Sym>) = e.factors().into_iter().partition(|f| !f.has_var(x));
    if rest.len() != 1 {
        return None;
    }
    let (b, n) = rest[0].base_exp();
    if n.as_rational()? != BigRational::new(1.into(), 2.into()) {
        return None;
    }
    // Completed square a (x + h)² + k: the forms below in x + h.
    let (a, h, k) = complete_square(&b, x)?;
    if k.is_zero() {
        return None;
    }
    let xv = Sym::var(x) + Sym::ratio(h);
    let root = rest[0].clone();
    // u = √|a|·x, so √(k + a x²) = √(k ± u²); ∫ dx = (1/√|a|) ∫ du.
    let sa = Sym::ratio(a.abs()).sqrt();
    let u = &sa * &xv;
    let kk = Sym::ratio(k.abs());
    let sk = kk.sqrt();
    let half = Sym::half();
    let main = &half * &xv * &root;
    let r = match (a.is_positive(), k.is_positive()) {
        // √(k − u²): x/2·√… + k/(2√|a|)·asin(u/√k)
        (false, true) => main + &half * &kk / &sa * (u / &sk).apply(Func::Asin),
        // √(k + u²): x/2·√… + k/(2√a)·asinh(u/√k)
        (true, true) => main + &half * &kk / &sa * (u / &sk).apply(Func::Asinh),
        // √(u² − |k|): x/2·√… − |k|/(2√a)·acosh(u/√|k|)
        (true, false) => main - &half * &kk / &sa * (u / &sk).apply(Func::Acosh),
        _ => return None,
    };
    Some(Sym::mul(konst) * r)
}

/// A point strictly inside `(a, b)` where `f` has a non-removable
/// singularity (pole, log singularity, `tan` asymptote), if any.
pub fn interior_singularity(f: &Sym, x: &str, a: &Sym, b: &Sym) -> Option<Sym> {
    use super::limit::{Dir, Lim, Point, as_infinity, limit};
    use super::solve::{Solution, SolveOptions, solve};
    let num = |s: &Sym| match as_infinity(s) {
        Some(k) => Some(if k > 0 {
            f64::INFINITY
        } else {
            f64::NEG_INFINITY
        }),
        None => super::approx::approx_f64(s),
    };
    let (lo, hi) = (num(a)?, num(b)?);
    let (lo, hi) = if lo <= hi { (lo, hi) } else { (hi, lo) };
    let mut zs: Vec<Sym> = Vec::new();
    let den = numer_denom(&cancel(f)).1;
    if den.has_var(x) {
        zs.push(den);
    }
    fn collect(e: &Sym, x: &str, out: &mut Vec<Sym>) {
        match e.node() {
            Node::Pow(b, n)
                if b.has_var(x) && n.as_num().is_some_and(|n| n.is_real() && n.is_negative()) =>
            {
                out.push(b.clone());
            }
            Node::Fn(Func::Ln, u) if u.has_var(x) => out.push(u.clone()),
            Node::Fn(Func::Tan, u) if u.has_var(x) => out.push(u.apply(Func::Cos)),
            _ => {}
        }
        for c in e.children() {
            collect(&c, x, out);
        }
    }
    collect(f, x, &mut zs);
    let opts = SolveOptions {
        complex: false,
        domain: Some((lo.max(-1e6), hi.min(1e6))),
    };
    for z in zs {
        let Ok(Solution::Values(vals)) = solve(&z, x, &opts) else {
            continue;
        };
        for v in vals {
            let Some(t) = super::approx::approx_f64(&v) else {
                continue;
            };
            let eps = 1e-12 * t.abs().max(1.0);
            if t > lo + eps && t < hi - eps {
                // Removable (sin x / x) when the two-sided limit is finite.
                if let Ok(Lim::Fin(_)) = limit(f, x, &Point::Finite(v.clone()), Dir::Both) {
                    continue;
                }
                return Some(v);
            }
        }
    }
    None
}

/// Candidate inner functions for `u = g(x)`.
fn kernels(e: &Sym, x: &str, out: &mut Vec<Sym>) {
    if !e.has_var(x) {
        return;
    }
    match e.node() {
        Node::Fn(_, a) => {
            if a.as_var().is_none() && !out.contains(a) {
                out.push(a.clone());
            }
            if !out.contains(e) {
                out.push(e.clone());
            }
        }
        Node::Pow(b, n) => {
            if b.as_var().is_none() && b.has_var(x) && !out.contains(b) {
                out.push(b.clone());
            }
            if n.has_var(x) && !out.contains(n) {
                out.push(n.clone());
            }
            if !b.has_var(x) && !out.contains(e) {
                out.push(e.clone());
            }
        }
        _ => {}
    }
    for c in e.children() {
        kernels(&c, x, out);
    }
}

/// `∫ h(g(x))·g'(x) dx = H(g(x))`.
fn substitution(e: &Sym, x: &str, depth: u32) -> Option<Sym> {
    let mut ks = Vec::new();
    kernels(e, x, &mut ks);
    ks.sort_by_key(|k| std::cmp::Reverse(k.size()));
    let t = Sym::var("_u");
    for u in ks {
        if linear(&u, x).is_some() {
            continue;
        }
        let Ok(du) = quiet(|| diff(&u, x)) else {
            continue;
        };
        if du.is_exact_zero() {
            continue;
        }
        let q = quiet(|| cancel(&(e / &du)));
        let h = q.replace(&u, &t);
        let h = if h.has_var(x) {
            // u = x^n: x^n appears as powers; try expressing x via u.
            let h2 = quiet(|| simplify(&q)).replace(&u, &t);
            if h2.has_var(x) {
                continue;
            }
            h2
        } else {
            h
        };
        let found = attempt(|| {
            record_note("substitution", || {
                (
                    Term::integral(e, x),
                    Term::integral(&h, "_u"),
                    format!("u = {u}, du = {du} d{x}"),
                )
            });
            let hint = int_rec(&h, "_u", depth + 1)?;
            let r = hint.subs("_u", &u);
            record_note("back-substitute", || {
                (hint.clone(), r.clone(), format!("u = {u}"))
            });
            Some(r)
        });
        if found.is_some() {
            return found;
        }
    }
    None
}

/// `∫ t1 dx ± ∫ t2 dx …` in display order, subtracting negative terms.
fn integral_sum(ts: &[Sym], x: &str) -> Term {
    Term::Combo(
        super::print::display_terms(ts)
            .iter()
            .map(|t| {
                if t.is_negative_term() {
                    (true, Term::integral(&-t, x))
                } else {
                    (false, Term::integral(t, x))
                }
            })
            .collect(),
    )
}

/// Polynomial factor and the rest of a product.
fn split_poly(e: &Sym, x: &str) -> Option<(Sym, Sym)> {
    let mut poly = Vec::new();
    let mut other = Vec::new();
    for f in e.factors() {
        if super::poly::is_poly_in(&f, x) {
            poly.push(f);
        } else {
            other.push(f);
        }
    }
    if poly.is_empty() || other.len() != 1 {
        return None;
    }
    Some((Sym::mul(poly), other.pop()?))
}

/// Integration by parts.
fn by_parts(e: &Sym, x: &str, depth: u32) -> Option<Sym> {
    let (p, g) = split_poly(e, x)?;
    let exp_like = match g.node() {
        Node::Pow(b, _) => !b.has_var(x),
        Node::Fn(Func::Sin | Func::Cos | Func::Sinh | Func::Cosh, _) => true,
        _ => false,
    };
    let log_like = matches!(
        g.node(),
        Node::Fn(
            Func::Ln | Func::Atan | Func::Asin | Func::Acos | Func::Asinh | Func::Atanh,
            _
        )
    ) || matches!(g.node(), Node::Pow(b, _) if matches!(b.node(), Node::Fn(Func::Ln, _)));
    if exp_like {
        // ∫ p g = p G − ∫ p' G
        let gi = table(&g, x)?;
        let dp = quiet(|| diff(&p, x)).ok()?;
        let next = quiet(|| expand(&(&dp * &gi)));
        record_note("integration by parts", || {
            (
                Term::integral(e, x),
                Term::Combo(vec![
                    (false, Term::Expr(&p * &gi)),
                    (true, Term::integral(&next, x)),
                ]),
                format!("u = {p}, dv = {g} d{x}: ∫ u dv = u·v − ∫ v du"),
            )
        });
        let rest = if dp.is_exact_zero() {
            Sym::zero()
        } else {
            int_rec(&next, x, depth + 1)?
        };
        let r = &p * &gi - rest;
        return Some(r);
    }
    if log_like {
        // ∫ p g = P g − ∫ P g'
        let pi = quiet(|| int_rec(&p, x, depth + 1))?;
        let dg = quiet(|| diff(&g, x)).ok()?;
        let inner = quiet(|| cancel(&(&pi * dg)));
        record_note("integration by parts", || {
            (
                Term::integral(e, x),
                Term::Combo(vec![
                    (false, Term::Expr(&pi * &g)),
                    (true, Term::integral(&inner, x)),
                ]),
                format!("u = {g}, dv = {p} d{x}: ∫ u dv = u·v − ∫ v du"),
            )
        });
        let rest = int_rec(&inner, x, depth + 1)?;
        let r = &pi * &g - rest;
        return Some(r);
    }
    None
}

/// Power reduction: `sin² = (1 − cos 2u)/2`, `cos² = (1 + cos 2u)/2`,
/// odd powers `sin^(2k+1) = sin·(1 − cos²)^k`.
fn trig_powers(e: &Sym, x: &str, depth: u32) -> Option<Sym> {
    fn rewrite(e: &Sym) -> Sym {
        let m = if e.children().is_empty() {
            e.clone()
        } else {
            e.map(&mut rewrite)
        };
        if let Node::Pow(b, n) = m.node()
            && let Node::Fn(f @ (Func::Sin | Func::Cos), u) = b.node()
            && let Some(k) = n.as_i64()
            && k >= 2
        {
            let other = if *f == Func::Sin {
                Func::Cos
            } else {
                Func::Sin
            };
            if k % 2 == 1 {
                // f^(2j+1) = f·(1 − g²)^j
                let base = Sym::one() - u.apply(other).powi(2);
                return Sym::mul(vec![b.clone(), base.powi(k / 2)]);
            }
            let sign = if *f == Func::Sin { -1 } else { 1 };
            let half =
                (Sym::one() + Sym::int(sign) * (Sym::int(2) * u).apply(Func::Cos)) / Sym::int(2);
            return half.powi(k / 2);
        }
        m
    }
    let r = rewrite(e);
    if r == *e {
        // sin(a)·cos(b) products → sums.
        return product_to_sum(e, x, depth);
    }
    let ex = quiet(|| expand(&r));
    record("power reduction", || {
        (Term::integral(e, x), Term::integral(&ex, x))
    });
    int_rec(&ex, x, depth + 1)
}

/// `sin a cos b = (sin(a+b) + sin(a−b))/2` and friends.
fn product_to_sum(e: &Sym, x: &str, depth: u32) -> Option<Sym> {
    let fs = e.factors();
    let trig: Vec<(Func, Sym)> = fs
        .iter()
        .filter_map(|f| match f.node() {
            Node::Fn(g @ (Func::Sin | Func::Cos), u) => Some((*g, u.clone())),
            _ => None,
        })
        .collect();
    if trig.len() != 2 || fs.len() != 2 {
        return None;
    }
    let ((f1, a), (f2, b)) = (trig[0].clone(), trig[1].clone());
    let half = Sym::half();
    let r = match (f1, f2) {
        (Func::Sin, Func::Cos) => half * ((&a + &b).apply(Func::Sin) + (&a - &b).apply(Func::Sin)),
        (Func::Cos, Func::Sin) => half * ((&a + &b).apply(Func::Sin) - (&a - &b).apply(Func::Sin)),
        (Func::Sin, Func::Sin) => half * ((&a - &b).apply(Func::Cos) - (&a + &b).apply(Func::Cos)),
        (Func::Cos, Func::Cos) => half * ((&a - &b).apply(Func::Cos) + (&a + &b).apply(Func::Cos)),
        _ => return None,
    };
    let ex = quiet(|| expand(&r));
    if ex == *e {
        return None;
    }
    record("product to sum", || {
        (Term::integral(e, x), Term::integral(&ex, x))
    });
    int_rec(&ex, x, depth + 1)
}
