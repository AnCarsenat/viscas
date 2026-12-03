//! Regression tests for the PR #31 review: divergent integrals, sums and
//! limits must not get finite values; non-analytic series; bounds.

use super::*;

fn ev(src: &str) -> String {
    let mut s = Session::new();
    match s.eval(src) {
        Ok(v) => v.to_string(),
        Err(e) => panic!("`{src}` failed: {e}"),
    }
}

fn err(src: &str) -> EvalError {
    match Session::new().eval(src) {
        Ok(v) => panic!("`{src}` should fail, got {v}"),
        Err(e) => e,
    }
}

#[test]
fn integral_over_a_pole_diverges() {
    assert!(
        err("integrate(1/x^2, x, -1, 1)")
            .message
            .contains("diverge")
    );
    assert!(err("integrate(1/x, x, -1, 1)").message.contains("diverge"));
    assert!(err("integrate(1/x, x, -1, 2)").message.contains("diverge"));
    assert!(
        err("integrate(tan(x), x, 0, 2)")
            .message
            .contains("diverge")
    );
    // Integrable endpoint singularity stays exact.
    assert_eq!(ev("integrate(1/sqrt(x), x, 0, 1)"), "2");
    // Symbolic bounds are fine.
    assert_eq!(ev("integrate(x, x, 0, a)"), "a^2/2");
}

#[test]
fn divergent_series_and_limits() {
    assert!(err("∑(k = 0, ∞) (-2)^k").message.contains("diverges"));
    assert!(err("∑(k = 0, ∞) (-1)^k").message.contains("diverges"));
    assert!(err("∑(k = 1, ∞) 2^k").message.contains("diverges"));
    assert!(err("summation(1, k, 1, ∞)").message.contains("diverges"));
    assert!(err("limit((-2)^n, n, ∞)").message.contains("oscillates"));
    assert!(err("limit((-1)^n, n, ∞)").message.contains("oscillates"));
    assert_eq!(ev("limit(2^n, n, ∞)"), "∞");
    assert_eq!(ev("limit((1/2)^n, n, ∞)"), "0");
    assert_eq!(ev("limit((-1/2)^n, n, ∞)"), "0");
    assert_eq!(ev("∑(k = 0, ∞) (-1/2)^k"), "2/3");
}

#[test]
fn non_analytic_points() {
    assert!(
        err("limit(abs(x)/x, x, 0)")
            .message
            .contains("does not exist")
    );
    assert_eq!(ev("limit(abs(x)/x, x, 0, \"+\")"), "1");
    assert_eq!(ev("limit(abs(x)/x, x, 0, \"-\")"), "-1");
    // The domain of ln is x > 0: the limit at 0 is taken from the right.
    assert_eq!(ev("limit(ln(x), x, 0)"), "-∞");
    assert_eq!(ev("limit(ln(x), x, 0, \"+\")"), "-∞");
    assert_eq!(ev("limit(ln(x^2), x, 0)"), "-∞");
}

#[test]
fn non_integer_bounds_are_errors() {
    assert!(err("∑(k = 1, 2.5) k").message.contains("integer"));
    assert!(err("∏(k = 1/2, 3) k").message.contains("integer"));
    assert!(err("summation(k, k, 1, 5/2)").message.contains("integer"));
    assert!(err("product(k, k, 1, 5/2)").message.contains("integer"));
}

#[test]
fn degenerate_square_roots() {
    // a = 0 or k = 0 in 1/√(a x² + k) must not divide by zero.
    match Session::new().eval("integrate(1/sqrt(x^2), x)") {
        Ok(_) => assert_eq!(
            ev("simplify(diff(integrate(1/sqrt(x^2), x), x) - 1/sqrt(x^2))"),
            "0"
        ),
        Err(e) => assert_eq!(e.kind, ErrorKind::Unsupported, "{e}"),
    }
    assert_eq!(ev("integrate(1/sqrt(4), x)"), "x/2");
}

#[test]
fn squeeze_rule() {
    assert_eq!(ev("limit(x sin(1/x), x, 0)"), "0");
    assert_eq!(ev("limit(sin(x)/x, x, ∞)"), "0");
    assert_eq!(ev("limit(cos(x)/x^2, x, -∞)"), "0");
    assert!(err("limit(sin(x), x, ∞)").message.contains("oscillates"));
}

#[test]
fn new_integral_forms() {
    // F' = f at several points (F found symbolically).
    let check = |src: &str| {
        for t in ["0.3", "0.7", "1.5"] {
            let mut s = Session::new();
            let v = s
                .eval(&format!(
                    "subs(diff(integrate({src}, x), x) - ({src}), x, {t})"
                ))
                .unwrap_or_else(|e| panic!("∫ {src}: {e}"));
            assert!(v.to_f64().abs() < 1e-12, "∫ {src} at {t}: {v}");
        }
    };
    check("e^x sin(x)");
    check("e^x cos(x)");
    check("e^(2x) sin(3x)");
    check("sqrt(4 - x^2)");
    check("sqrt(x^2 + 9)");
    check("sqrt(x^2 - 1)");
}

#[test]
fn robustness() {
    // Telescoping with a pole inside the range has no closed form.
    assert!(
        Session::new()
            .eval("summation(1/(k (k - 3)), k, 1, n)")
            .is_err()
    );
    // A zero factor makes the product zero.
    assert_eq!(ev("product(k - 3, k, 1, n)"), "0");
    // Series at infinity is in powers of 1/x.
    assert_eq!(ev("series(x/(x - 1), x, ∞, 3)"), "1/x + 1/x^2 + 1");
    // Plain numeric bounds still loop when the body is not symbolic-friendly.
    assert_eq!(ev("∑(k = 1, 3) [k, 1][1]"), "6");
}
