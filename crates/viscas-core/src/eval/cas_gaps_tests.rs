//! Regression tests for the known CAS gaps: domain-aware solving,
//! ζ / power-series sums, side conditions of symbolic linear algebra,
//! exact roots of high-degree polynomials, and more antiderivatives.

use super::*;

fn ev(src: &str) -> String {
    let mut s = Session::new();
    match s.eval(src) {
        Ok(v) => v.to_string(),
        Err(e) => panic!("`{src}` failed: {e}"),
    }
}

fn err(src: &str) -> String {
    match Session::new().eval(src) {
        Ok(v) => panic!("`{src}` should fail, got {v}"),
        Err(e) => e.to_string(),
    }
}

macro_rules! cases {
    ($($name:ident: $src:expr => $want:expr;)*) => {
        $(
            #[test]
            fn $name() {
                assert_eq!(ev($src), $want, "source: {}", $src);
            }
        )*
    };
}

// ----- 1. the domain of the original expression -------------------------------

cases! {
    domain_removable_ineq: "solve(x/x > 0, x)" => "[x < 0, x > 0]";
    domain_removable_eq: "solve(x/x = 1, x)" => "[x < 0, x > 0]";
    domain_removable_none: "solve(x/x = 2, x)" => "[]";
    domain_removable_product: "solve(x·(1/x) > 0, x)" => "[x < 0, x > 0]";
    domain_hole_rational: "solve((x^2 - 1)/(x - 1) = 2, x)" => "[]";
    domain_hole_root: "solve(x^2/x = 0, x)" => "[]";
    domain_hole_kept: "solve(x^2/x = 1, x)" => "[1]";
    domain_sqrt_squared: "solve((√x)^2 = x, x)" => "[x ≥ 0]";
    domain_sqrt_squared_ineq: "solve((√x)^2 > -1, x)" => "[x ≥ 0]";
    domain_log_cancelled: "solve(ln(x) - ln(x) = 0, x)" => "[x > 0]";
    domain_user_function: "f(t) := t/t; solve(f(x) = 1, x)" => "[x < 0, x > 0]";
    domain_other_param: "solve(a/a = 1, x)" => "true";
    domain_simplify_unchanged: "simplify(x/x)" => "1";
    domain_limit_one_sided: "limit(ln(x), x, 0)" => "-∞";
    domain_limit_sqrt: "limit(√x, x, 0)" => "0";
}

#[test]
fn domain_limit_outside() {
    let e = err("limit(√x, x, -1)");
    assert!(e.contains("not defined"), "{e}");
}

// ----- 2. ζ, η, arithmetico-geometric and power-series sums -------------------------

