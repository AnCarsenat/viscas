//! Exact linear algebra over symbolic entries: determinant, inverse,
//! reduced row echelon form, rank, nullspace, linear systems,
//! characteristic polynomial, eigenvalues and eigenvectors.
//!
//! Entries are [`Sym`]s (numbers, surds, symbols). A pivot must be
//! provably nonzero: constants are decided exactly or with a relative
//! high-precision test ([`zero_status`]); symbolic entries are simplified
//! first (`sin²t + cos²t − 1` is zero) and otherwise assumed nonzero —
//! those assumptions are returned (`a + 1 ≠ 0`). Undecidable constants
//! are errors, never silently treated as zero. Symbolic matrices are
//! limited to [`MAX_SYMBOLIC_DIM`] rows/columns.

// Index loops read like the textbook elimination algorithms.
#![allow(clippy::needless_range_loop)]

use std::cmp::Ordering;

use super::algebra::{cancel, expand, factor, numer_denom};
use super::approx::{approx, approx_f64};
use super::expr::{Func, Node, Sym, work_prec};
use super::simplify::simplify;
use super::solve::roots;
use super::steps::{Term, enabled, record, record_note};
use crate::number::Number;
use crate::syntax::CmpOp;

/// A dense matrix (rows of equal length).
pub type Mat = Vec<Vec<Sym>>;

/// Largest dimension of a matrix with symbolic entries.
pub const MAX_SYMBOLIC_DIM: usize = 12;

type R<T> = Result<T, String>;

fn tidy(s: &Sym) -> Sym {
    if s.is_num() {
        return s.clone();
    }
    let c = cancel(s);
    if c.is_constant() {
        let t = simplify(&c);
        if t.size() <= c.size() {
            return t;
        }
    }
    c
}

/// Is `s` zero? `Some(true)` zero, `Some(false)` nonzero (for symbolic
/// entries: not identically zero), `None` undecidable.
pub fn zero_status(s: &Sym) -> Option<bool> {
    if s.is_exact_zero() {
        return Some(true);
    }
    if let Some(n) = s.as_num() {
        return Some(n.is_zero());
    }
    if s.is_constant() {
        if let Some(o) = super::approx::sign(s) {
            return Some(o == Ordering::Equal);
        }
        // Complex constants: zero only if exactly cancelling.
        let n = approx(s, work_prec()).ok()?;
        if n.is_zero() {
            return Some(true);
        }
        let (re, im) = n.to_complex_f64();
        if re.hypot(im) > 1e-20 {
            return Some(false);
        }
        return Some(simplify(s).is_exact_zero());
    }
    Some(cancel(s).is_exact_zero() || simplify(s).is_exact_zero())
}

fn is_zero(s: &Sym) -> R<bool> {
    zero_status(s).ok_or_else(|| format!("cannot decide whether {s} is zero"))
}

fn is_symbolic(m: &Mat) -> bool {
    m.iter().flatten().any(|s| !s.is_num())
}

fn check_size(m: &Mat) -> R<()> {
    let cols = m.first().map_or(0, |r| r.len());
    if is_symbolic(m) && (m.len() > MAX_SYMBOLIC_DIM || cols > MAX_SYMBOLIC_DIM) {
        return Err(format!(
            "matrix too large for exact symbolic algebra (limit {MAX_SYMBOLIC_DIM}×{MAX_SYMBOLIC_DIM})"
        ));
    }
    Ok(())
}

pub fn identity(n: usize) -> Mat {
    (0..n)
        .map(|i| (0..n).map(|j| Sym::int(i64::from(i == j))).collect())
        .collect()
}

pub fn transpose(m: &Mat) -> Mat {
    if m.is_empty() {
        return Vec::new();
    }
    (0..m[0].len())
        .map(|j| m.iter().map(|r| r[j].clone()).collect())
        .collect()
}

