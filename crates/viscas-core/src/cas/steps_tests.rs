//! Step traces of representative CAS operations, and the clean-up done by
//! [`Derivation::build`].

use super::expr::Sym;
use super::steps::{Derivation, Entry, Step, Term};
use crate::eval::{Session, Value};

/// The derivation of `src` and the text of its value.
fn derive(src: &str) -> (Derivation, Value) {
    let (v, steps) = Session::new().eval_with_steps(src).unwrap();
    let result = v.as_sym().map(Term::Expr);
    (Derivation::build(steps, result, 40), v)
}

/// The rules of `src`'s derivation contain `want` in this order (other
/// rules may come between).
fn assert_rules(src: &str, want: &[&str]) -> Derivation {
    let (d, _) = derive(src);
    let rules = d.rules();
    let mut it = rules.iter();
    for w in want {
        assert!(
            it.any(|r| r == w),
            "{src}: expected {w:?} (in order {want:?}), got {rules:?}\n{}",
            d.to_plain()
        );
    }
    d
}

fn last(d: &Derivation) -> &Step {
    d.steps().last().expect("a step")
}

fn assert_ends_at_value(src: &str) -> Derivation {
    let (d, v) = derive(src);
    assert_eq!(last(&d).after.to_text(), v.to_string(), "{}", d.to_plain());
    d
}

#[test]
fn diff_product_rule() {
    let d = assert_rules("diff(x sin(x), x)", &["derivative of sin", "product rule"]);
    assert!(matches!(
        d.steps().next().unwrap().before,
        Term::Derivative { .. }
    ));
    assert_ends_at_value("diff(x sin(x), x)");
}

#[test]
fn diff_chain_rule() {
    let d = assert_rules("diff(sin(x^2), x)", &["power rule", "chain rule"]);
    assert_eq!(
        last(&d).note.as_deref(),
        Some("u = x^2: (f(u))′ = f′(u)·u′")
    );
    assert_ends_at_value("diff(sin(x^2), x)");
}

#[test]
fn diff_skips_leaf_rules() {
    let (d, _) = derive("diff(x^2 + 3x, x)");
    assert!(
        !d.rules().iter().any(|r| r.starts_with("d/dx")),
        "{:?}",
        d.rules()
    );
}

#[test]
fn integrate_by_parts() {
    let d = assert_rules(
        "integrate(x e^x, x)",
        &["integration by parts", "table of integrals", "simplify"],
    );
    let first = d.steps().next().unwrap();
    assert_eq!(first.before.to_text(), "∫ e^x·x dx");
    assert_eq!(first.after.to_text(), "e^x·x - ∫ e^x dx");
    assert!(first.note.as_deref().unwrap().contains("u = x"));
    assert_ends_at_value("integrate(x e^x, x)");
    assert_ends_at_value("integrate(x sin(x), x)");
}

#[test]
fn integrate_partial_fractions() {
    assert_rules(
        "integrate(1/(x^2 - 1), x)",
        &["partial fractions", "integrate term by term"],
    );
    assert_ends_at_value("integrate(1/(x^2 - 1), x)");
}

#[test]
fn integrate_substitution() {
    let d = assert_rules(
        "integrate(2x cos(x^2), x)",
        &["substitution", "table of integrals", "back-substitute"],
    );
    let sub = d.steps().find(|s| s.rule == "substitution").unwrap();
    assert_eq!(sub.after.to_text(), "∫ cos(u)/2 du");
    assert_ends_at_value("integrate(2x cos(x^2), x)");
}

#[test]
fn definite_integral() {
    assert_rules(
        "integrate(x e^x, x, 0, 1)",
        &["integration by parts", "fundamental theorem of calculus"],
    );
    assert_ends_at_value("integrate(x e^x, x, 0, 1)");
}

#[test]
fn solve_quadratic_by_factoring() {
    let d = assert_rules(
        "solve(x^2 - 5x + 6 = 0, x)",
        &["factor", "zero product rule"],
    );
    match &last(&d).after {
        Term::Solutions { var, values } => {
            assert_eq!(var, "x");
            let mut v: Vec<String> = values.iter().map(Sym::to_string).collect();
            v.sort();
            assert_eq!(v, ["2", "3"]);
        }
        t => panic!("{t:?}"),
    }
}

#[test]
fn solve_quadratic_formula() {
    let d = assert_rules("solve(x^2 - 2x - 1 = 0, x)", &["quadratic formula"]);
    let q = last(&d);
    assert!(q.note.as_deref().unwrap().contains("Δ = b² − 4ac = 8"));
    assert_eq!(q.after.to_text(), "x = 1 - √2 or x = √2 + 1");
}

#[test]
fn solve_names_the_unknown() {
    let d = assert_rules("solve(t^2 - 2t - 1 = 0, t)", &["quadratic formula"]);
    assert!(
        last(&d).after.to_text().starts_with("t = "),
        "{}",
        d.to_plain()
    );
}

#[test]
fn solve_drops_extraneous_roots() {
    let d = assert_rules(
        "solve(sqrt(x) = x - 2, x)",
        &[
            "raise both sides to a power",
            "zero product rule",
            "check solutions",
        ],
    );
    assert_eq!(last(&d).after.to_text(), "x = 4");
}

