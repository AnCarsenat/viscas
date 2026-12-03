//! Matrix, vector and number-theory builtins.
//!
//! Matrices are numeric [`Matrix`] values or lists of equal-length lists
//! whose entries are numbers or symbolic expressions; results with only
//! numeric entries are [`Value::Matrix`], others lists of lists. Vectors
//! are lists or points.

use num_bigint::BigInt;
use num_integer::Integer;
use num_traits::{One, Signed, ToPrimitive, Zero};

use super::error::{ErrorKind, EvalError, EvalResult, NumSpan};
use super::interp::Evaluator;
use super::value::{Matrix, Value};
use crate::cas::{Sym, linalg as la};
use crate::number::{Number, NumberError, is_prime};
use crate::syntax::Span;

fn entry(v: &Value, span: Span) -> EvalResult<Sym> {
    v.as_sym().ok_or_else(|| {
        EvalError::ty(
            format!(
                "matrix entries must be numbers or expressions, got a {}",
                v.type_name()
            ),
            span,
        )
    })
}

/// A matrix argument.
fn to_mat(v: &Value, span: Span) -> EvalResult<la::Mat> {
    match v {
        Value::Matrix(m) => Ok((0..m.rows)
            .map(|r| m.row(r).iter().cloned().map(Sym::num).collect())
            .collect()),
        Value::List(rows) if !rows.is_empty() => {
            let mut out = Vec::with_capacity(rows.len());
            let mut width = None;
            for r in rows {
                let Value::List(items) = r else {
                    return Err(EvalError::ty("expected a matrix (a list of rows)", span));
                };
                if *width.get_or_insert(items.len()) != items.len() || items.is_empty() {
                    return Err(EvalError::ty("matrix rows must have the same length", span));
                }
                out.push(
                    items
                        .iter()
                        .map(|x| entry(x, span))
                        .collect::<EvalResult<Vec<_>>>()?,
                );
            }
            Ok(out)
        }
        other => Err(EvalError::ty(
            format!("expected a matrix, got a {}", other.type_name()),
            span,
        )),
    }
}

/// A vector argument (list or point).
fn to_vec(v: &Value, span: Span) -> EvalResult<Vec<Sym>> {
    match v {
        Value::List(items) | Value::Tuple(items) => items.iter().map(|x| entry(x, span)).collect(),
        Value::Matrix(m) if m.cols == 1 || m.rows == 1 => {
            Ok(m.data.iter().cloned().map(Sym::num).collect())
        }
        other => Err(EvalError::ty(
            format!("expected a vector, got a {}", other.type_name()),
            span,
        )),
    }
}

/// Matrix product with symbolic entries (`A·B`, `A·v`); shape
/// mismatches are errors.
pub(crate) fn symbolic_matmul(
    ev: &mut Evaluator<'_>,
    a: &Value,
    b: &Value,
    span: Span,
) -> EvalResult<Value> {
    let am = to_mat(a, span)?;
    let (rows, cols) = (am.len(), am.first().map_or(0, |r| r.len()));
    let shape_err = |what: String| {
        EvalError::other(
            format!("cannot multiply a {rows}×{cols} matrix by {what}"),
            span,
        )
    };
    ev.charge((rows * cols) as u64, span)?;
    if let Some((r, c)) = super::ops::matrix_shape(b) {
        let bm = to_mat(b, span)?;
        let p = la::mul(&am, &bm).ok_or_else(|| shape_err(format!("a {r}×{c} matrix")))?;
        return from_mat(ev, p, span);
    }
    let v = to_vec(b, span)?;
    if v.len() != cols {
        return Err(shape_err(format!("a vector of length {}", v.len())));
    }
    let col: la::Mat = v.into_iter().map(|x| vec![x]).collect();
    let p = la::mul(&am, &col).ok_or_else(|| shape_err("a vector".into()))?;
    from_vec(ev, p.into_iter().map(|mut r| r.remove(0)).collect(), span)
}

fn sym_value(ev: &Evaluator<'_>, s: Sym, span: Span) -> EvalResult<Value> {
    ev.sym_result(s, false, span)
}