/// Matrix product (`None` on a shape mismatch).
pub fn mul(a: &Mat, b: &Mat) -> Option<Mat> {
    let n = b.len();
    if a.iter().any(|r| r.len() != n) {
        return None;
    }
    let p = b.first().map_or(0, |r| r.len());
    Some(
        a.iter()
            .map(|r| {
                (0..p)
                    .map(|j| tidy(&Sym::add((0..n).map(|k| &r[k] * &b[k][j]).collect())))
                    .collect()
            })
            .collect(),
    )
}

/// Result of a row reduction.
pub struct Reduced {
    pub rref: Mat,
    pub pivots: Vec<usize>,
    /// Symbolic pivots assumed nonzero.
    pub assumptions: Vec<Sym>,
}

fn assume(assumptions: &mut Vec<Sym>, pivot: &Sym) {
    if pivot.is_constant() {
        return;
    }
    let (n, _) = numer_denom(pivot);
    for f in factor(&n).factors() {
        let (b, _) = f.base_exp();
        if b.is_constant() {
            continue;
        }
        let c = Sym::rel(vec![b, Sym::zero()], vec![CmpOp::Ne]);
        if !assumptions.contains(&c) {
            assumptions.push(c);
        }
    }
}

/// Reduced row echelon form, pivot columns and assumptions.
pub fn rref_full(m: &Mat) -> R<Reduced> {
    super::steps::op(|| rref_full_impl(m))
}

fn rref_full_impl(m: &Mat) -> R<Reduced> {
    check_size(m)?;
    let mut a: Mat = m.iter().map(|r| r.iter().map(tidy).collect()).collect();
    let rows = a.len();
    let cols = a.first().map_or(0, |r| r.len());
    let mut pivots = Vec::new();
    let mut assumptions = Vec::new();
    let mut r = 0;
    for c in 0..cols {
        crate::number::check_interrupt().map_err(|e| e.to_string())?;
        if r == rows {
            break;
        }
        let mut p = None;
        for i in r..rows {
            if is_zero(&a[i][c])? {
                a[i][c] = Sym::zero();
            } else {
                // Prefer a constant pivot (no assumption needed).
                if a[i][c].is_constant() {
                    p = Some(i);
                    break;
                }
                p.get_or_insert(i);
            }
        }
        let Some(p) = p else { continue };
        let show = enabled();
        let before = if show { a.clone() } else { Vec::new() };
        let mut ops: Vec<String> = Vec::new();
        if p != r {
            ops.push(format!("R{} ↔ R{}", r + 1, p + 1));
        }
        a.swap(r, p);
        let pv = a[r][c].clone();
        assume(&mut assumptions, &pv);
        if !pv.is_one() && show {
            ops.push(format!("R{0} ← R{0}/{1}", r + 1, row_factor(&pv)));
        }
        a[r] = a[r].iter().map(|v| tidy(&(v / &pv))).collect();
        a[r][c] = Sym::one();
        for i in 0..rows {
            if i != r && !a[i][c].is_exact_zero() {
                let f = a[i][c].clone();
                if show {
                    ops.push(if f.is_negative_term() {
                        format!("R{0} ← R{0} + {1}·R{2}", i + 1, row_factor(&-&f), r + 1)
                    } else {
                        format!("R{0} ← R{0} − {1}·R{2}", i + 1, row_factor(&f), r + 1)
                    });
                }
                let pr = a[r].clone();
                a[i] = a[i]
                    .iter()
                    .zip(&pr)
                    .map(|(v, p)| tidy(&(v - &f * p)))
                    .collect();
                a[i][c] = Sym::zero();
            }
        }
        if show {
            let after = a.clone();
            record_note(&format!("eliminate in column {}", c + 1), || {
                (before, after, ops.join(", "))
            });
        }
        pivots.push(c);
        r += 1;
    }
    for row in a.iter_mut().skip(r) {
        for v in row.iter_mut() {
            if zero_status(v) == Some(true) {
                *v = Sym::zero();
            }
        }
    }
    Ok(Reduced {
        rref: a,
        pivots,
        assumptions,
    })
}