cases! {
    zeta_two: "summation(1/k^2, k, 1, ∞)" => "π^2/6";
    zeta_four: "∑(k = 1, ∞) 1/k^4" => "π^4/90";
    zeta_six_scaled: "summation(3/k^6, k, 1, ∞)" => "π^6/315";
    zeta_odd_symbolic: "summation(1/k^3, k, 1, ∞)" => "zeta(3)";
    zeta_shifted: "summation(1/k^2, k, 3, ∞)" => "π^2/6 - 5/4";
    eta_one: "summation((-1)^(k+1)/k, k, 1, ∞)" => "ln(2)";
    eta_two: "summation((-1)^(k+1)/k^2, k, 1, ∞)" => "π^2/12";
    eta_three: "summation((-1)^k/k^3, k, 1, ∞)" => "-3zeta(3)/4";
    zeta_fn_even: "zeta(2)" => "π^2/6";
    zeta_fn_zero: "zeta(0)" => "-1/2";
    zeta_fn_neg_odd: "zeta(-1)" => "-1/12";
    zeta_fn_neg_even: "zeta(-2)" => "0";
    zeta_fn_numeric: "zeta(3)" => "≈1.20205690316";
    zeta_fn_half: "zeta(1/2)" => "≈-1.46035450881";
    zeta_fn_neg_frac: "zeta(-1/2)" => "≈-0.207886224977";
    zeta_fn_symbolic: "simplify(zeta(3) + zeta(3))" => "2zeta(3)";
    arith_geo_inf: "summation(k/2^k, k, 1, ∞)" => "2";
    arith_geo_inf_sq: "summation(k^2/2^k, k, 1, ∞)" => "6";
    arith_geo_inf_poly: "summation((k + 1)/3^k, k, 0, ∞)" => "9/4";
    exp_series: "summation(x^k/k!, k, 0, ∞)" => "e^x";
    exp_series_shift: "summation(x^k/k!, k, 1, ∞)" => "e^x - 1";
    exp_series_const: "summation(1/k!, k, 0, ∞)" => "e";
    exp_series_two: "summation(2^k/fact(k), k, 0, ∞)" => "e^2";
    sin_series: "summation((-1)^k x^(2k+1)/(2k+1)!, k, 0, ∞)" => "sin(x)";
    cos_series: "summation((-1)^k x^(2k)/(2k)!, k, 0, ∞)" => "cos(x)";
    cosh_series: "summation(x^(2k)/(2k)!, k, 0, ∞)" => "cosh(x)";
    log_series_const: "summation(1/(k 2^k), k, 1, ∞)" => "ln(2)";
    atan_series: "summation((-1)^k/(2k + 1), k, 0, ∞)" => "π/4";
    odd_zeta: "summation(1/(2k + 1)^2, k, 0, ∞)" => "π^2/8";
    shifted_zeta: "summation(1/(k + 1)^2, k, 1, ∞)" => "π^2/6 - 1";
    poly_exp_series: "summation(k/k!, k, 1, ∞)" => "e";
    poly_exp_series_x: "simplify(summation(k x^k/k!, k, 0, ∞))" => "e^x·x";
    sinh_shift: "summation(x^(2k+1)/(2k+1)!, k, 1, ∞)" => "-x + sinh(x)";
    log_plus_series: "summation((-1)^(k+1) x^k/k, k, 1, ∞)" => "ln(x + 1)";
    atan_x_series: "summation((-1)^k x^(2k+1)/(2k+1), k, 0, ∞)" => "atan(x)";
    geometric_symbolic: "summation(x^k, k, 0, ∞)" => "-1/(x - 1)";
    arith_geo_symbolic: "summation(k x^k, k, 1, ∞)" => "x/(x - 1)^2";
}

#[test]
fn zeta_divergent() {
    for src in [
        "summation(1/k, k, 1, ∞)",
        "summation(1/√k, k, 1, ∞)",
        "summation(2^k/k, k, 1, ∞)",
        "summation((-1)^k, k, 1, ∞)",
        "zeta(1)",
    ] {
        let e = err(src);
        assert!(
            e.contains("diverge") || e.contains("pole") || e.contains("undefined"),
            "{src}: {e}"
        );
    }
}

#[test]
fn arith_geo_finite_matches_direct_sums() {
    for (f, lo) in [
        ("k 2^k", 0),
        ("k^2·3^k", 1),
        ("(2k + 1) (1/2)^k", 0),
        ("k x^k", 1),
    ] {
        for n in [3, 7] {
            let diff = ev(&format!(
                "s := summation({f}, k, {lo}, n); cancel(subs(s, n, {n}) - summation({f}, k, {lo}, {n}))"
            ));
            assert_eq!(diff, "0", "{f} up to {n}");
        }
    }
}

#[test]
fn power_series_symbolic_ratio() {
    let s = ev("summation(k x^k, k, 1, ∞)");
    let v = ev(&format!("subs({s}, x, 1/3)"));
    assert_eq!(v, "3/4", "{s}");
    let l = ev("summation(x^k/k, k, 1, ∞)");
    assert!(l.contains("ln"), "{l}");
    assert_eq!(ev(&format!("simplify(subs({l}, x, 1/2))")), "ln(2)");
}

// ----- 3. side conditions of symbolic linear algebra -------------------------------

