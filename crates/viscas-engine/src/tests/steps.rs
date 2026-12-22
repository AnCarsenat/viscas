//! Step-by-step derivations of console results and node values.

use super::*;

#[test]
fn console_results_carry_their_derivation() {
    let mut e = engine();
    let out = e.console_eval("integrate(x e^x, x)");
    let item = &out.results[0];
    let id = item.steps.expect("a derivation");
    let d = e.console_steps(id).expect("kept");
    assert_eq!(d.rules()[0], "integration by parts");
    assert_eq!(
        d.steps().last().unwrap().after.to_text(),
        item.exact,
        "{}",
        d.to_plain()
    );
}

#[test]
fn solve_derivation_ends_at_the_solutions() {
    let mut e = engine();
    let out = e.console_eval("solve(x^2 - 5x + 6 = 0, x)");
    let d = e.console_steps(out.results[0].steps.unwrap()).unwrap();
    assert_eq!(d.rules(), ["factor", "zero product rule"]);
}

#[test]
fn definitions_have_derivations_too() {
    let mut e = engine();
    let out = e.console_eval("g := diff(x sin(x), x)");
    assert!(matches!(out.results[0].kind, ItemKind::Definition { .. }));
    assert!(out.results[0].steps.is_some());
}

#[test]
fn plain_values_have_none() {
    let mut e = engine();
    assert_eq!(e.console_eval("2 + 3").results[0].steps, None);
    assert_eq!(
        e.console_eval(":help")
            .results
            .first()
            .and_then(|i| i.steps),
        None
    );
}

#[test]
fn only_recent_derivations_are_kept() {
    let mut e = engine();
    let first = e.console_eval("factor(x^2 - 1)").results[0].steps.unwrap();
    for _ in 0..STEPS_KEPT {
        e.console_eval("factor(x^2 - 4)");
    }
    assert!(e.console_steps(first).is_none());
    let last = e.console_eval("factor(x^2 - 9)").results[0].steps.unwrap();
    assert!(e.console_steps(last).is_some());
}

#[test]
fn node_values_from_cas_calls() {
    let mut e = engine();
    let f = var(&mut e, "F", "integrate(x e^x, x)");
    let plain = var(&mut e, "a", "2");
    let d = e.node_steps(f).expect("derivation");
    assert_eq!(d.rules()[0], "integration by parts");
    assert_eq!(d.steps().last().unwrap().after.to_text(), "e^x·(x - 1)");
    assert!(e.node_steps(plain).is_none());
    // Cached until the value changes.
    e.scene_mut()
        .set_source(f, viscas_scene::SourceField::Main, "diff(x^2 sin(x), x)")
        .unwrap();
    e.update();
    let d = e.node_steps(f).unwrap();
    assert!(d.rules().contains(&"product rule"), "{:?}", d.rules());
}

#[test]
fn derivation_ids_are_unique_across_engines() {
    let mut a = engine();
    let mut b = engine();
    let ia = a.console_eval("factor(x^2 - 1)").results[0].steps.unwrap();
    let ib = b.console_eval("factor(x^2 - 1)").results[0].steps.unwrap();
    assert_ne!(ia, ib);
    assert!(a.console_steps(ib).is_none());
}

#[test]
fn derivations_are_kept_raw_until_asked() {
    let mut e = engine();
    let id = e.console_eval("integrate(x e^x, x)").results[0]
        .steps
        .unwrap();
    assert!(e.has_console_steps(id));
    // Building twice gives the same derivation.
    let first = e.console_steps(id).unwrap().clone();
    assert_eq!(e.console_steps(id).unwrap(), &first);
    assert!(!e.has_console_steps(id + 10_000));
}

#[test]
fn node_steps_skip_values_without_cas_calls() {
    let mut e = engine();
    let a = var(&mut e, "a", "2^10 + sqrt(16)");
    assert!(e.node_steps(a).is_none());
    let d = var(&mut e, "D", "diff(x^2 sin(x), x)");
    assert!(e.node_steps(d).is_some());
}