/// Reduced row echelon form and the pivot columns.
pub fn rref(m: &Mat) -> R<(Mat, Vec<usize>)> {
    let r = rref_full_impl(m)?;
    Ok((r.rref, r.pivots))
}

pub fn rank(m: &Mat) -> R<usize> {
    Ok(rref_full_impl(m)?.pivots.len())
}

/// `3`, `(a + 1)`: a row-operation factor.
fn row_factor(f: &Sym) -> String {
    let t = f.to_string();
    if t.contains(' ') { format!("({t})") } else { t }
}

/// Determinant by elimination (product of pivots), not expanded.
fn det_raw(m: &Mat) -> R<Sym> {
    Ok(det_parts(m)?.0)
}

/// [`det_raw`] with the diagonal of the triangular form and the sign.
fn det_parts(m: &Mat) -> R<(Sym, Vec<Sym>, i64)> {
    check_size(m)?;
    let n = m.len();
    let mut a: Mat = m.iter().map(|r| r.iter().map(tidy).collect()).collect();
    let mut factors = Vec::new();
    let mut sign = 1;
    let mut swaps = 0usize;
    for c in 0..n {
        crate::number::check_interrupt().map_err(|e| e.to_string())?;
        let mut p = None;
        for i in c..n {
            if !is_zero(&a[i][c])? {
                if a[i][c].is_constant() {
                    p = Some(i);
                    break;
                }
                p.get_or_insert(i);
            }
        }
        let Some(p) = p else {
            return Ok((Sym::zero(), vec![Sym::zero()], 1));
        };
        if p != c {
            a.swap(p, c);
            sign = -sign;
            swaps += 1;
        }
        let pv = a[c][c].clone();
        factors.push(pv.clone());
        for i in c + 1..n {
            if a[i][c].is_exact_zero() {
                continue;
            }
            let f = tidy(&(&a[i][c] / &pv));
            let pr = a[c].clone();
            for j in c..n {
                a[i][j] = tidy(&(&a[i][j] - &f * &pr[j]));
            }
        }
    }
    if enabled() && n > 1 {
        let tri = a.clone();
        record_note("triangular form", || {
            (
                m.clone(),
                tri,
                format!(
                    "row operations; {swaps} row swap{}: det = {}product of the diagonal",
                    if swaps == 1 { "" } else { "s" },
                    if sign < 0 { "−" } else { "" }
                ),
            )
        });
    }
    let diag = factors.clone();
    factors.push(Sym::int(sign));
    Ok((Sym::mul(factors), diag, sign))
}

pub fn det(m: &Mat) -> R<Sym> {
    super::steps::op(|| det_impl(m))
}

fn det_impl(m: &Mat) -> R<Sym> {
    let n = m.len();
    if m.iter().any(|r| r.len() != n) {
        return Err("the matrix must be square".into());
    }
    if n == 0 {
        return Ok(Sym::one());
    }
    let (raw, diag, sign) = det_parts(m)?;
    let d = tidy(&expand(&raw));
    let d = if zero_status(&d) == Some(true) {
        Sym::zero()
    } else {
        d
    };
    record("product of the diagonal", || {
        let text = diag
            .iter()
            .map(|f| {
                let t = f.to_string();
                if t.contains(' ') || t.starts_with('-') {
                    format!("({t})")
                } else {
                    t
                }
            })
            .collect::<Vec<_>>()
            .join("·");
        let text = if sign < 0 { format!("-{text}") } else { text };
        (Term::Text(text), d.clone())
    });
    Ok(d)
}

pub fn trace(m: &Mat) -> Option<Sym> {
    if m.iter().any(|r| r.len() != m.len()) {
        return None;
    }
    Some(tidy(&Sym::add(
        (0..m.len()).map(|i| m[i][i].clone()).collect(),
    )))
}

