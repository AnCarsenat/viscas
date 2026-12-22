//! Step-by-step derivation view (spec §2.1.2), shared by the Console
//! ("Steps ▸" under a CAS result) and the Inspector's Derivation panel.
//!
//! Each step is a row: number, rule chip, `before → after` typeset with
//! the console's math-lite markup, and the side condition in a muted
//! line. Every step copies as plain text or LaTeX; the footer copies the
//! whole derivation. The row model ([`rows`]) is pure and unit-tested.

use gtk::prelude::*;
use viscas_engine::{Derivation, StepEntry};

use crate::editors::console::render;

/// One row of the view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    Step {
        /// 1-based step number.
        number: usize,
        /// Rule with a capital first letter (`"Product rule"`).
        rule: String,
        /// Pango markup of the two sides.
        before: String,
        after: String,
        /// Side condition / detail, plain text.
        note: Option<String>,
        /// The step as plain text and as LaTeX (copy).
        plain: String,
        latex: String,
    },
    /// `… N more steps`.
    Elided(String),
}

/// The rows of a derivation, numbered (elided steps count toward the
/// numbering so the last step keeps its true number).
pub fn rows(d: &Derivation) -> Vec<Row> {
    let mut out = Vec::with_capacity(d.entries.len());
    let mut n = 0;
    for e in &d.entries {
        match e {
            StepEntry::Step(s) => {
                n += 1;
                out.push(Row::Step {
                    number: n,
                    rule: s.title(),
                    before: render::math_markup(&s.before.to_text()),
                    after: render::math_markup(&s.after.to_text()),
                    note: s.note.as_ref().map(|t| viscas_engine::public_names(t)),
                    plain: s.to_plain(),
                    latex: s.to_latex(),
                });
            }
            StepEntry::Elided(k) => {
                n += k;
                out.push(Row::Elided(
                    viscas_engine::elided_text(*k).trim().to_string(),
                ));
            }
        }
    }
    out
}

/// Label of the disclosure: `Steps ▸` while collapsed (the derivation
/// is not built yet), `3 steps ▾` once shown.
pub fn disclosure_label(d: Option<&Derivation>, expanded: bool) -> String {
    let arrow = if expanded { "▾" } else { "▸" };
    let Some(d) = d else {
        return format!("Steps {arrow}");
    };
    let n: usize = d
        .entries
        .iter()
        .map(|e| match e {
            StepEntry::Step(_) => 1,
            StepEntry::Elided(k) => *k,
        })
        .sum();
    let s = if n == 1 { "step" } else { "steps" };
    format!("{n} {s} {arrow}")
}

/// Which derivation a "toggle steps" key acts on: the hovered entry's
/// when it has one, else the newest. `entries` are `(entry id, steps)`
/// oldest first.
pub fn toggle_target<T: Copy>(entries: &[(u64, Option<T>)], hovered: Option<u64>) -> Option<T> {
    if let Some(h) = hovered
        && let Some((_, Some(s))) = entries.iter().find(|(id, _)| *id == h)
    {
        return Some(*s);
    }
    entries.iter().rev().find_map(|(_, s)| *s)
}

fn copy_button(label: &str, tooltip: &str, text: String) -> gtk::Button {
    let b = gtk::Button::builder()
        .label(label)
        .tooltip_text(tooltip)
        .valign(gtk::Align::Center)
        .css_classes(["steps-copy"])
        .build();
    b.connect_clicked(move |b| b.clipboard().set_text(&text));
    b
}

fn markup_label(markup: &str, classes: &[&str]) -> gtk::Label {
    gtk::Label::builder()
        .use_markup(true)
        .label(markup)
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .selectable(true)
        .focusable(false)
        .css_classes(classes.to_vec())
        .build()
}

