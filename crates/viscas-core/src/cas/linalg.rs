//! Exact linear algebra over symbolic entries: determinant, inverse,
//! reduced row echelon form, rank, nullspace, linear systems,
//! characteristic polynomial, eigenvalues and eigenvectors.
//!
//! Entries are [`Sym`]s (numbers, surds, symbols). Pivots are chosen
//! among entries that are provably nonzero (numerically for constants,
//! by cancellation otherwise), so results stay exact.

use super::algebra::{cancel, expand};
use super::expr::Sym;
use super::simplify::simplify;
use super::solve::{determinant, is_nonzero, roots};
use super::steps::record;

/// A dense matrix (rows of equal length).
pub type Mat = Vec<Vec<Sym>>;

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

pub fn det(m: &Mat) -> Option<Sym> {
    let n = m.len();
    if m.iter().any(|r| r.len() != n) {
        return None;
    }
    if n == 0 {
        return Some(Sym::one());
    }
    let d = tidy(&determinant(m.clone()));
    record("determinant (Gaussian elimination)", || {
        (
            Sym::raw_add(m.iter().map(|r| Sym::raw_add(r.clone())).collect()),
            d.clone(),
        )
    });
    Some(d)
}

pub fn trace(m: &Mat) -> Option<Sym> {
    if m.iter().any(|r| r.len() != m.len()) {
        return None;
    }
    Some(tidy(&Sym::add(
        (0..m.len()).map(|i| m[i][i].clone()).collect(),
    )))
}

/// Reduced row echelon form and the pivot columns.
pub fn rref(m: &Mat) -> (Mat, Vec<usize>) {
    let mut a: Mat = m.iter().map(|r| r.iter().map(tidy).collect()).collect();
    let rows = a.len();
    let cols = a.first().map_or(0, |r| r.len());
    let mut pivots = Vec::new();
    let mut r = 0;
    for c in 0..cols {
        if r == rows {
            break;
        }
        let Some(p) = (r..rows).find(|&i| is_nonzero(&a[i][c])) else {
            // Clean up provable zeros in this column.
            for row in a.iter_mut().skip(r) {
                row[c] = Sym::zero();
            }
            continue;
        };
        a.swap(r, p);
        let pv = a[r][c].clone();
        a[r] = a[r].iter().map(|v| tidy(&(v / &pv))).collect();
        for i in 0..rows {
            if i != r && !a[i][c].is_exact_zero() {
                let f = a[i][c].clone();
                let pr = a[r].clone();
                a[i] = a[i]
                    .iter()
                    .zip(&pr)
                    .map(|(v, p)| tidy(&(v - &f * p)))
                    .collect();
            }
        }
        pivots.push(c);
        r += 1;
    }
    // Rows below the rank are zero.
    for row in a.iter_mut().skip(r) {
        for v in row.iter_mut() {
            if !is_nonzero(v) {
                *v = Sym::zero();
            }
        }
    }
    record("row reduction", || {
        (
            Sym::raw_add(m.iter().map(|r| Sym::raw_add(r.clone())).collect()),
            Sym::raw_add(a.iter().map(|r| Sym::raw_add(r.clone())).collect()),
        )
    });
    (a, pivots)
}

pub fn rank(m: &Mat) -> usize {
    rref(m).1.len()
}

/// Inverse, or `None` if singular / not square.
pub fn inverse(m: &Mat) -> Option<Mat> {
    let n = m.len();
    if m.iter().any(|r| r.len() != n) {
        return None;
    }
    let id = identity(n);
    let aug: Mat = m
        .iter()
        .zip(&id)
        .map(|(r, i)| r.iter().chain(i.iter()).cloned().collect())
        .collect();
    let (red, piv) = rref(&aug);
    if piv.len() < n || piv.iter().any(|&c| c >= n) {
        return None;
    }
    Some(red.into_iter().map(|r| r[n..].to_vec()).collect())
}