#[test]
fn limit_lhopital() {
    let d = assert_rules(
        "limit(sin(x)/x, x, 0)",
        &["L'Hôpital's rule", "direct substitution"],
    );
    assert!(matches!(
        d.steps().next().unwrap().before,
        Term::Limit { .. }
    ));
    assert!(last(&d).note.as_deref().unwrap().contains("continuous"));
    assert_eq!(last(&d).after.to_text(), "1");
}

#[test]
fn factor_step() {
    let d = assert_rules("factor(x^3 - x)", &["factor"]);
    assert_eq!(d.steps().count(), 1);
    assert_ends_at_value("factor(x^3 - x)");
}

#[test]
fn simplify_names_the_identity() {
    assert_rules("simplify(sin(x)^2 + cos(x)^2)", &["Pythagorean identity"]);
}

#[test]
fn matrix_inverse() {
    let d = assert_rules(
        "inv([[1, 2], [3, 4]])",
        &[
            "augment with the identity",
            "eliminate in column 1",
            "eliminate in column 2",
            "read off the inverse",
        ],
    );
    let col1 = d
        .steps()
        .find(|s| s.rule == "eliminate in column 1")
        .unwrap();
    assert_eq!(col1.note.as_deref(), Some("R2 ← R2 − 3·R1"));
    assert_eq!(last(&d).after.to_text(), "[[-2, 1], [3/2, -1/2]]");
    assert!(matches!(last(&d).after, Term::Matrix(_)));
}

#[test]
fn determinant() {
    let d = assert_rules(
        "det([[1, 2], [3, 4]])",
        &["triangular form", "product of the diagonal"],
    );
    assert_eq!(last(&d).after.to_text(), "-2");
}

#[test]
fn plain_arithmetic_has_no_steps() {
    assert!(derive("2 + 3").0.is_empty());
}

#[test]
fn nested_operations_are_silent() {
    // `integrate` checks its result by differentiation: no derivative
    // steps in the integral's derivation.
    let (d, _) = derive("integrate(x e^x, x)");
    assert!(
        !d.rules().iter().any(|r| r.contains("product rule")),
        "{:?}",
        d.rules()
    );
}

// ----- Derivation::build -------------------------------------------------------

fn st(rule: &str, before: &str, after: &str) -> Step {
    Step::new(rule, Term::Text(before.into()), Term::Text(after.into()))
}

#[test]
fn build_groups_normalizations() {
    let d = Derivation::build(
        vec![
            st("chain rule", "a", "b"),
            st("expand", "b", "c"),
            st("factor", "c", "d"),
            st("cancel common factors", "d", "e"),
            st("power rule", "e", "f"),
        ],
        None,
        40,
    );
    assert_eq!(d.rules(), ["chain rule", "simplify", "power rule"]);
    let s = d.steps().nth(1).unwrap();
    assert_eq!(
        (s.before.to_text(), s.after.to_text()),
        ("b".into(), "e".into())
    );
}

#[test]
fn build_keeps_a_single_normalization() {
    let d = Derivation::build(vec![st("factor", "x^2 - 1", "(x - 1)(x + 1)")], None, 40);
    assert_eq!(d.rules(), ["factor"]);
    assert_eq!(d.steps().next().unwrap().title(), "Factor");
}

#[test]
fn build_drops_noops_and_repeats() {
    let d = Derivation::build(
        vec![
            st("a", "x", "x"),
            st("b", "x", "y"),
            st("b", "x", "y"),
            st("c", "y", "z"),
        ],
        None,
        40,
    );
    assert_eq!(d.rules(), ["b", "c"]);
}

#[test]
fn build_ends_at_the_result() {
    let d = Derivation::build(
        vec![st("product rule", "a", "b")],
        Some(Term::Text("c".into())),
        40,
    );
    assert_eq!(d.rules(), ["product rule", "simplify"]);
    assert_eq!(d.steps().last().unwrap().after.to_text(), "c");
    // A trailing normalization is extended instead.
    let d = Derivation::build(
        vec![st("product rule", "a", "b"), st("simplify", "b", "c")],
        Some(Term::Text("d".into())),
        40,
    );
    assert_eq!(d.rules(), ["product rule", "simplify"]);
    assert_eq!(d.steps().last().unwrap().after.to_text(), "d");
}

#[test]
fn build_caps_long_traces() {
    let steps: Vec<Step> = (0..100)
        .map(|i| st(&format!("rule {i}"), &i.to_string(), &(i + 1).to_string()))
        .collect();
    let d = Derivation::build(steps, None, 10);
    assert_eq!(d.entries.len(), 10);
    assert_eq!(d.entries[8], Entry::Elided(91));
    assert_eq!(d.rules().last(), Some(&"rule 99"));
    assert!(d.to_plain().contains("… 91 more steps"));
}

#[test]
fn plain_and_latex_export() {
    let (d, _) = derive("integrate(x e^x, x)");
    let plain = d.to_plain();
    assert!(
        plain.starts_with("1. Integration by parts: ∫ e^x·x dx → e^x·x - ∫ e^x dx"),
        "{plain}"
    );
    let tex = d.to_latex();
    assert!(
        tex.starts_with("\\begin{align*}\n\\int e^{x} x \\, dx &\\longrightarrow"),
        "{tex}"
    );
    assert!(tex.contains("\\text{Integration by parts}"), "{tex}");
    assert!(tex.trim_end().ends_with("\\end{align*}"));
}