/// Inverse, `Ok(None)` if singular.
pub fn inverse(m: &Mat) -> R<Option<Mat>> {
    super::steps::op(|| inverse_impl(m))
}

fn inverse_impl(m: &Mat) -> R<Option<Mat>> {
    let n = m.len();
    if m.iter().any(|r| r.len() != n) {
        return Err("the matrix must be square".into());
    }
    let id = identity(n);
    let aug: Mat = m
        .iter()
        .zip(&id)
        .map(|(r, i)| r.iter().chain(i.iter()).cloned().collect())
        .collect();
    record_note("augment with the identity", || {
        (m.clone(), aug.clone(), "[A | I]".to_string())
    });
    let red = rref_full_impl(&aug)?;
    if red.pivots.len() < n || red.pivots.iter().any(|&c| c >= n) {
        record_note("singular matrix", || {
            (
                red.rref.clone(),
                Term::Text("no inverse".into()),
                "fewer than n pivots".to_string(),
            )
        });
        return Ok(None);
    }
    let inv: Mat = red.rref.iter().map(|r| r[n..].to_vec()).collect();
    record_note("read off the inverse", || {
        (red.rref.clone(), inv.clone(), "[I | A⁻¹]".to_string())
    });
    Ok(Some(inv))
}

// ----- side conditions -----------------------------------------------------------

/// Side conditions of a symbolic computation: `assume` are relations
/// `f ≠ 0` under which the result holds; `singular` lists the `f` whose
/// vanishing makes the (square) matrix singular.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Conditions {
    pub assume: Vec<Sym>,
    pub singular: Vec<Sym>,
}

impl Conditions {
    pub fn is_empty(&self) -> bool {
        self.assume.is_empty()
    }
}

/// `f ≠ 0` for every non-constant factor of the numerator of `d`.
fn nonzero_factors(d: &Sym) -> Vec<Sym> {
    let mut out = Vec::new();
    assume(&mut out, d);
    out
}

fn condition_expr(c: &Sym) -> Option<&Sym> {
    match c.node() {
        Node::Rel(items, _) => items.first(),
        _ => None,
    }
}

/// The side conditions of a result computed with symbolic `pivots`
/// assumed nonzero. For a square matrix of full rank the exact condition
/// `det ≠ 0` (factored) replaces the pivot assumptions, and every
/// condition dividing the determinant is reported as a singular case.
pub fn conditions(m: &Mat, pivots: &[Sym], full_rank: bool) -> R<Conditions> {
    let square = !m.is_empty() && m.iter().all(|r| r.len() == m.len());
    let symbolic = m.iter().flatten().any(|s| !s.is_constant());
    if !symbolic || (pivots.is_empty() && !full_rank) {
        return Ok(Conditions {
            assume: pivots.to_vec(),
            singular: Vec::new(),
        });
    }
    if !square {
        return Ok(Conditions {
            assume: pivots.to_vec(),
            singular: Vec::new(),
        });
    }
    let d = det_impl(m)?;
    let assume_list = if full_rank {
        nonzero_factors(&d)
    } else {
        pivots.to_vec()
    };
    let (dn, _) = numer_denom(&d);
    let mut singular = Vec::new();
    if !dn.is_exact_zero() {
        for c in &assume_list {
            let Some(f) = condition_expr(c) else { continue };
            let (_, rest) = numer_denom(&cancel(&(&dn / f)));
            if rest.is_constant() && !singular.contains(f) {
                singular.push(f.clone());
            }
        }
    }
    if !singular.is_empty() {
        record_note("singular when", || {
            (
                Term::Determinant(m.clone()),
                Term::Equations(
                    singular
                        .iter()
                        .map(|f| Sym::eq(f.clone(), Sym::zero()))
                        .collect(),
                ),
                format!("det = {d} vanishes when any of these holds"),
            )
        });
    }
    Ok(Conditions {
        assume: assume_list,
        singular,
    })
}