/// Basis of the nullspace (column vectors as lists).
pub fn nullspace(m: &Mat) -> Vec<Vec<Sym>> {
    let cols = m.first().map_or(0, |r| r.len());
    let (red, piv) = rref(m);
    let mut out = Vec::new();
    for free in (0..cols).filter(|c| !piv.contains(c)) {
        let mut v = vec![Sym::zero(); cols];
        v[free] = Sym::one();
        for (row, &pc) in piv.iter().enumerate() {
            v[pc] = tidy(&-&red[row][free]);
        }
        out.push(v);
    }
    out
}

/// Solution of `A x = b`: `Ok(Some(x))` (parametric in `t_1, t_2, …`
/// when underdetermined), `Ok(None)` when inconsistent.
pub fn linsolve(a: &Mat, b: &[Sym]) -> Result<Option<Vec<Sym>>, String> {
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
    let (red, piv) = rref(&aug);
    if piv.contains(&cols) {
        return Ok(None);
    }
    let free: Vec<usize> = (0..cols).filter(|c| !piv.contains(c)).collect();
    let params: Vec<Sym> = (1..=free.len())
        .map(|i| Sym::var(&format!("t_{i}")))
        .collect();
    let mut x = vec![Sym::zero(); cols];
    for (f, p) in free.iter().zip(&params) {
        x[*f] = p.clone();
    }
    for (row, &pc) in piv.iter().enumerate() {
        let mut v = red[row][cols].clone();
        for (f, p) in free.iter().zip(&params) {
            v = v - &red[row][*f] * p;
        }
        x[pc] = tidy(&v);
    }
    Ok(Some(x))
}

/// `det(A − λI)` as a polynomial in `var`.
pub fn charpoly(m: &Mat, var: &str) -> Option<Sym> {
    let n = m.len();
    if m.iter().any(|r| r.len() != n) {
        return None;
    }
    let l = Sym::var(var);
    let shifted: Mat = (0..n)
        .map(|i| {
            (0..n)
                .map(|j| {
                    if i == j {
                        &m[i][j] - &l
                    } else {
                        m[i][j].clone()
                    }
                })
                .collect()
        })
        .collect();
    let p = expand(&determinant(shifted));
    record("characteristic polynomial", || (l.clone(), p.clone()));
    Some(p)
}

/// Eigenvalues with multiplicity (exact when the characteristic
/// polynomial can be solved exactly, numeric otherwise).
pub fn eigenvalues(m: &Mat, complex: bool) -> Result<Vec<Sym>, String> {
    let p = charpoly(m, "_λ").ok_or("the matrix must be square")?;
    roots(&p, "_λ", complex).map_err(|e| e.0)
}

/// `(eigenvalue, algebraic multiplicity, eigenvector basis)`.
pub type Eigen = (Sym, usize, Vec<Vec<Sym>>);

/// `(eigenvalue, algebraic multiplicity, eigenvector basis)` for each
/// distinct eigenvalue.
pub fn eigenvectors(m: &Mat, complex: bool) -> Result<Vec<Eigen>, String> {
    let vals = eigenvalues(m, complex)?;
    let mut out: Vec<Eigen> = Vec::new();
    for v in vals {
        if let Some(e) = out.iter_mut().find(|e| e.0 == v) {
            e.1 += 1;
            continue;
        }
        let n = m.len();
        let shifted: Mat = (0..n)
            .map(|i| {
                (0..n)
                    .map(|j| {
                        if i == j {
                            &m[i][j] - &v
                        } else {
                            m[i][j].clone()
                        }
                    })
                    .collect()
            })
            .collect();
        let basis = nullspace(&shifted);
        out.push((v, 1, basis));
    }
    Ok(out)
}

pub fn dot(u: &[Sym], v: &[Sym]) -> Option<Sym> {
    (u.len() == v.len()).then(|| tidy(&Sym::add(u.iter().zip(v).map(|(a, b)| a * b).collect())))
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

/// Euclidean norm of a vector (Frobenius norm of a matrix's entries).
pub fn norm(u: &[Sym]) -> Sym {
    let s = Sym::add(
        u.iter()
            .map(|a| {
                if a.as_num().is_some_and(|n| !n.is_real()) {
                    Sym::func(super::expr::Func::Abs, a.clone()).powi(2)
                } else {
                    a.powi(2)
                }
            })
            .collect(),
    );
    tidy(&s.sqrt())
}
