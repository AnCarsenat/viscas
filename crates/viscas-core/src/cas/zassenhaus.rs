//! Factorization of square-free integer polynomials over ℤ by the
//! Berlekamp–Zassenhaus method ("lite"): factor modulo a small prime
//! (distinct-degree, then Cantor–Zassenhaus equal-degree splitting),
//! Hensel-lift to a power `p^k` above the Mignotte coefficient bound,
//! then recombine subsets of the lifted factors by trial division.
//!
//! Every stage is budgeted (degree, number of modular factors, subset
//! tries) and polls the interrupt flag; `None` means "gave up", and the
//! caller falls back to Kronecker's method or keeps the factor whole.

use num_bigint::BigInt;
use num_integer::Integer;
use num_rational::BigRational;
use num_traits::{One, Signed, ToPrimitive, Zero};

use super::poly::Poly;

/// Largest degree attempted.
const MAX_DEGREE: usize = 64;
/// Largest number of modular factors recombined.
const MAX_MODULAR_FACTORS: usize = 16;
/// Largest number of subsets tried during recombination (each costs a
/// constant-term check, the survivors a product and a trial division).
const MAX_SUBSETS: u64 = 4096;

type Fp = Vec<u64>;

fn interrupted() -> bool {
    crate::number::check_interrupt().is_err()
}

// ----- arithmetic in F_p[x] (p < 2^31, coefficients lowest first) ------------

fn trim(a: &mut Fp) {
    while a.last() == Some(&0) {
        a.pop();
    }
}

fn deg(a: &Fp) -> isize {
    a.len() as isize - 1
}

fn mulmod(a: u64, b: u64, p: u64) -> u64 {
    (a as u128 * b as u128 % p as u128) as u64
}

fn powmod(mut a: u64, mut e: u64, p: u64) -> u64 {
    let mut r = 1;
    a %= p;
    while e > 0 {
        if e & 1 == 1 {
            r = mulmod(r, a, p);
        }
        a = mulmod(a, a, p);
        e >>= 1;
    }
    r
}

fn inv(a: u64, p: u64) -> u64 {
    powmod(a, p - 2, p)
}

fn sub(a: &Fp, b: &Fp, p: u64) -> Fp {
    let n = a.len().max(b.len());
    let mut r: Fp = (0..n)
        .map(|i| {
            let x = a.get(i).copied().unwrap_or(0);
            let y = b.get(i).copied().unwrap_or(0);
            (x + p - y) % p
        })
        .collect();
    trim(&mut r);
    r
}

fn mul(a: &Fp, b: &Fp, p: u64) -> Fp {
    if a.is_empty() || b.is_empty() {
        return Vec::new();
    }
    let mut r = vec![0u64; a.len() + b.len() - 1];
    for (i, &x) in a.iter().enumerate() {
        if x == 0 {
            continue;
        }
        for (j, &y) in b.iter().enumerate() {
            r[i + j] = (r[i + j] + mulmod(x, y, p)) % p;
        }
    }
    trim(&mut r);
    r
}

fn divrem(a: &Fp, b: &Fp, p: u64) -> (Fp, Fp) {
    let mut r = a.clone();
    trim(&mut r);
    if deg(&r) < deg(b) {
        return (Vec::new(), r);
    }
    let lb = inv(*b.last().expect("nonzero divisor"), p);
    let mut q = vec![0u64; r.len() - b.len() + 1];
    while deg(&r) >= deg(b) && !r.is_empty() {
        let shift = r.len() - b.len();
        let c = mulmod(*r.last().expect("nonempty"), lb, p);
        q[shift] = c;
        for (j, &y) in b.iter().enumerate() {
            r[shift + j] = (r[shift + j] + p - mulmod(c, y, p)) % p;
        }
        trim(&mut r);
    }
    trim(&mut q);
    (q, r)
}

fn rem(a: &Fp, b: &Fp, p: u64) -> Fp {
    divrem(a, b, p).1
}

fn monic(a: &Fp, p: u64) -> Fp {
    match a.last() {
        None => Vec::new(),
        Some(&l) => {
            let li = inv(l, p);
            a.iter().map(|&x| mulmod(x, li, p)).collect()
        }
    }
}

