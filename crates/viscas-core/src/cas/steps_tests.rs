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
    // The result is never attached to an earlier step: an explicit final
    // step is appended.
    let d = Derivation::build(
        vec![st("product rule", "a", "b"), st("simplify", "b", "c")],
        Some(Term::Text("d".into())),
        40,
    );
    assert_eq!(d.rules(), ["product rule", "simplify", "simplify"]);
    let last = d.steps().last().unwrap();
    assert_eq!(
        (last.before.to_text(), last.after.to_text()),
        ("c".into(), "d".into())
    );
    // No extra step when the last one already ends at the result.
    let d = Derivation::build(
        vec![st("factor", "a", "b")],
        Some(Term::Text("b".into())),
        40,
    );
    assert_eq!(d.rules(), ["factor"]);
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

// ----- review fixes: every step relates its two sides -------------------------

fn find<'a>(d: &'a Derivation, rule: &str) -> &'a Step {
    d.steps()
        .find(|s| s.rule == rule)
        .unwrap_or_else(|| panic!("no {rule:?} in\n{}", d.to_plain()))
}

#[test]
fn absolute_value_cases_are_one_true_step() {
    let d = assert_rules(
        "solve(abs(x - 1) = 2, x)",
        &["cases of the absolute values"],
    );
    let s = find(&d, "cases of the absolute values");
    assert_eq!(s.before.to_text(), "|x - 1| - 2 = 0");
    assert_eq!(s.after.to_text(), "x = -1 or x = 3");
    // The sign cases' own steps stay out of the trace.
    assert_eq!(d.steps().count(), 2, "{}", d.to_plain());
}

#[test]
fn biquadratic_substitutes_y() {
    let d = assert_rules(
        "solve(x^4 - 2x^2 - 1 = 0, x)",
        &["substitute", "quadratic formula", "back-substitute"],
    );
    let sub = find(&d, "substitute");
    assert_eq!(sub.after.to_text(), "y^2 - 2y - 1 = 0");
    assert_eq!(sub.note.as_deref(), Some("y = x^2"));
    assert!(
        find(&d, "quadratic formula")
            .after
            .to_text()
            .starts_with("y = ")
    );
    assert!(
        find(&d, "back-substitute")
            .after
            .to_text()
            .starts_with("x = ")
    );
}

#[test]
fn cubic_formulas_relate_the_equation_to_its_solutions() {
    let d = assert_rules(
        "solve(t^3 - 3t + 1 = 0, t)",
        &["trigonometric form of the cubic"],
    );
    let s = find(&d, "trigonometric form of the cubic");
    assert_eq!(s.before.to_text(), "t^3 - 3t + 1 = 0");
    assert!(matches!(&s.after, Term::Solutions { var, values } if var == "t" && values.len() == 3));
    let d = assert_rules("solve(x^3 + x + 1 = 0, x)", &["Cardano's formula"]);
    assert_eq!(
        find(&d, "Cardano's formula").before.to_text(),
        "x^3 + x + 1 = 0"
    );
}

#[test]
fn sign_chart_gives_an_interval_set() {
    let d = assert_rules("solve(x^2 > 4, x)", &["sign chart"]);
    let s = find(&d, "sign chart");
    assert!(matches!(s.after, Term::Intervals(_)));
    assert_eq!(s.after.to_text(), "x < -2 or x > 2");
}

#[test]
fn linear_systems_show_the_augmented_matrix() {
    let d = assert_rules(
        "solve([x + y = 3, x - y = 1], [x, y])",
        &["Gaussian elimination"],
    );
    let s = find(&d, "Gaussian elimination");
    assert_eq!(s.before.to_text(), "[1 1 | 3; 1 -1 | 1]");
    assert_eq!(s.after.to_text(), "[1 0 | 2; 0 1 | 1]");
    assert!(s.before.to_latex().contains("\\begin{array}{cc|c}"));
}

