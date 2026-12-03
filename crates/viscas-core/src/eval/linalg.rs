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
    sym_value(ev, la::det(&m).expect("square"), span)
}

pub(super) fn b_inv(ev: &mut Evaluator<'_>, args: Vec<Value>, span: Span) -> EvalResult<Value> {
    let m = to_mat(&args[0], span)?;
    square(&m, span)?;
    let i = la::inverse(&m)
        .ok_or_else(|| EvalError::number(NumberError::Domain("the matrix is singular"), span))?;
    from_mat(ev, i, span)
}

pub(super) fn b_rank(_ev: &mut Evaluator<'_>, args: Vec<Value>, span: Span) -> EvalResult<Value> {
    let m = to_mat(&args[0], span)?;
    Ok(Value::num(Number::from(la::rank(&m) as u64)))
}

pub(super) fn b_rref(ev: &mut Evaluator<'_>, args: Vec<Value>, span: Span) -> EvalResult<Value> {
    let m = to_mat(&args[0], span)?;
    from_mat(ev, la::rref(&m).0, span)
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
    let basis = la::nullspace(&m);
    Ok(Value::List(
        basis
            .into_iter()
            .map(|v| from_vec(ev, v, span))
            .collect::<EvalResult<_>>()?,
    ))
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
    sym_value(ev, la::charpoly(&m, &var).expect("square"), span)
}

pub(super) fn b_eigenvalues(
    ev: &mut Evaluator<'_>,
    args: Vec<Value>,
    span: Span,
) -> EvalResult<Value> {
    let m = to_mat(&args[0], span)?;
    square(&m, span)?;
    let vals = la::eigenvalues(&m, ev.opts.complex).map_err(|e| EvalError::other(e, span))?;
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
    let res = la::eigenvectors(&m, ev.opts.complex).map_err(|e| EvalError::other(e, span))?;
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
    Ok(Value::List(out))
}

pub(super) fn b_linsolve(
    ev: &mut Evaluator<'_>,
    args: Vec<Value>,
    span: Span,
) -> EvalResult<Value> {
    let a = to_mat(&args[0], span)?;
    let b = to_vec(&args[1], span)?;
    match la::linsolve(&a, &b).map_err(|e| EvalError::other(e, span))? {
        Some(x) => from_vec(ev, x, span),
        None => Ok(Value::List(Vec::new())),
    }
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
            return Err(EvalError::number(
                NumberError::Domain("no prime below 3"),
                span,
            ));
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