/// Inverse with its side conditions (`det ≠ 0` factors), `Ok(None)` if
/// singular.
pub fn inverse_full(m: &Mat) -> R<Option<(Mat, Conditions)>> {
    super::steps::op(|| inverse_full_impl(m))
}

fn inverse_full_impl(m: &Mat) -> R<Option<(Mat, Conditions)>> {
    let Some(inv) = inverse_impl(m)? else {
        return Ok(None);
    };
    let conds = conditions(m, &[], true)?;
    Ok(Some((inv, conds)))
}

/// Reduced row echelon form, pivot columns and side conditions.
pub fn rref_conditions(m: &Mat) -> R<(Mat, Vec<usize>, Conditions)> {
    let red = rref_full_impl(m)?;
    let n = m.len();
    let full = m.iter().all(|r| r.len() == n) && red.pivots.len() == n;
    let conds = conditions(m, &red.assumptions, full)?;
    Ok((red.rref, red.pivots, conds))
}

/// Basis of the nullspace with its side conditions.
pub fn nullspace_full(m: &Mat) -> R<(Vec<Vec<Sym>>, Conditions)> {
    super::steps::op(|| nullspace_full_impl(m))
}

fn nullspace_full_impl(m: &Mat) -> R<(Vec<Vec<Sym>>, Conditions)> {
    let red = rref_full_impl(m)?;
    let n = m.len();
    let full = m.iter().all(|r| r.len() == n) && red.pivots.len() == n;
    let conds = conditions(m, &red.assumptions, full)?;
    Ok((nullspace_of(m, &red), conds))
}

/// Basis of the nullspace (vectors as lists).
pub fn nullspace(m: &Mat) -> R<Vec<Vec<Sym>>> {
    Ok(nullspace_of(m, &rref_full_impl(m)?))
}

fn nullspace_of(m: &Mat, red: &Reduced) -> Vec<Vec<Sym>> {
    let cols = m.first().map_or(0, |r| r.len());
    let mut out = Vec::new();
    for free in (0..cols).filter(|c| !red.pivots.contains(c)) {
        let mut v = vec![Sym::zero(); cols];
        v[free] = Sym::one();
        for (row, &pc) in red.pivots.iter().enumerate() {
            v[pc] = tidy(&-&red.rref[row][free]);
        }
        out.push(v);
    }
    out
}

/// Solution of `A x = b`.
pub struct LinSolution {
    /// Parametric in `t_1, t_2, …` when underdetermined.
    pub x: Vec<Sym>,
    /// Conditions such as `a + 1 ≠ 0` (symbolic pivots, or `det A ≠ 0`
    /// for a square system with a unique solution).
    pub assumptions: Vec<Sym>,
    /// Expressions whose vanishing makes `A` singular.
    pub singular: Vec<Sym>,
}

/// `Ok(None)` when inconsistent.
pub fn linsolve(a: &Mat, b: &[Sym]) -> R<Option<LinSolution>> {
    super::steps::op(|| linsolve_impl(a, b))
}

fn linsolve_impl(a: &Mat, b: &[Sym]) -> R<Option<LinSolution>> {
    if a.len() != b.len() {
        return Err("A and b have different numbers of rows".into());
    }
    let cols = a.first().map_or(0, |r| r.len());
    let aug: Mat = a
        .iter()
        .zip(b)
        .map(|(r, bi)| {
            r.iter()
                .cloned()
                .chain(std::iter::once(bi.clone()))
                .collect()
        })
        .collect();
    let red = rref_full_impl(&aug)?;
    if red.pivots.contains(&cols) {
        return Ok(None);
    }
    let free: Vec<usize> = (0..cols).filter(|c| !red.pivots.contains(c)).collect();
    let params: Vec<Sym> = (1..=free.len())
        .map(|i| Sym::var(&format!("t_{i}")))
        .collect();
    let mut x = vec![Sym::zero(); cols];
    for (f, p) in free.iter().zip(&params) {
        x[*f] = p.clone();
    }
    for (row, &pc) in red.pivots.iter().enumerate() {
        let mut v = red.rref[row][cols].clone();
        for (f, p) in free.iter().zip(&params) {
            v = v - &red.rref[row][*f] * p;
        }
        x[pc] = tidy(&v);
    }
    let unique = free.is_empty() && a.len() == cols;
    let conds = conditions(a, &red.assumptions, unique)?;
    Ok(Some(LinSolution {
        x,
        assumptions: conds.assume,
        singular: conds.singular,
    }))
}