fn gcd(a: &Fp, b: &Fp, p: u64) -> Fp {
    let (mut a, mut b) = (a.clone(), b.clone());
    while !b.is_empty() {
        let r = rem(&a, &b, p);
        a = b;
        b = r;
    }
    monic(&a, p)
}

/// `(s, t)` with `s·a + t·b = 1` for coprime `a`, `b`.
fn ext_gcd(a: &Fp, b: &Fp, p: u64) -> Option<(Fp, Fp)> {
    let (mut r0, mut r1) = (a.clone(), b.clone());
    let (mut s0, mut s1): (Fp, Fp) = (vec![1], Vec::new());
    let (mut t0, mut t1): (Fp, Fp) = (Vec::new(), vec![1]);
    while !r1.is_empty() {
        let (q, r) = divrem(&r0, &r1, p);
        r0 = std::mem::replace(&mut r1, r);
        let s = sub(&s0, &mul(&q, &s1, p), p);
        s0 = std::mem::replace(&mut s1, s);
        let t = sub(&t0, &mul(&q, &t1, p), p);
        t0 = std::mem::replace(&mut t1, t);
    }
    if r0.len() != 1 {
        return None;
    }
    let c = inv(r0[0], p);
    let scale = |v: &Fp| -> Fp { v.iter().map(|&x| mulmod(x, c, p)).collect() };
    Some((scale(&s0), scale(&t0)))
}

/// `a^e mod m` in F_p[x] (`e` given by its bits, most significant last).
fn powmod_poly(a: &Fp, e: &BigInt, m: &Fp, p: u64) -> Fp {
    let mut r: Fp = vec![1];
    let mut base = rem(a, m, p);
    let bits = e.bits();
    for i in 0..bits {
        if e.bit(i) {
            r = rem(&mul(&r, &base, p), m, p);
        }
        base = rem(&mul(&base, &base, p), m, p);
    }
    r
}

fn derivative(a: &Fp, p: u64) -> Fp {
    let mut r: Fp = a
        .iter()
        .enumerate()
        .skip(1)
        .map(|(i, &x)| mulmod(x, i as u64 % p, p))
        .collect();
    trim(&mut r);
    r
}

/// Distinct-degree factorization of a monic square-free `f`:
/// `[(product of the irreducible factors of degree d, d)]`.
fn distinct_degree(f: &Fp, p: u64) -> Option<Vec<(Fp, usize)>> {
    let mut out = Vec::new();
    let mut f = f.clone();
    let x: Fp = vec![0, 1];
    let mut h = x.clone();
    let pb = BigInt::from(p);
    let mut d = 1;
    while deg(&f) >= 2 * d as isize {
        if interrupted() {
            return None;
        }
        h = powmod_poly(&h, &pb, &f, p);
        let g = gcd(&sub(&h, &x, p), &f, p);
        if deg(&g) > 0 {
            f = divrem(&f, &g, p).0;
            h = rem(&h, &f, p);
            out.push((g, d));
        }
        d += 1;
    }
    if deg(&f) > 0 {
        let k = deg(&f) as usize;
        out.push((monic(&f, p), k));
    }
    Some(out)
}

/// Cantor–Zassenhaus splitting of a product of irreducible factors of
/// degree `d` (p odd).
fn equal_degree(f: &Fp, d: usize, p: u64, seed: &mut u64, out: &mut Vec<Fp>) -> Option<()> {
    let n = deg(f) as usize;
    if n == d {
        out.push(f.clone());
        return Some(());
    }
    let e = (num_traits::pow(BigInt::from(p), d) - 1u32) / 2u32;
    for _ in 0..200 {
        if interrupted() {
            return None;
        }
        let a: Fp = {
            let mut v: Fp = (0..n)
                .map(|_| {
                    *seed = seed
                        .wrapping_mul(6_364_136_223_846_793_005)
                        .wrapping_add(1_442_695_040_888_963_407);
                    (*seed >> 33) % p
                })
                .collect();
            trim(&mut v);
            v
        };
        if deg(&a) < 1 {
            continue;
        }
        let b = sub(&powmod_poly(&a, &e, f, p), &vec![1], p);
        let g = gcd(&b, f, p);
        if deg(&g) > 0 && deg(&g) < n as isize {
            let h = divrem(f, &g, p).0;
            equal_degree(&g, d, p, seed, out)?;
            equal_degree(&monic(&h, p), d, p, seed, out)?;
            return Some(());
        }
    }
    None
}