fn from_vec(ev: &Evaluator<'_>, v: Vec<Sym>, span: Span) -> EvalResult<Value> {
    Ok(Value::List(
        v.into_iter()
            .map(|s| sym_value(ev, s, span))
            .collect::<EvalResult<_>>()?,
    ))
}

fn from_mat(ev: &Evaluator<'_>, m: la::Mat, span: Span) -> EvalResult<Value> {
    let rows: Vec<Value> = m
        .into_iter()
        .map(|r| from_vec(ev, r, span))
        .collect::<EvalResult<_>>()?;
    Ok(match Matrix::from_rows(&rows) {
        Some(m) => Value::Matrix(m),
        None => Value::List(rows),
    })
}

fn square(m: &la::Mat, span: Span) -> EvalResult<()> {
    if m.iter().any(|r| r.len() != m.len()) {
        return Err(EvalError::ty("the matrix must be square", span));
    }
    Ok(())
}

pub(super) fn b_det(ev: &mut Evaluator<'_>, args: Vec<Value>, span: Span) -> EvalResult<Value> {
    let m = to_mat(&args[0], span)?;
    square(&m, span)?;
    let d = la::det(&m).map_err(|e| la_err(e, span))?;
    sym_value(ev, d, span)
}

/// A linear-algebra failure: size limits and undecidable pivots.
fn la_err(e: String, span: Span) -> EvalError {
    EvalError::other(e, span)
}

/// The display format shared by every symbolic linear-algebra result
/// that needed assumptions (`linsolve`, `inv`, `rref`, `rank`,
/// `nullspace`, `eigenvectors`): the result's entries (or the result
/// itself when it is a scalar), then the conditions `f ≠ 0`, then — when
/// some of them make the matrix singular — a note `"singular when f = 0"`.
fn with_conditions(
    ev: &Evaluator<'_>,
    v: Value,
    conds: la::Conditions,
    span: Span,
) -> EvalResult<Value> {
    if conds.is_empty() {
        return Ok(v);
    }
    let mut items = match v {
        Value::List(items) => items,
        Value::Matrix(m) => (0..m.rows)
            .map(|r| Value::List(m.row(r).iter().cloned().map(Value::Number).collect()))
            .collect(),
        other => vec![other],
    };
    for c in conds.assume {
        items.push(sym_value(ev, c, span)?);
    }
    if !conds.singular.is_empty() {
        let cases: Vec<String> = conds.singular.iter().map(|f| format!("{f} = 0")).collect();
        items.push(Value::Str(format!("singular when {}", cases.join(" or "))));
    }
    Ok(Value::List(items))
}

pub(super) fn b_inv(ev: &mut Evaluator<'_>, args: Vec<Value>, span: Span) -> EvalResult<Value> {
    let m = to_mat(&args[0], span)?;
    square(&m, span)?;
    let (i, conds) = la::inverse_full(&m)
        .map_err(|e| la_err(e, span))?
        .ok_or_else(|| EvalError::number(NumberError::Domain("the matrix is singular"), span))?;
    let v = from_mat(ev, i, span)?;
    with_conditions(ev, v, conds, span)
}

pub(super) fn b_rank(ev: &mut Evaluator<'_>, args: Vec<Value>, span: Span) -> EvalResult<Value> {
    let m = to_mat(&args[0], span)?;
    let (_, pivots, conds) = la::rref_conditions(&m).map_err(|e| la_err(e, span))?;
    let r = Value::num(Number::from(pivots.len() as u64));
    with_conditions(ev, r, conds, span)
}

pub(super) fn b_rref(ev: &mut Evaluator<'_>, args: Vec<Value>, span: Span) -> EvalResult<Value> {
    let m = to_mat(&args[0], span)?;
    let (r, _, conds) = la::rref_conditions(&m).map_err(|e| la_err(e, span))?;
    let v = from_mat(ev, r, span)?;
    with_conditions(ev, v, conds, span)
}

pub(super) fn b_trace(ev: &mut Evaluator<'_>, args: Vec<Value>, span: Span) -> EvalResult<Value> {
    let m = to_mat(&args[0], span)?;
    square(&m, span)?;
    sym_value(ev, la::trace(&m).expect("square"), span)
}