fn shifted(m: &Mat, l: &Sym) -> Mat {
    let n = m.len();
    (0..n)
        .map(|i| {
            (0..n)
                .map(|j| {
                    if i == j {
                        &m[i][j] - l
                    } else {
                        m[i][j].clone()
                    }
                })
                .collect()
        })
        .collect()
}

/// `det_impl(A − λI)` (expanded) as a polynomial in `var`.
pub fn charpoly(m: &Mat, var: &str) -> R<Sym> {
    super::steps::op(|| charpoly_impl(m, var))
}

fn charpoly_impl(m: &Mat, var: &str) -> R<Sym> {
    if m.iter().any(|r| r.len() != m.len()) {
        return Err("the matrix must be square".into());
    }
    check_size(&shifted(m, &Sym::var(var)))?;
    let l = Sym::var(var);
    let s = shifted(m, &l);
    let p = expand(&det_raw(&s)?);
    record_note("characteristic polynomial", || {
        (
            Term::Determinant(s.clone()),
            p.clone(),
            format!("det(A − {var}·I)"),
        )
    });
    Ok(p)
}

/// Eigenvalues with multiplicity. In real mode, complex eigenvalues are
/// an error (they would otherwise silently disappear).
pub fn eigenvalues(m: &Mat, complex: bool) -> R<Vec<Sym>> {
    super::steps::op(|| eigenvalues_impl(m, complex))
}

fn eigenvalues_impl(m: &Mat, complex: bool) -> R<Vec<Sym>> {
    let n = m.len();
    if m.iter().any(|r| r.len() != n) {
        return Err("the matrix must be square".into());
    }
    let l = Sym::var("_λ");
    let s = shifted(m, &l);
    check_size(&s)?;
    // Unexpanded determinant keeps triangular factors ((a − λ)²).
    let p = det_raw(&s)?;
    record_note("characteristic polynomial", || {
        (
            Term::Determinant(s.clone()),
            expand(&p),
            "det(A − λ·I)".to_string(),
        )
    });
    let vals = roots(&p, "_λ", true).map_err(|e| e.0)?;
    if !complex && vals.iter().any(|v| !is_real(v)) {
        return Err(
            "complex eigenvalues: switch to complex mode (:mode complex) to see them".into(),
        );
    }
    if vals.len() < n {
        return Err("could not find all eigenvalues".into());
    }
    Ok(vals)
}

fn is_real(v: &Sym) -> bool {
    if !v.is_constant() {
        return !contains_complex(v);
    }
    match approx(v, work_prec()) {
        Ok(n) => {
            n.is_real() || {
                let (re, im) = n.to_complex_f64();
                im.abs() <= 1e-20 * re.abs().max(1.0)
            }
        }
        Err(_) => false,
    }
}

fn contains_complex(s: &Sym) -> bool {
    match s.node() {
        Node::Num(n) => !n.is_real(),
        _ => s.children().iter().any(contains_complex),
    }
}

/// `(eigenvalue, algebraic multiplicity, eigenvector basis)`.
pub type Eigen = (Sym, usize, Vec<Vec<Sym>>);

/// Eigenvalues with multiplicities and eigenvector bases. Inexact
/// eigenvalues get numeric eigenvectors (checked: `‖Av − λv‖` small).
pub fn eigenvectors(m: &Mat, complex: bool) -> R<Vec<Eigen>> {
    Ok(eigenvectors_full_impl(m, complex)?.0)
}