/// Monic irreducible factors of a monic square-free `f` over F_p.
fn factor_mod_p(f: &Fp, p: u64) -> Option<Vec<Fp>> {
    let mut seed = 0x9E37_79B9_7F4A_7C15u64 ^ p;
    let mut out = Vec::new();
    for (g, d) in distinct_degree(f, p)? {
        equal_degree(&g, d, p, &mut seed, &mut out)?;
        if out.len() > MAX_MODULAR_FACTORS {
            return None;
        }
    }
    Some(out)
}

// ----- integer polynomials modulo m = p^k ----------------------------------------

type Zp = Vec<BigInt>;

fn reduce(a: &[BigInt], m: &BigInt) -> Zp {
    let mut r: Zp = a.iter().map(|x| x.mod_floor(m)).collect();
    while r.last().is_some_and(Zero::is_zero) {
        r.pop();
    }
    r
}

fn zmul(a: &[BigInt], b: &[BigInt], m: &BigInt) -> Zp {
    if a.is_empty() || b.is_empty() {
        return Vec::new();
    }
    let mut r = vec![BigInt::zero(); a.len() + b.len() - 1];
    for (i, x) in a.iter().enumerate() {
        for (j, y) in b.iter().enumerate() {
            r[i + j] += x * y;
        }
    }
    reduce(&r, m)
}

fn to_z(a: &Fp) -> Zp {
    a.iter().map(|&x| BigInt::from(x)).collect()
}

fn to_fp(a: &[BigInt], p: u64) -> Fp {
    let pb = BigInt::from(p);
    let mut r: Fp = a
        .iter()
        .map(|x| x.mod_floor(&pb).to_u64().expect("reduced"))
        .collect();
    trim(&mut r);
    r
}

/// Lifts `f ≡ g·h (mod p)` (f, g, h monic mod p^k) to modulo `p^k` by
/// linear Hensel steps.
fn hensel_pair(f: &[BigInt], g: &Fp, h: &Fp, p: u64, k: u32) -> Option<(Zp, Zp)> {
    let (s, t) = ext_gcd(g, h, p)?;
    let pb = BigInt::from(p);
    let mut gz = to_z(g);
    let mut hz = to_z(h);
    let mut pj = pb.clone();
    for _ in 1..k {
        if interrupted() {
            return None;
        }
        let next = &pj * &pb;
        // e = (f − g·h)/p^j mod p
        let gh = zmul(&gz, &hz, &next);
        let fr = reduce(f, &next);
        let n = fr.len().max(gh.len());
        let diff: Zp = (0..n)
            .map(|i| {
                let a = fr.get(i).cloned().unwrap_or_default();
                let b = gh.get(i).cloned().unwrap_or_default();
                (a - b).mod_floor(&next) / &pj
            })
            .collect();
        let e = to_fp(&diff, p);
        // a·g + b·h ≡ e with deg a < deg h, deg b < deg g
        let b = rem(&mul(&e, &t, p), g, p);
        let a = rem(&mul(&e, &s, p), h, p);
        let lift = |base: &mut Zp, corr: &Fp| {
            let n = base.len().max(corr.len());
            base.resize(n, BigInt::zero());
            for (i, c) in corr.iter().enumerate() {
                base[i] += &pj * BigInt::from(*c);
            }
            *base = reduce(base, &next);
        };
        lift(&mut gz, &b);
        lift(&mut hz, &a);
        pj = next;
    }
    Some((gz, hz))
}

/// Lifts every modular factor (monic) of the monic-mod-p^k `f`.
fn hensel_all(f: &[BigInt], factors: &[Fp], p: u64, k: u32) -> Option<Vec<Zp>> {
    let m = num_traits::pow(BigInt::from(p), k as usize);
    if factors.len() == 1 {
        return Some(vec![reduce(f, &m)]);
    }
    let g = &factors[0];
    let mut h: Fp = vec![1];
    for q in &factors[1..] {
        h = mul(&h, q, p);
    }
    let (gz, hz) = hensel_pair(f, g, &h, p, k)?;
    let mut out = vec![gz];
    out.extend(hensel_all(&hz, &factors[1..], p, k)?);
    Some(out)
}