pub(super) fn b_nullspace(
    ev: &mut Evaluator<'_>,
    args: Vec<Value>,
    span: Span,
) -> EvalResult<Value> {
    let m = to_mat(&args[0], span)?;
    let (basis, conds) = la::nullspace_full(&m).map_err(|e| la_err(e, span))?;
    let v = Value::List(
        basis
            .into_iter()
            .map(|v| from_vec(ev, v, span))
            .collect::<EvalResult<_>>()?,
    );
    with_conditions(ev, v, conds, span)
}

pub(super) fn b_identity(
    _ev: &mut Evaluator<'_>,
    args: Vec<Value>,
    span: Span,
) -> EvalResult<Value> {
    let n = match &args[0] {
        Value::Number(n) => n.integer_value().ok().and_then(|k| k.to_usize()),
        _ => None,
    }
    .filter(|&n| (1..=1000).contains(&n))
    .ok_or_else(|| EvalError::other("identity(n) needs an integer 1 ≤ n ≤ 1000", span))?;
    let rows: Vec<Value> = (0..n)
        .map(|i| {
            Value::List(
                (0..n)
                    .map(|j| Value::num(Number::from(i64::from(i == j))))
                    .collect(),
            )
        })
        .collect();
    Ok(Value::Matrix(Matrix::from_rows(&rows).expect("numeric")))
}

pub(super) fn b_charpoly(
    ev: &mut Evaluator<'_>,
    args: Vec<Value>,
    span: Span,
) -> EvalResult<Value> {
    let m = to_mat(&args[0], span)?;
    square(&m, span)?;
    let var = match args.get(1) {
        Some(Value::Expr(s)) if s.sym().as_var().is_some() => {
            s.sym().as_var().expect("var").to_string()
        }
        Some(other) => {
            return Err(EvalError::ty(
                format!("expected a variable name, got a {}", other.type_name()),
                span,
            ));
        }
        None => "λ".to_string(),
    };
    sym_value(
        ev,
        la::charpoly(&m, &var).map_err(|e| la_err(e, span))?,
        span,
    )
}

pub(super) fn b_eigenvalues(
    ev: &mut Evaluator<'_>,
    args: Vec<Value>,
    span: Span,
) -> EvalResult<Value> {
    let m = to_mat(&args[0], span)?;
    square(&m, span)?;
    let vals = la::eigenvalues(&m, ev.opts.complex).map_err(|e| la_err(e, span))?;
    from_vec(ev, vals, span)
}

/// `[[λ, multiplicity, [v1, v2, …]], …]`
pub(super) fn b_eigenvectors(
    ev: &mut Evaluator<'_>,
    args: Vec<Value>,
    span: Span,
) -> EvalResult<Value> {
    let m = to_mat(&args[0], span)?;
    square(&m, span)?;
    let (res, assume) = la::eigenvectors_full(&m, ev.opts.complex).map_err(|e| la_err(e, span))?;
    let mut out = Vec::with_capacity(res.len());
    for (l, mult, basis) in res {
        let vecs = basis
            .into_iter()
            .map(|v| from_vec(ev, v, span))
            .collect::<EvalResult<Vec<_>>>()?;
        out.push(Value::List(vec![
            sym_value(ev, l, span)?,
            Value::num(Number::from(mult as u64)),
            Value::List(vecs),
        ]));
    }
    let conds = la::Conditions {
        assume,
        singular: Vec::new(),
    };
    with_conditions(ev, Value::List(out), conds, span)
}

pub(super) fn b_linsolve(
    ev: &mut Evaluator<'_>,
    args: Vec<Value>,
    span: Span,
) -> EvalResult<Value> {
    let a = to_mat(&args[0], span)?;
    let b = to_vec(&args[1], span)?;
    match la::linsolve(&a, &b).map_err(|e| la_err(e, span))? {
        // Conditions on symbolic pivots follow the solution (`a + 1 ≠ 0`).
        Some(sol) => {
            let v = from_vec(ev, sol.x, span)?;
            let conds = la::Conditions {
                assume: sol.assumptions,
                singular: sol.singular,
            };
            with_conditions(ev, v, conds, span)
        }
        None => Ok(Value::List(Vec::new())),
    }
}