/// [`eigenvectors`] with the conditions assumed by symbolic pivots of
/// `A − λI` (`a − b ≠ 0` for a basis that degenerates when a = b).
pub fn eigenvectors_full(m: &Mat, complex: bool) -> R<(Vec<Eigen>, Vec<Sym>)> {
    super::steps::op(|| eigenvectors_full_impl(m, complex))
}

fn eigenvectors_full_impl(m: &Mat, complex: bool) -> R<(Vec<Eigen>, Vec<Sym>)> {
    let vals = eigenvalues_impl(m, complex)?;
    let mut assumptions: Vec<Sym> = Vec::new();
    let mut out: Vec<Eigen> = Vec::new();
    for v in vals {
        if let Some(e) = out.iter_mut().find(|e| e.0 == v) {
            e.1 += 1;
            continue;
        }
        let basis = if v.has_float() || m.iter().flatten().any(Sym::has_float) {
            vec![numeric_eigenvector(m, &v)?]
        } else {
            let red = rref_full_impl(&shifted(m, &v))?;
            for c in &red.assumptions {
                if !assumptions.contains(c) {
                    assumptions.push(c.clone());
                }
            }
            nullspace_of(m, &red)
        };
        if basis.is_empty() {
            return Err("eigenvectors unavailable for this eigenvalue".into());
        }
        out.push((v, 1, basis));
    }
    Ok((out, assumptions))
}

// ----- numeric eigenvectors ----------------------------------------------------------

#[derive(Clone, Copy, Debug)]
struct C(f64, f64);

impl C {
    fn sub(self, o: C) -> C {
        C(self.0 - o.0, self.1 - o.1)
    }
    fn mul(self, o: C) -> C {
        C(self.0 * o.0 - self.1 * o.1, self.0 * o.1 + self.1 * o.0)
    }
    fn div(self, o: C) -> C {
        let d = o.0 * o.0 + o.1 * o.1;
        C(
            (self.0 * o.0 + self.1 * o.1) / d,
            (self.1 * o.0 - self.0 * o.1) / d,
        )
    }
    fn abs(self) -> f64 {
        self.0.hypot(self.1)
    }
}

fn to_c(s: &Sym) -> Option<C> {
    let n = approx(s, work_prec()).ok()?;
    let (re, im) = n.to_complex_f64();
    (re.is_finite() && im.is_finite()).then_some(C(re, im))
}