/// Symmetric representative in (−m/2, m/2].
fn symmetric(a: &[BigInt], m: &BigInt) -> Zp {
    let half = m / 2u32;
    a.iter()
        .map(|x| {
            let r = x.mod_floor(m);
            if r > half { r - m } else { r }
        })
        .collect()
}

fn to_poly(a: &[BigInt]) -> Poly {
    Poly::new(
        a.iter()
            .map(|x| BigRational::from_integer(x.clone()))
            .collect(),
    )
}

fn int_coeffs(f: &Poly) -> Option<Zp> {
    f.c.iter()
        .map(|c| c.is_integer().then(|| c.to_integer()))
        .collect()
}

/// Irreducible factors over ℤ of a primitive square-free integer
/// polynomial of degree ≥ 2, or `None` when a budget is exceeded.
pub(crate) fn factor_zassenhaus(f: &Poly) -> Option<Vec<Poly>> {
    let n = f.deg();
    if !(2..=MAX_DEGREE).contains(&n) {
        return None;
    }
    let fz = int_coeffs(f)?;
    let lc = fz.last()?.clone();
    // Choose a prime: lc ≢ 0 and f square-free mod p; fewest factors.
    let mut best: Option<(u64, Vec<Fp>)> = None;
    let mut tried = 0;
    for p in PRIMES {
        if (&lc % p).is_zero() {
            continue;
        }
        let fp = monic(&to_fp(&fz, p), p);
        if deg(&fp) != n as isize {
            continue;
        }
        if deg(&gcd(&fp, &derivative(&fp, p), p)) > 0 {
            continue;
        }
        let Some(fs) = factor_mod_p(&fp, p) else {
            continue;
        };
        if fs.len() == 1 {
            return Some(vec![f.clone()]);
        }
        if best.as_ref().is_none_or(|b| fs.len() < b.1.len()) {
            best = Some((p, fs));
        }
        tried += 1;
        if tried >= 4 {
            break;
        }
    }
    let (p, mut facs) = best?;
    if facs.len() > MAX_MODULAR_FACTORS {
        return None;
    }
    // Mignotte bound: |coefficients of a factor| ≤ 2^n · ‖f‖₂; the factor
    // times lc must be recovered, so p^k > 2·|lc|·2^n·‖f‖₂.
    let norm2: BigInt = fz.iter().map(|c| c * c).sum();
    let norm = norm2.sqrt() + 1u32;
    let bound = BigInt::from(2u32) * lc.abs() * (BigInt::one() << n) * norm;
    let pb = BigInt::from(p);
    let mut k = 1u32;
    let mut m = pb.clone();
    while m <= bound {
        m *= &pb;
        k += 1;
        if k > 400 {
            return None;
        }
    }
    // f made monic mod p^k.
    let lc_inv = lc.modinv(&m)?;
    let fm: Zp = reduce(&fz.iter().map(|c| c * &lc_inv).collect::<Vec<_>>(), &m);
    facs.sort();
    let lifted = hensel_all(&fm, &facs, p, k)?;
    recombine(f, &lc, lifted, &m)
}