/// `inner(u, v) = Σ conj(uᵢ)·vᵢ` (Hermitian; symbols are treated as real).
pub(super) fn b_inner(ev: &mut Evaluator<'_>, args: Vec<Value>, span: Span) -> EvalResult<Value> {
    let (u, v) = (to_vec(&args[0], span)?, to_vec(&args[1], span)?);
    let d =
        la::inner(&u, &v).ok_or_else(|| EvalError::other("vectors of different lengths", span))?;
    sym_value(ev, d, span)
}

pub(super) fn b_dot(ev: &mut Evaluator<'_>, args: Vec<Value>, span: Span) -> EvalResult<Value> {
    let (u, v) = (to_vec(&args[0], span)?, to_vec(&args[1], span)?);
    let d =
        la::dot(&u, &v).ok_or_else(|| EvalError::other("vectors of different lengths", span))?;
    sym_value(ev, d, span)
}

pub(super) fn b_cross(ev: &mut Evaluator<'_>, args: Vec<Value>, span: Span) -> EvalResult<Value> {
    let (u, v) = (to_vec(&args[0], span)?, to_vec(&args[1], span)?);
    let c =
        la::cross(&u, &v).ok_or_else(|| EvalError::other("cross needs two 3D vectors", span))?;
    let point = matches!(args[0], Value::Tuple(_));
    let vals = c
        .into_iter()
        .map(|s| sym_value(ev, s, span))
        .collect::<EvalResult<Vec<_>>>()?;
    Ok(if point {
        Value::Tuple(vals)
    } else {
        Value::List(vals)
    })
}

pub(super) fn b_norm(ev: &mut Evaluator<'_>, args: Vec<Value>, span: Span) -> EvalResult<Value> {
    let entries = match &args[0] {
        Value::Matrix(_) | Value::List(_) if to_mat(&args[0], span).is_ok() => {
            to_mat(&args[0], span)?.into_iter().flatten().collect()
        }
        other => to_vec(other, span)?,
    };
    sym_value(ev, la::norm(&entries), span)
}

// ----- number theory -----------------------------------------------------------

fn int_arg(ev: &Evaluator<'_>, v: &Value, span: Span) -> EvalResult<BigInt> {
    let n = ev.expect_num(v.clone(), span)?;
    n.integer_value().map_err(|_| {
        EvalError::new(
            ErrorKind::Number(NumberError::NotInteger),
            "expected an integer",
            span,
        )
    })
}

fn int_value(n: BigInt) -> Value {
    Value::Number(Number::Integer(n))
}

pub(super) fn b_nextprime(
    ev: &mut Evaluator<'_>,
    args: Vec<Value>,
    span: Span,
) -> EvalResult<Value> {
    let mut n = int_arg(ev, &args[0], span)? + 1;
    if n < BigInt::from(2) {
        n = BigInt::from(2);
    }
    loop {
        ev.tick(span)?;
        if is_prime(&n).at(span)? {
            return Ok(int_value(n));
        }
        n += 1;
    }
}

pub(super) fn b_prevprime(
    ev: &mut Evaluator<'_>,
    args: Vec<Value>,
    span: Span,
) -> EvalResult<Value> {
    let mut n = int_arg(ev, &args[0], span)? - 1;
    loop {
        if n < BigInt::from(2) {
            let mut e = EvalError::number(NumberError::Domain("no prime below"), span);
            e.message = format!("no prime below {}", &n + 1);
            return Err(e);
        }
        ev.tick(span)?;
        if is_prime(&n).at(span)? {
            return Ok(int_value(n));
        }
        n -= 1;
    }
}

fn positive(ev: &Evaluator<'_>, v: &Value, span: Span) -> EvalResult<BigInt> {
    let n = int_arg(ev, v, span)?;
    if !n.is_positive() {
        return Err(EvalError::number(
            NumberError::Domain("expected a positive integer"),
            span,
        ));
    }
    Ok(n)
}

pub(super) fn b_totient(ev: &mut Evaluator<'_>, args: Vec<Value>, span: Span) -> EvalResult<Value> {
    let n = positive(ev, &args[0], span)?;
    let mut phi = n.clone();
    for (p, _) in crate::number::factorize(&n).at(span)? {
        phi = phi / &p * (&p - 1u32);
    }
    Ok(int_value(phi))
}

