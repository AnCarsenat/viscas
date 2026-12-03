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