/// Tries products of subsets of the lifted factors (smallest subsets
/// first) as true factors.
fn recombine(f: &Poly, lc: &BigInt, mut lifted: Vec<Zp>, m: &BigInt) -> Option<Vec<Poly>> {
    let mut out = Vec::new();
    let mut rest = f.clone();
    let mut rest_lc = lc.clone();
    let mut size = 1;
    let mut tries = 0u64;
    while 2 * size <= lifted.len() {
        let r = lifted.len();
        let mut found = false;
        let mut idx: Vec<usize> = (0..size).collect();
        loop {
            tries += 1;
            if tries > MAX_SUBSETS || interrupted() {
                return None;
            }
            // Cheap prefilter: the constant term of lc·∏ h_i must divide
            // lc·f(0) (no polynomial product or trial division needed).
            let mut c0 = rest_lc.clone();
            for &i in &idx {
                c0 = (c0 * lifted[i].first().cloned().unwrap_or_default()).mod_floor(m);
            }
            let c0 = symmetric(&[c0], m).pop().unwrap_or_default();
            let f0 = &rest_lc * int_coeffs(&rest)?.first()?.clone();
            let plausible = c0.is_zero() || f0.is_zero() || (&f0 % &c0).is_zero();
            if !plausible {
                if !next_combination(&mut idx, r) {
                    break;
                }
                continue;
            }
            let mut g: Zp = vec![rest_lc.clone()];
            for &i in &idx {
                g = zmul(&g, &lifted[i], m);
            }
            let cand = to_poly(&symmetric(&g, m));
            let (_, cand) = cand.primitive();
            if cand.deg() > 0 {
                let (q, rmd) = rest.divrem(&cand);
                if rmd.is_zero() && q.c.iter().all(|c| c.is_integer()) {
                    out.push(cand);
                    rest = q.primitive().1;
                    rest_lc = int_coeffs(&rest)?.last()?.clone();
                    for &i in idx.iter().rev() {
                        lifted.remove(i);
                    }
                    found = true;
                    break;
                }
            }
            if !next_combination(&mut idx, r) {
                break;
            }
        }
        if !found {
            size += 1;
        }
    }
    if rest.deg() > 0 {
        out.push(rest);
    }
    Some(out)
}

/// Advances `idx` (strictly increasing indices below `r`) to the next
/// combination; `false` after the last one.
fn next_combination(idx: &mut [usize], r: usize) -> bool {
    let k = idx.len();
    let mut i = k;
    while i > 0 {
        i -= 1;
        if idx[i] < r - k + i {
            idx[i] += 1;
            for j in i + 1..k {
                idx[j] = idx[j - 1] + 1;
            }
            return true;
        }
    }
    false
}

/// Odd primes tried as moduli.
const PRIMES: [u64; 24] = [
    3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37, 41, 43, 47, 53, 59, 61, 67, 71, 73, 79, 83, 89, 97,
];

#[cfg(test)]
mod tests {
    use super::*;

    fn p(c: &[i64]) -> Poly {
        Poly::from_ints(c)
    }

    fn product(fs: &[Poly]) -> Poly {
        fs.iter().fold(p(&[1]), |a, b| a.mul(b))
    }

    #[test]
    fn splits_products() {
        // (x^4 − 10x^2 + 1)(x^4 + x + 1)(x^5 − x − 1): degree 13.
        let fs = [
            p(&[1, 0, -10, 0, 1]),
            p(&[1, 1, 0, 0, 1]),
            p(&[-1, -1, 0, 0, 0, 1]),
        ];
        let f = product(&fs);
        let mut got = factor_zassenhaus(&f).expect("factors");
        got.sort_by_key(Poly::deg);
        assert_eq!(got.len(), 3);
        assert_eq!(product(&got), f);
    }

    #[test]
    fn irreducible_stays_whole() {
        // x^4 − 10x^2 + 1 is irreducible over ℚ but splits modulo every prime.
        let f = p(&[1, 0, -10, 0, 1]);
        assert_eq!(factor_zassenhaus(&f).expect("ok"), vec![f]);
    }

    #[test]
    fn completeness_is_flagged() {
        // Proven: every factor of a degree-13 product.
        let fs = [
            p(&[1, 0, -10, 0, 1]),
            p(&[1, 1, 0, 0, 1]),
            p(&[-1, -1, 0, 0, 0, 1]),
        ];
        let (_, got) = product(&fs).factor_checked();
        assert!(got.iter().all(|f| f.2), "{got:?}");
        // Beyond every method's limit: returned whole, not claimed irreducible.
        let mut c = vec![0i64; 71];
        c[0] = -3;
        c[1] = 1;
        c[70] = 1;
        let (_, got) = p(&c).factor_checked();
        assert_eq!(got.len(), 1);
        assert!(!got[0].2);
        // Its roots are then numeric.
        let roots = super::super::solve::poly_roots(&p(&c), false);
        assert!(roots.iter().all(|(r, _)| r.is_num()), "{roots:?}");
    }

    #[test]
    fn non_monic() {
        let fs = [p(&[1, 0, 3]), p(&[-1, 2, 0, 5])];
        let f = product(&fs);
        let got = factor_zassenhaus(&f).expect("factors");
        assert_eq!(got.len(), 2);
        assert_eq!(product(&got), f);
    }
}