cases! {
    cond_inv: "inv([[a, 1], [1, 1]])" =>
        "[[1/(a - 1), -1/(a - 1)], [-1/(a - 1), a/(a - 1)], a - 1 ≠ 0, \"singular when a - 1 = 0\"]";
    cond_inv_general: "inv([[a, b], [c, d]])" =>
        "[[d/(a·d - b·c), -b/(a·d - b·c)], [-c/(a·d - b·c), a/(a·d - b·c)], a·d - b·c ≠ 0, \"singular when a·d - b·c = 0\"]";
    cond_rref: "rref([[a, 1], [1, 1]])" =>
        "[[1, 0], [0, 1], a - 1 ≠ 0, \"singular when a - 1 = 0\"]";
    cond_rank: "rank([[a, 1], [1, 1]])" => "[2, a - 1 ≠ 0, \"singular when a - 1 = 0\"]";
    cond_rank_two_cases: "rank([[1, a], [a, 1]])" =>
        "[2, a - 1 ≠ 0, a + 1 ≠ 0, \"singular when a - 1 = 0 or a + 1 = 0\"]";
    cond_rank_degenerate: "rank([[a, 0], [0, 0]])" => "[1, a ≠ 0]";
    cond_linsolve: "linsolve([[a, 1], [1, 1]], [1, 2])" =>
        "[-1/(a - 1), (2a - 1)/(a - 1), a - 1 ≠ 0, \"singular when a - 1 = 0\"]";
    cond_nullspace: "nullspace([[a, 1], [1, 1]])" => "[a - 1 ≠ 0, \"singular when a - 1 = 0\"]";
    cond_eigenvectors: "eigenvectors([[a, 1], [0, b]])" =>
        "[[a, 1, [[1, 0]]], [b, 1, [[-1/(a - b), 1]]], a - b ≠ 0]";
    cond_numeric_unchanged: "inv([[1, 2], [3, 4]])" => "[[-2, 1], [3/2, -1/2]]";
    cond_constant_pivot_unchanged: "rank([[1, a], [2, 2a]])" => "1";
    cond_det_plain: "det([[a, 1], [1, 1]])" => "a - 1";
}

// ----- 4. exact roots of high-degree polynomials and eigenvalues -------------------

cases! {
    roots_degree13_factored: "roots(expand((x^4 - 10x^2 + 1)(x^4 + x + 1)(x^5 - x - 1)))" =>
        "[-√(2√6 + 5), -√(5 - 2√6), √(5 - 2√6), ≈1.16730397826, √(2√6 + 5)]";
    factor_degree13: "factor(expand((x^4 - 10x^2 + 1)(x^4 + x + 1)(x^5 - x - 1)))" =>
        "(x^4 - 10x^2 + 1)(x^4 + x + 1)(x^5 - x - 1)";
    roots_ferrari: "roots(x^4 + 4x - 1)" => "[-(√(4√2 - 2) + √2)/2, √(4√2 - 2)/2 - √2/2]";
    solve_ferrari: "solve(x^4 + 4x - 1 = 0, x)" => "[-(√(4√2 - 2) + √2)/2, √(4√2 - 2)/2 - √2/2]";
    roots_quartic_too_large: "roots(x^4 - 4x^3 + 2x - 1)" => "[≈-0.817866051584, ≈3.88451768694]";
    roots_binomial: "roots(x^5 - 2)" => "[2^(1/5)]";
    roots_binomial_even: "roots(x^6 - 2)" => "[-2^(1/6), 2^(1/6)]";
}

#[test]
fn exact_roots_are_roots() {
    let mut s = Session::new();
    s.opts.complex = true;
    for (p, n) in [
        ("x^4 + 4x - 1", 4),
        ("x^4 + x^3 + x^2 + x + 1", 4),
        ("x^5 - 2", 5),
    ] {
        let r = s.eval(&format!("roots({p})")).expect("roots").to_string();
        assert!(!r.contains('≈'), "{p}: {r}");
        let check = s
            .eval(&format!(
                "R := roots({p}); [abs(num(subs({p}, x, r))) < 10^-12 for r = R]"
            ))
            .expect("check")
            .to_string();
        assert_eq!(
            check,
            format!("[{}]", vec!["true"; n].join(", ")),
            "{p}: {r}"
        );
    }
}

