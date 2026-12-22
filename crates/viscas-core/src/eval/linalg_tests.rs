//! Tests of the matrix, vector and number-theory builtins. Results are
//! checked by their defining property (A·A⁻¹ = I, A·v = λv, A·x = b, …).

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

cases! {
    det_2x2: "det([[1, 2], [3, 4]])" => "-2";
    det_3x3: "det([[2, 0, 1], [1, 3, 2], [1, 1, 2]])" => "6";
    det_singular: "det([[1, 2], [2, 4]])" => "0";
    det_symbolic: "det([[a, b], [c, d]])" => "a·d - b·c";
    det_surd: "det([[√2, 1], [1, √2]])" => "1";
    det_identity: "det(identity(4))" => "1";
    inv_2x2: "inv([[1, 2], [3, 4]])" => "[[-2, 1], [3/2, -1/2]]";
    inv_times: "[[2, 1], [1, 1]] * inv([[2, 1], [1, 1]])" => "[[1, 0], [0, 1]]";
    inv_3x3_check: "M := [[1, 2, 0], [0, 1, 3], [2, 0, 1]]; M * inv(M)" => "[[1, 0, 0], [0, 1, 0], [0, 0, 1]]";
    inv_symbolic: "inv([[a, 0], [0, b]])" => "[[1/a, 0], [0, 1/b], a ≠ 0, b ≠ 0, \"singular when a = 0 or b = 0\"]";
    rank_full: "rank([[1, 2], [3, 4]])" => "2";
    rank_def: "rank([[1, 2, 3], [2, 4, 6], [1, 1, 1]])" => "2";
    rank_zero_row: "rank([[0, 0], [0, 0]])" => "0";
    rref_3x3: "rref([[1, 2, 3], [4, 5, 6], [7, 8, 9]])" => "[[1, 0, -1], [0, 1, 2], [0, 0, 0]]";
    trace_3: "trace([[1, 2, 3], [4, 5, 6], [7, 8, 9]])" => "15";
    nullspace_check: "A := [[1, 2, 3], [4, 5, 6], [7, 8, 9]]; A * nullspace(A)[1]" => "[0, 0, 0]";
    nullspace_full_rank: "nullspace([[1, 0], [0, 1]])" => "[]";
    charpoly_default: "charpoly([[1, 2], [3, 4]])" => "λ^2 - 5λ - 2";
    eigen_diag: "eigenvalues([[3, 0], [0, -1]])" => "[-1, 3]";
    eigen_sym: "eigenvalues([[2, 1], [1, 2]])" => "[1, 3]";
    eigen_repeated: "eigenvalues([[2, 1], [0, 2]])" => "[2, 2]";
    eigen_3x3: "eigenvalues([[2, 0, 0], [0, 3, 4], [0, 4, 9]])" => "[1, 2, 11]";
    eigvec_defective: "eigenvectors([[2, 1], [0, 2]])" => "[[2, 2, [[1, 0]]]]";
    eigvec_check: "A := [[4, 1], [2, 3]]; E := eigenvectors(A); A * E[1][3][1] - E[1][1] * E[1][3][1]" => "[0, 0]";
    linsolve_unique: "linsolve([[2, 1], [1, 3]], [3, 5])" => "[4/5, 7/5]";
    linsolve_inconsistent: "linsolve([[1, 1], [1, 1]], [1, 2])" => "[]";
    linsolve_param: "linsolve([[1, 1]], [2])" => "[-t_1 + 2, t_1]";
    linsolve_symbolic: "linsolve([[a, 1], [1, -1]], [1, 0])" => "[1/(a + 1), 1/(a + 1), a + 1 ≠ 0, \"singular when a + 1 = 0\"]";
    dot_vec: "dot([1, 2], [3, 4])" => "11";
    dot_symbolic: "dot([a, b], [a, b])" => "a^2 + b^2";
    cross_lists: "cross([1, 2, 3], [4, 5, 6])" => "[-3, 6, -3]";
    cross_points: "cross((1, 0, 0), (0, 1, 0))" => "(0, 0, 1)";
    norm_vec: "norm([1, 2, 2])" => "3";
    norm_surd: "norm([1, 2])" => "√5";
    norm_matrix: "norm([[1, 1], [1, 1]])" => "2";
    nextprime_big: "nextprime(1000000)" => "1000003";
    nextprime_neg: "nextprime(-5)" => "2";
    prevprime_q: "prevprime(100)" => "97";
    totient_prime: "totient(13)" => "12";
    totient_one: "totient(1)" => "1";
    divisors_prime: "divisors(13)" => "[1, 13]";
    divisors_square: "divisors(36)" => "[1, 2, 3, 4, 6, 9, 12, 18, 36]";
    modinv_q: "modinv(17, 3120)" => "2753";
    modpow_rsa: "modpow(65, 17, 3233)" => "2790";
    modpow_neg: "modpow(3, -1, 7)" => "5";
    crt_pair: "crt([1, 2], [3, 5])" => "7";
    crt_noncoprime: "crt([1, 3], [4, 6])" => "9";
}

#[test]
fn errors() {
    assert!(matches!(
        err("inv([[1, 2], [2, 4]])").kind,
        ErrorKind::Number(_)
    ));
    assert_eq!(err("det([[1, 2, 3], [4, 5, 6]])").kind, ErrorKind::Type);
    assert!(matches!(err("modinv(2, 4)").kind, ErrorKind::Number(_)));
    assert!(matches!(
        err("crt([1, 2], [4, 6])").kind,
        ErrorKind::Number(_)
    ));
    assert_eq!(err("cross([1, 2], [3, 4])").kind, ErrorKind::Other);
    assert!(matches!(err("prevprime(2)").kind, ErrorKind::Number(_)));
}

#[test]
fn complex_eigenvalues() {
    let mut s = Session::new();
    s.opts.complex = true;
    assert_eq!(
        s.eval("eigenvalues([[0, -1], [1, 0]])")
            .unwrap()
            .to_string(),
        "[-i, i]"
    );
}

#[test]
fn eigen_surd_check() {
    // A v = λ v for irrational eigenvalues.
    let src = "A := [[1, 2], [3, 4]]; E := eigenvectors(A); \
               [simplify(A * E[k][3][1] - E[k][1] * E[k][3][1]) for k = [1, 2]]";
    assert_eq!(ev(src), "[[0, 0], [0, 0]]");
}

#[test]
fn steps_for_matrices() {
    let v = ev("steps(rref([[1, 2], [3, 4]]))");
    assert!(v.contains("eliminate in column 1"), "{v}");
}