#[test]
fn resultant_shows_the_system() {
    let d = assert_rules(
        "solve([x^2 + y^2 = 5, x y = 2], [x, y])",
        &["resultant", "factor", "substitute"],
    );
    let s = find(&d, "resultant");
    assert!(matches!(&s.before, Term::Equations(v) if v.len() == 2));
    assert_eq!(s.after.to_text(), "y^4 - 5y^2 + 4 = 0");
    // The back-solve names its own unknown.
    assert!(d.steps().any(|s| s.after.to_text().starts_with("y = ")));
}

#[test]
fn characteristic_polynomial_shows_the_determinant() {
    let d = assert_rules(
        "charpoly([[1, 2], [3, 4]], t)",
        &["characteristic polynomial"],
    );
    let s = find(&d, "characteristic polynomial");
    assert!(matches!(s.before, Term::Determinant(_)));
    assert!(s.before.to_latex().starts_with("\\begin{vmatrix}"));
    let d = assert_rules(
        "eigenvalues([[2, 1], [1, 2]])",
        &["characteristic polynomial"],
    );
    let text = d.to_plain();
    assert!(
        text.contains("λ^2 - 4λ + 3") && !text.contains('_'),
        "{text}"
    );
}

#[test]
fn row_swaps_are_counted() {
    let d = assert_rules("det([[0, 1], [1, 0]])", &["triangular form"]);
    let note = find(&d, "triangular form").note.clone().unwrap();
    assert!(note.contains("1 row swap:"), "{note}");
    let d = assert_rules("det([[1, 2], [3, 4]])", &["triangular form"]);
    let note = find(&d, "triangular form").note.clone().unwrap();
    assert!(note.contains("0 row swaps"), "{note}");
}

#[test]
fn public_names_rewrites_whole_internal_names_only() {
    use super::steps::public_names;
    assert_eq!(public_names("∫ cos(_u) d_u"), "∫ cos(u) d_u");
    assert_eq!(public_names("4_λ + _λ^2"), "4λ + λ^2");
    assert_eq!(public_names("v_up + x_u + _uv"), "v_up + x_u + _uv");
    assert_eq!(public_names("_t = e^x"), "t = e^x");
    // Integration variables are shown publicly by the term itself.
    let t = Term::integral(&Sym::var("_u"), "_u");
    assert_eq!(t.to_text(), "∫ u du");
}

#[test]
fn grouping_only_merges_chained_normalizations() {
    let d = Derivation::build(
        vec![st("expand", "a", "b"), st("factor", "c", "d")],
        None,
        40,
    );
    assert_eq!(d.rules(), ["expand", "factor"]);
}

#[test]
fn trace_state_survives_a_panic() {
    use super::steps::{enabled, record, trace};
    let (_, outer) = trace(|| {
        record("outer", || (Term::Text("a".into()), Term::Text("b".into())));
        let r = std::panic::catch_unwind(|| {
            trace(|| {
                record("inner", || (Term::Text("c".into()), Term::Text("d".into())));
                panic!("boom");
            })
        });
        assert!(r.is_err());
        // Still recording into the outer trace.
        assert!(enabled());
        record("after", || (Term::Text("e".into()), Term::Text("f".into())));
    });
    let rules: Vec<&str> = outer.iter().map(|s| s.rule.as_str()).collect();
    assert_eq!(
        rules,
        ["outer", "after"],
        "the panicked trace's steps are dropped"
    );
    assert!(!enabled());
}

#[test]
fn latex_text_and_notes_are_escaped() {
    let t = Term::Text("50% of a_b & {c} ~ #1".into());
    assert_eq!(
        t.to_latex(),
        "\\text{50\\% of a\\_b \\& \\{c\\} \\textasciitilde{} \\#1}"
    );
    let mut s = Step::new(
        "quadratic formula",
        Term::Text("p".into()),
        Term::Text("q".into()),
    );
    s.note = Some("Δ = b² − 4ac; (xⁿ)′ = n·xⁿ⁻¹, √Δ".into());
    let tex = s.to_latex();
    assert!(tex.contains("$\\Delta$ = b$^{2}$ - 4ac"), "{tex}");
    assert!(
        tex.contains("x$^{n}$)$'$ = n$\\cdot$x$^{n}$$^{-}$$^{1}$"),
        "{tex}"
    );
    assert!(tex.contains("$\\surd$$\\Delta$"), "{tex}");
}