#[test]
fn eigenvalues_6x6_exact() {
    // Companion matrix of (x^2 − 2)(x^4 + 4x − 1).
    let a = "[[0, 0, 0, 0, 0, -2], [1, 0, 0, 0, 0, 8], [0, 1, 0, 0, 0, 1], \
             [0, 0, 1, 0, 0, -4], [0, 0, 0, 1, 0, 2], [0, 0, 0, 0, 1, 0]]";
    let mut s = Session::new();
    s.opts.complex = true;
    let r = s
        .eval(&format!("eigenvalues({a})"))
        .expect("eigenvalues")
        .to_string();
    assert!(!r.contains('≈'), "{r}");
    assert!(r.contains("√(4√2 - 2)") && r.contains("√2"), "{r}");
    let check = s
        .eval(&format!(
            "A := {a}; P := charpoly(A, x); [abs(num(subs(P, x, l))) < 10^-10 for l = eigenvalues(A)]"
        ))
        .expect("check")
        .to_string();
    assert_eq!(check, "[true, true, true, true, true, true]", "{r}");
}

// ----- 5. more antiderivatives -------------------------------------------------------

cases! {
    int_quadratic_squared: "integrate(1/(x^2 + 1)^2, x)" => "atan(x)/2 + x/(2(x^2 + 1))";
    int_quadratic_cubed: "integrate(1/(x^2 + 1)^3, x)" =>
        "3atan(x)/8 + 3x/(8(x^2 + 1)) + x/(4(x^2 + 1)^2)";
    int_quadratic_shifted_squared: "integrate(1/(x^2 + 2x + 2)^2, x)" =>
        "atan(x + 1)/2 + (x + 1)/(2(x^2 + 2x + 2))";
    int_definite_quadratic_squared: "∫(0, 1) 1/(x^2 + 1)^2 dx" => "π/8 + 1/4";
    int_inv_sqrt_linear_term: "integrate(1/√(x^2 + 2x + 2), x)" => "asinh(x + 1)";
    int_inv_sqrt_concave: "integrate(1/√(-x^2 + 2x + 3), x)" => "asin(x/2 - 1/2)";
    int_inv_sqrt_acosh: "integrate(1/√(x^2 + 4x + 3), x)" => "acosh(x + 2)";
    int_sqrt_linear_term: "integrate(√(x^2 + 2x + 2), x)" =>
        "(x + 1)·√(x^2 + 2x + 2)/2 + asinh(x + 1)/2";
    int_linear_over_sqrt: "integrate(x/√(x^2 + 2x + 2), x)" => "√(x^2 + 2x + 2) - asinh(x + 1)";
    int_linear_over_quadratic: "integrate(x/(x^2 + 2x + 5), x)" =>
        "-atan(x/2 + 1/2)/2 + ln(|x^2 + 2x + 5|)/2";
}

/// Every new antiderivative differentiates back to the integrand
/// (numerically, at several points).
#[test]
fn new_antiderivatives_verified() {
    for f in [
        "1/(x^2 + 1)^2",
        "1/(x^2 + 1)^3",
        "(3x + 1)/(x^2 + x + 1)^2",
        "x^3/(x^2 + 1)^2",
        "1/((x^2 + 1)^2·(x - 1))",
        "1/(x·(x^2 + 1)^2)",
        "1/√(x^2 + 2x + 2)",
        "1/√(-x^2 + 2x + 3)",
        "√(x^2 + 2x + 2)",
        "√(-x^2 + 2x + 3)",
        "(2x + 3)/√(4x - x^2)",
    ] {
        let check = ev(&format!(
            "F := integrate({f}, x); g := expand(diff(F, x) - ({f})); \
             [abs(num(subs(g, x, t))) < 10^-9 for t = [0.3, 0.7, 1.4]]"
        ));
        assert_eq!(check, "[true, true, true]", "{f}");
    }
}

// ----- 6. absolute values / even roots of squares, call-or-product -----------------