pub(super) fn b_divisors(
    ev: &mut Evaluator<'_>,
    args: Vec<Value>,
    span: Span,
) -> EvalResult<Value> {
    let n = positive(ev, &args[0], span)?;
    let ds = crate::cas::poly::divisors(&n)
        .ok_or_else(|| EvalError::number(NumberError::Limit, span))?;
    Ok(Value::List(ds.into_iter().map(int_value).collect()))
}

/// Extended Euclid: `(g, x)` with `a·x ≡ g (mod m)`.
fn ext_gcd(a: &BigInt, m: &BigInt) -> (BigInt, BigInt) {
    let e = a.extended_gcd(m);
    (e.gcd, e.x)
}

fn modinv(a: &BigInt, m: &BigInt) -> Option<BigInt> {
    let (g, x) = ext_gcd(&a.mod_floor(m), m);
    g.is_one().then(|| x.mod_floor(m))
}

pub(super) fn b_modinv(ev: &mut Evaluator<'_>, args: Vec<Value>, span: Span) -> EvalResult<Value> {
    let a = int_arg(ev, &args[0], span)?;
    let m = positive(ev, &args[1], span)?;
    modinv(&a, &m).map(int_value).ok_or_else(|| {
        EvalError::number(
            NumberError::Domain("no inverse: a and m are not coprime"),
            span,
        )
    })
}

pub(super) fn b_modpow(ev: &mut Evaluator<'_>, args: Vec<Value>, span: Span) -> EvalResult<Value> {
    let a = int_arg(ev, &args[0], span)?;
    let e = int_arg(ev, &args[1], span)?;
    let m = positive(ev, &args[2], span)?;
    if m.bits() > MAX_MOD_BITS || e.bits() > MAX_MOD_BITS {
        return Err(EvalError::number(NumberError::Limit, span));
    }
    let base = if e.is_negative() {
        modinv(&a, &m).ok_or_else(|| {
            EvalError::number(
                NumberError::Domain("no inverse: a and m are not coprime"),
                span,
            )
        })?
    } else {
        a.mod_floor(&m)
    };
    Ok(int_value(base.modpow(&e.abs(), &m)))
}

/// Size limit (bits) of moduli and exponents in modular arithmetic.
const MAX_MOD_BITS: u64 = 1 << 16;

/// `crt([r1, r2, …], [m1, m2, …])`: the `x` in `[0, M)` with
/// `x ≡ ri (mod mi)` (moduli need not be coprime when consistent).
pub(super) fn b_crt(ev: &mut Evaluator<'_>, args: Vec<Value>, span: Span) -> EvalResult<Value> {
    let list = |v: &Value| -> EvalResult<Vec<BigInt>> {
        match v {
            Value::List(items) => items.iter().map(|x| int_arg(ev, x, span)).collect(),
            other => Err(EvalError::ty(
                format!("expected a list of integers, got a {}", other.type_name()),
                span,
            )),
        }
    };
    let (rs, ms) = (list(&args[0])?, list(&args[1])?);
    if rs.len() != ms.len() || rs.is_empty() {
        return Err(EvalError::other(
            "crt needs lists of residues and moduli of the same length",
            span,
        ));
    }
    let mut x = BigInt::zero();
    let mut m = BigInt::one();
    for (r, mi) in rs.iter().zip(&ms) {
        ev.tick(span)?;
        if mi.bits() > MAX_MOD_BITS || m.bits() > MAX_MOD_BITS {
            return Err(EvalError::number(NumberError::Limit, span));
        }
        if !mi.is_positive() {
            return Err(EvalError::number(
                NumberError::Domain("moduli must be positive"),
                span,
            ));
        }
        // x + m·t ≡ r (mod mi)
        let g = m.gcd(mi);
        let diff = r - &x;
        if !(&diff % &g).is_zero() {
            return Err(EvalError::number(
                NumberError::Domain("the congruences are inconsistent"),
                span,
            ));
        }
        let mi_g = mi / &g;
        let inv = modinv(&(&m / &g), &mi_g).unwrap_or_else(BigInt::zero);
        let t = ((diff / &g) * inv).mod_floor(&mi_g);
        x += &m * t;
        m = m.lcm(mi);
        x = x.mod_floor(&m);
    }
    Ok(int_value(x))
}
