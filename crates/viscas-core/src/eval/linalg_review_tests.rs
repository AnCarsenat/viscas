//! Regression tests for the PR #32 review.

use super::*;

fn ev(src: &str) -> String {
    let mut s = Session::new();
    match s.eval(src) {
        Ok(v) => v.to_string(),
        Err(e) => panic!("`{src}` failed: {e}"),
    }
}

fn ev_complex(src: &str) -> String {
    let mut s = Session::new();
    s.opts.complex = true;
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
fn symbolic_matrix_products() {
    assert_eq!(ev("simplify([[a, 2], [3, 4]] * [1, 1])"), "[a + 2, 7]");
    assert_eq!(
        ev("simplify([[a, 0], [0, 1]] * [[1, 2], [3, 4]])"),
        "[[a, 2a], [3, 4]]"
    );
    assert_eq!(
        ev("simplify([[1, 2], [3, 4]] * [[a, 0], [0, 1]])"),
        "[[a, 2], [3a, 4]]"
    );
    assert!(
        err("simplify([[a, 2], [3, 4]] * [1, 1, 1])")
            .message
            .contains("cannot multiply")
    );
    // Flat lists stay element-wise.
    assert_eq!(ev("[1, 2] * [3, 4]"), "[3, 8]");
    assert_eq!(ev("simplify([a, 2] * [3, 4])"), "[3a, 8]");
}

#[test]
fn complex_eigenvalues_need_complex_mode() {
    assert!(
        err("eigenvalues([[0, -1], [1, 0]])")
            .message
            .contains("complex mode")
    );
    assert!(
        err("eigenvectors([[0, -1], [1, 0]])")
            .message
            .contains("complex mode")
    );
    assert_eq!(ev_complex("eigenvalues([[0, -1], [1, 0]])"), "[-i, i]");
}

#[test]
fn repeated_symbolic_eigenvalues() {
    assert_eq!(ev("eigenvalues([[√2, 1], [0, √2]])"), "[√2, √2]");
    assert_eq!(ev("eigenvalues([[a, 1], [0, a]])"), "[a, a]");
    assert_eq!(ev("roots((x - a)^2 (x + 1), x)"), "[-1, a, a]");
}

#[test]
fn tiny_pivots_are_not_zero() {
    assert_eq!(
        ev("det([[√2/10^30, 0], [0, 1]])"),
        "√2/1000000000000000000000000000000"
    );
    assert_eq!(ev("rank([[√2/10^30, 0], [0, 1]])"), "2");
    assert_eq!(
        ev("linsolve([[√2/10^30]], [1])"),
        "[500000000000000000000000000000√2]"
    );
}

#[test]
fn identically_zero_symbolic_pivots() {
    assert_eq!(ev("rank([[sin(t)^2 + cos(t)^2 - 1, 1], [0, 1]])"), "1");
    assert_eq!(ev("det([[sin(t)^2 + cos(t)^2 - 1, 1], [0, 1]])"), "0");
    assert!(matches!(
        err("inv([[sin(t)^2 + cos(t)^2 - 1, 1], [0, 1]])").kind,
        ErrorKind::Number(_)
    ));
}

#[test]
fn numeric_eigenvectors() {
    // Degree-5 characteristic polynomial: numeric eigenvalues and vectors.
    let src = "A := [[2, 1, 0, 0, 0], [1, 3, 1, 0, 0], [0, 1, 4, 1, 0], [0, 0, 1, 5, 1], [0, 0, 0, 1, 7]]; \
               E := eigenvectors(A); [len(E), len(E[1][3])]";
    assert_eq!(ev(src), "[5, 1]");
    let check = "A := [[2, 1, 0, 0, 0], [1, 3, 1, 0, 0], [0, 1, 4, 1, 0], [0, 0, 1, 5, 1], [0, 0, 0, 1, 7]]; \
                 E := eigenvectors(A); v := E[3][3][1]; norm(A * v - E[3][1] * v) < 10^-9";
    assert_eq!(ev(check), "true");
}

#[test]
fn side_conditions_reported() {
    assert_eq!(
        ev("linsolve([[a, 1], [1, -1]], [1, 0])"),
        "[1/(a + 1), 1/(a + 1), a + 1 ≠ 0, \"singular when a + 1 = 0\"]"
    );
}

#[test]
fn inner_and_norm() {
    assert_eq!(ev("dot([1, i], [1, i])"), "0");
    assert_eq!(ev("inner([1, i], [1, i])"), "2");
    assert_eq!(ev("norm([1, i])"), "√2");
    assert_eq!(ev("norm([a, b])"), "√(a^2 + b^2)");
}

#[test]
fn limits() {
    assert!(err("prevprime(2)").message.contains("no prime below 2"));
    assert!(
        err("det([[a + k + m for m = [1..13]] for k = [1..13]])")
            .message
            .contains("too large")
    );
}