cases! {
    abs_sqrt_square: "solve(√(x^2) = x, x)" => "[x ≥ 0]";
    abs_sqrt_square_neg: "solve(√(x^2) = -x, x)" => "[x ≤ 0]";
    abs_identity: "solve(|x| = x, x)" => "[x ≥ 0]";
    abs_identity_neg: "solve(|x| = -x, x)" => "[x ≤ 0]";
    abs_shifted: "solve(|x - 1| = x - 1, x)" => "[x ≥ 1]";
    abs_fourth_root: "solve(root(x^4, 4) = x, x)" => "[x ≥ 0]";
    abs_plain_still_values: "solve(|x| = 2, x)" => "[-2, 2]";
    abs_ineq: "solve(√(x^2) < 2, x)" => "[-2 < x < 2]";
    abs_no_solution: "solve(|x| = x - 1, x)" => "[]";
    product_call_pow: "expand(x (y + 1)^2)" => "x·y^2 + 2x·y + x";
    product_call_pow_nospace: "expand(x(y + 1)^2)" => "x·y^2 + 2x·y + x";
    product_call_pow_number: "a := 3; a (2)^2" => "12";
    product_call_fact: "expand(x (3)!)" => "6x";
    product_number_paren: "expand(2 (x + 1)^2)" => "2x^2 + 4x + 2";
    product_call_solve: "solve(x (x - 1)^2 = 0, x)" => "[0, 1]";
    product_call_limit: "limit(x (x + 1)^2/x, x, 0)" => "1";
    product_call_function_stays_call: "f(t) := t + 1; f (2)^2" => "9";
    stored_domain_hole: "g := simplify(x^2/x); solve(g = 0, x)" => "[]";
    stored_domain_cancel: "h := cancel((x^2 - 1)/(x - 1)); solve(h = 2, x)" => "[]";
    stored_domain_kept: "g := simplify(x^2/x); g" => "x";
    stored_domain_user_fn: "g(x) := x/x; solve(g(x) > 0, x)" => "[x < 0, x > 0]";
}

#[test]
fn product_call_in_plots() {
    let e = crate::syntax::parse_expr("x (x + 1)^2").expect("parses");
    let f = compile_plot_fn(&e, &["x"], &Env::new(), &EvalOptions::default()).expect("compiles");
    assert!((f.eval(&[2.0]) - 18.0).abs() < 1e-12);
}

// ----- review of #34 ------------------------------------------------------------------

#[test]
fn zeta_at_float_zero() {
    let mut s = Session::new();
    s.opts.float64 = true;
    let v = s.eval("zeta(0.0)").expect("float64 zeta(0)").to_string();
    assert!(v.contains("-0.5"), "{v}");
    let prec = crate::number::Precision::digits(50);
    let zero = crate::number::Number::Float(crate::number::BigFloat::zero(prec.bits()));
    let v = zero.zeta(prec).expect("precise zeta(0)");
    assert_eq!(v.to_f64(), -0.5);
    let e = crate::syntax::parse_expr("zeta(x)").expect("parses");
    let f = compile_plot_fn(&e, &["x"], &Env::new(), &EvalOptions::default()).expect("compiles");
    assert_eq!(f.eval(&[0.0]), -0.5);
    assert!((f.eval(&[-1.0]) + 1.0 / 12.0).abs() < 1e-12);
}

#[test]
fn limit_at_isolated_domain_point() {
    // √(−x²) is defined only at x = 0.
    assert_eq!(ev("limit(√(-x^2), x, 0)"), "0");
}

#[test]
fn solve_through_function_value() {
    assert_eq!(
        ev("s := solve; res := s(x/x > 0, x); res"),
        "[x < 0, x > 0]"
    );
    // A failed call leaves no stale domain behind.
    let mut s = Session::new();
    assert!(s.eval("solve(x/x = 1, x, 1, 2, 3)").is_err());
    assert_eq!(
        s.eval("solve(x^2 = 4, x)").expect("solve").to_string(),
        "[-2, 2]"
    );
}

#[test]
fn integrate_large_coefficients_verified() {
    assert_eq!(ev("integrate(10^12 x^3, x)"), "250000000000x^4");
    assert_eq!(ev("integrate(a x^2, x)"), "a·x^3/3");
    // Defined only for |x| < 1/10: enough sample points still check it.
    assert_eq!(ev("integrate(1/√(1 - 100x^2), x)"), "asin(10x)/10");
}