/// The derivation as a vertical list of step rows with copy actions.
pub fn view(d: &Derivation) -> gtk::Box {
    let root = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .css_classes(["steps"])
        .build();
    for row in rows(d) {
        match row {
            Row::Step {
                number,
                rule,
                before,
                after,
                note,
                plain,
                latex,
            } => {
                let step = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .spacing(1)
                    .css_classes(["steps-row"])
                    .build();
                let head = gtk::Box::builder().spacing(6).build();
                head.append(
                    &gtk::Label::builder()
                        .label(format!("{number}."))
                        .valign(gtk::Align::Center)
                        .css_classes(["steps-number"])
                        .build(),
                );
                head.append(
                    &gtk::Label::builder()
                        .label(&rule)
                        .valign(gtk::Align::Center)
                        .css_classes(["steps-rule"])
                        .build(),
                );
                let spacer = gtk::Box::builder().hexpand(true).build();
                head.append(&spacer);
                let actions = gtk::Box::builder()
                    .spacing(2)
                    .css_classes(["steps-actions"])
                    .build();
                actions.append(&copy_button("Copy", "Copy this step as text", plain));
                actions.append(&copy_button("TeX", "Copy this step as LaTeX", latex));
                head.append(&actions);
                step.append(&head);
                let math = gtk::Box::builder().spacing(6).margin_start(18).build();
                let b = markup_label(&before, &["steps-math"]);
                b.set_hexpand(false);
                math.append(&b);
                math.append(
                    &gtk::Label::builder()
                        .label("→")
                        .valign(gtk::Align::Start)
                        .css_classes(["steps-arrow"])
                        .build(),
                );
                let a = markup_label(&after, &["steps-math", "after"]);
                a.set_hexpand(true);
                math.append(&a);
                step.append(&math);
                if let Some(n) = note {
                    let l = markup_label(&render::escape(&n), &["steps-note"]);
                    l.set_margin_start(18);
                    step.append(&l);
                }
                root.append(&step);
            }
            Row::Elided(text) => {
                root.append(
                    &gtk::Label::builder()
                        .label(text)
                        .xalign(0.0)
                        .margin_start(18)
                        .css_classes(["steps-note", "steps-elided"])
                        .build(),
                );
            }
        }
    }
    let footer = gtk::Box::builder()
        .spacing(4)
        .margin_start(18)
        .css_classes(["steps-footer"])
        .build();
    footer.append(&copy_button(
        "Copy all",
        "Copy every step as text",
        d.to_plain(),
    ));
    footer.append(&copy_button(
        "Copy all as LaTeX",
        "Copy every step as a LaTeX align* block",
        d.to_latex(),
    ));
    root.append(&footer);
    root
}

#[cfg(test)]
mod tests {
    use super::*;
    use viscas_engine::{Step, StepTerm};

    fn step(rule: &str, before: &str, after: &str) -> Step {
        Step::new(
            rule,
            StepTerm::Text(before.into()),
            StepTerm::Text(after.into()),
        )
    }

    #[test]
    fn rows_number_steps_and_escape_markup() {
        let mut s = step("product rule", "a<b", "x^2");
        s.note = Some("u = x".into());
        let d = Derivation::build(vec![s, step("chain rule", "x^2", "2x")], None, 40);
        let r = rows(&d);
        assert_eq!(r.len(), 2);
        let Row::Step {
            number,
            rule,
            before,
            after,
            note,
            plain,
            latex,
        } = &r[0]
        else {
            panic!("{r:?}")
        };
        assert_eq!((*number, rule.as_str()), (1, "Product rule"));
        assert!(before.contains("&lt;"), "{before}");
        assert!(after.contains("<sup>"), "{after}");
        assert_eq!(note.as_deref(), Some("u = x"));
        assert_eq!(plain, "Product rule: a<b → x^2  [u = x]");
        assert!(latex.contains("\\text{(Product rule)}"), "{latex}");
    }

    #[test]
    fn rows_of_a_truncated_derivation() {
        let steps: Vec<Step> = (0..50)
            .map(|i| step(&format!("r{i}"), &i.to_string(), &(i + 1).to_string()))
            .collect();
        let d = Derivation::build(steps, None, 6);
        let r = rows(&d);
        assert_eq!(r.len(), 6);
        assert_eq!(r[4], Row::Elided("… 45 more steps".into()));
        let Row::Step { number, .. } = &r[5] else {
            panic!()
        };
        assert_eq!(*number, 50);
        assert_eq!(disclosure_label(Some(&d), true), "50 steps ▾");
        assert_eq!(disclosure_label(None, false), "Steps ▸");
    }

    #[test]
    fn grouped_normalizations_show_as_one_simplify_row() {
        let d = Derivation::build(
            vec![
                step("integration by parts", "∫ x e^x dx", "x e^x − ∫ e^x dx"),
                step("expand", "a", "b"),
                step("factor", "b", "c"),
            ],
            None,
            40,
        );
        let titles: Vec<String> = rows(&d)
            .into_iter()
            .filter_map(|r| match r {
                Row::Step { rule, .. } => Some(rule),
                Row::Elided(_) => None,
            })
            .collect();
        assert_eq!(titles, ["Integration by parts", "Simplify"]);
    }

    #[test]
    fn toggle_prefers_the_hovered_entry() {
        let entries = [(1, Some(10)), (2, None), (3, Some(30)), (4, None)];
        assert_eq!(toggle_target(&entries, None), Some(30));
        assert_eq!(toggle_target(&entries, Some(1)), Some(10));
        // Hovering an entry without steps: the newest with steps.
        assert_eq!(toggle_target(&entries, Some(2)), Some(30));
        assert_eq!(toggle_target::<u64>(&[(1, None)], None), None);
    }
}
