//! LaTeX golden tests: symbolic results ([`Sym::to_latex`]), step terms
//! and the syntax tree ([`crate::syntax::Expr::to_latex`]).

use super::expr::Sym;
use super::steps::Term;
use crate::eval::Session;
use crate::syntax::{parse_expr, parse_statement};

/// `src` parsed as a symbolic expression, in LaTeX.
fn sym(src: &str) -> String {
    super::convert::parse_sym(src).unwrap().to_latex()
}

/// The value of `src` (a CAS call), in LaTeX.
fn val(src: &str) -> String {
    let v = Session::new().eval(src).unwrap();
    v.as_sym()
        .unwrap_or_else(|| panic!("{src} is not symbolic: {v}"))
        .to_latex()
}

fn ast(src: &str) -> String {
    parse_expr(src).unwrap().to_latex()
}

macro_rules! golden {
    ($($name:ident: $f:ident($src:expr) => $want:expr;)*) => {
        $(#[test]
        fn $name() {
            assert_eq!($f($src), $want, "{}", $src);
        })*
    };
}

golden! {
    sym_fraction: sym("x/2 + 1/3") => "\\frac{x}{2} + \\frac{1}{3}";
    sym_rational_coefficient: sym("3x^2/4") => "\\frac{3 x^{2}}{4}";
    sym_negative_fraction: sym("-1/(x + 1)") => "-\\frac{1}{x + 1}";
    sym_sqrt: sym("sqrt(2)/2") => "\\frac{\\sqrt{2}}{2}";
    sym_cbrt: sym("x^(1/3)") => "\\sqrt[3]{x}";
    sym_power: val("expand((x + 1)^2)") => "x^{2} + 2 x + 1";
    sym_power_of_sum: sym("(x + 1)^3") => "\\left(x + 1\\right)^{3}";
    sym_exp: sym("e^(-x)") => "e^{-x}";
    sym_trig_power: sym("sin(x)^2") => "\\sin^{2}\\left(x\\right)";
    sym_functions: sym("ln(x) + atan(x)") => "\\arctan\\left(x\\right) + \\ln\\left(x\\right)";
    sym_abs: sym("abs(x - 1)") => "\\left|x - 1\\right|";
    sym_pi: sym("pi/4") => "\\frac{\\pi}{4}";
    sym_greek: sym("θ^2") => "\\theta^{2}";
    sym_integral_result: val("integrate(x e^x, x)") => "e^{x} \\left(x - 1\\right)";
    sym_product_of_numbers: sym("2 sqrt(3)") => "2 \\sqrt{3}";
    sym_complex: sym("2 + 3i") => "2 + 3i";
    ast_fraction: ast("(x + 1)/(x - 1)") => "\\frac{x + 1}{x - 1}";
    ast_root: ast("sqrt(x^2 + 1)") => "\\sqrt{x^{2} + 1}";
    ast_power_paren: ast("(a + b)^2") => "\\left(a + b\\right)^{2}";
    ast_function: ast("sin(2x) + ln(x)") => "\\sin\\left(2 x\\right) + \\ln\\left(x\\right)";
    ast_integral_call: ast("integrate(x e^x, x)") => "\\int x e^{x} \\, dx";
    ast_definite: ast("integrate(x^2, x, 0, 1)") => "\\int_{0}^{1} x^{2} \\, dx";
    ast_integral_syntax: ast("∫(0, 1) x^2 dx") => "\\int_{0}^{1} x^{2} \\, dx";
    ast_sum: ast("sum(k^2, k, 1, n)") => "\\sum_{k = 1}^{n} k^{2}";
    ast_diff: ast("diff(sin(x), x)") => "\\frac{d}{dx} \\sin\\left(x\\right)";
    ast_limit: ast("limit(sin(x)/x, x, 0)") => "\\lim_{x \\to 0} \\frac{\\sin\\left(x\\right)}{x}";
    ast_matrix: ast("[[1, 2], [3, 4]]") => "\\begin{pmatrix} 1 & 2 \\\\ 3 & 4 \\end{pmatrix}";
    ast_list: ast("[1, 2, 3]") => "\\left[1, 2, 3\\right]";
    ast_compare: ast("x <= 2") => "x \\leq 2";
    ast_negation: ast("-(x + 1)") => "-\\left(x + 1\\right)";
    ast_abs_bars: ast("|x|") => "\\left|x\\right|";
    ast_factorial: ast("n!") => "n!";
}

#[test]
fn statement_latex() {
    let s = parse_statement("f(x) := x^2 + 1").unwrap();
    assert_eq!(s.to_latex(), "f\\left(x\\right) := x^{2} + 1");
}

#[test]
fn term_latex() {
    let x = Sym::var("x");
    let i = Term::integral(&(&x * x.exp()), "x");
    assert_eq!(i.to_latex(), "\\int e^{x} x \\, dx");
    let m = Term::Matrix(vec![
        vec![Sym::int(1), Sym::rat(1, 2)],
        vec![Sym::zero(), Sym::int(-1)],
    ]);
    assert_eq!(
        m.to_latex(),
        "\\begin{pmatrix} 1 & \\frac{1}{2} \\\\ 0 & -1 \\end{pmatrix}"
    );
    let s = Term::solutions("x", &[Sym::int(2), Sym::int(3)]);
    assert_eq!(s.to_latex(), "x = 2 \\quad\\text{or}\\quad x = 3");
    let d = Term::derivative(&(&x + Sym::one()).powi(2), "x");
    assert_eq!(d.to_latex(), "\\frac{d}{dx} \\left(x + 1\\right)^{2}");
    let c = Term::Combo(vec![
        (false, Term::Expr(&x * x.exp())),
        (true, Term::integral(&x.exp(), "x")),
    ]);
    assert_eq!(c.to_latex(), "e^{x} x - \\int e^{x} \\, dx");
    let sub = Term::integral(&Sym::var("_u").apply(super::expr::Func::Cos), "_u");
    assert_eq!(sub.to_latex(), "\\int \\cos\\left(u\\right) \\, du");
}

#[test]
fn log_with_base() {
    // log(x, b) is the logarithm of x in base b.
    assert_eq!(ast("log(8, 2)"), "\\log_{2}\\left(8\\right)");
}