/// One eigenvector of a numeric eigenvalue: inverse iteration on
/// `A − λI` (Gaussian elimination with a relative pivot threshold).
fn numeric_eigenvector(m: &Mat, l: &Sym) -> R<Vec<Sym>> {
    let n = m.len();
    let lam = to_c(l).ok_or("eigenvectors unavailable (non-numeric eigenvalue)")?;
    let mut a: Vec<Vec<C>> = Vec::with_capacity(n);
    for i in 0..n {
        let mut row = Vec::with_capacity(n);
        for j in 0..n {
            let mut v = to_c(&m[i][j]).ok_or("eigenvectors need numeric entries")?;
            if i == j {
                v = v.sub(lam);
            }
            row.push(v);
        }
        a.push(row);
    }
    let scale = a
        .iter()
        .flatten()
        .map(|c| c.abs())
        .fold(0.0, f64::max)
        .max(1.0);
    // Row reduce with a relative threshold; the last free column gives v.
    let mut piv = Vec::new();
    let mut r = 0;
    for c in 0..n {
        let Some(p) = (r..n).max_by(|&i, &j| a[i][c].abs().total_cmp(&a[j][c].abs())) else {
            break;
        };
        if a[p][c].abs() <= 1e-9 * scale {
            continue;
        }
        a.swap(r, p);
        let pv = a[r][c];
        for j in 0..n {
            a[r][j] = a[r][j].div(pv);
        }
        for i in 0..n {
            if i != r {
                let f = a[i][c];
                for j in 0..n {
                    let t = f.mul(a[r][j]);
                    a[i][j] = a[i][j].sub(t);
                }
            }
        }
        piv.push(c);
        r += 1;
    }
    let Some(free) = (0..n).rev().find(|c| !piv.contains(c)) else {
        return Err("eigenvectors unavailable (the eigenvalue is not accurate enough)".into());
    };
    let mut v = vec![C(0.0, 0.0); n];
    v[free] = C(1.0, 0.0);
    for (row, &pc) in piv.iter().enumerate() {
        v[pc] = C(-a[row][free].0, -a[row][free].1);
    }
    let norm = v.iter().map(|c| c.abs().powi(2)).sum::<f64>().sqrt();
    let v: Vec<C> = v.iter().map(|c| C(c.0 / norm, c.1 / norm)).collect();
    // Verify ‖A v − λ v‖.
    let mut res = 0.0f64;
    for i in 0..n {
        let mut acc = C(0.0, 0.0);
        for j in 0..n {
            let aij = to_c(&m[i][j]).ok_or("eigenvectors need numeric entries")?;
            let t = aij.mul(v[j]);
            acc = C(acc.0 + t.0, acc.1 + t.1);
        }
        let lv = lam.mul(v[i]);
        res = res.max(acc.sub(lv).abs());
    }
    if res > 1e-8 * scale {
        return Err("eigenvectors unavailable (no accurate eigenvector found)".into());
    }
    v.into_iter()
        .map(|c| {
            let re = Number::f64(c.0).map_err(|e| e.to_string())?;
            let im = Number::f64(if c.1.abs() < 1e-14 { 0.0 } else { c.1 })
                .map_err(|e| e.to_string())?;
            Ok(Sym::num(Number::complex(re, im)))
        })
        .collect()
}

// ----- vectors -------------------------------------------------------------------------

/// Bilinear dot product `Σ uᵢvᵢ` (no conjugation).
pub fn dot(u: &[Sym], v: &[Sym]) -> Option<Sym> {
    (u.len() == v.len()).then(|| tidy(&Sym::add(u.iter().zip(v).map(|(a, b)| a * b).collect())))
}

/// Complex conjugate, treating symbols as real.
pub fn conj(s: &Sym) -> Sym {
    match s.node() {
        Node::Num(n) => Sym::num(n.conj()),
        _ if s.children().is_empty() => s.clone(),
        _ => s.map(&mut conj),
    }
}

/// Hermitian inner product `Σ conj(uᵢ)·vᵢ` (`inner(u, u) = norm(u)²`).
pub fn inner(u: &[Sym], v: &[Sym]) -> Option<Sym> {
    (u.len() == v.len()).then(|| {
        tidy(&Sym::add(
            u.iter().zip(v).map(|(a, b)| conj(a) * b).collect(),
        ))
    })
}

pub fn cross(u: &[Sym], v: &[Sym]) -> Option<Vec<Sym>> {
    if u.len() != 3 || v.len() != 3 {
        return None;
    }
    Some(vec![
        tidy(&(&u[1] * &v[2] - &u[2] * &v[1])),
        tidy(&(&u[2] * &v[0] - &u[0] * &v[2])),
        tidy(&(&u[0] * &v[1] - &u[1] * &v[0])),
    ])
}

/// Euclidean norm `√Σ|uᵢ|²` (Frobenius norm of a matrix's entries).
pub fn norm(u: &[Sym]) -> Sym {
    let s = Sym::add(
        u.iter()
            .map(|a| Sym::func(Func::Abs, a.clone()).powi(2))
            .collect(),
    );
    tidy(&s.sqrt())
}

/// Numeric value of a constant entry (for messages).
pub fn approx_entry(s: &Sym) -> Option<f64> {
    approx_f64(s)
}
