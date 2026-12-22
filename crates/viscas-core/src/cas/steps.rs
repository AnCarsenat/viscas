//! Step-by-step traces (spec §2.1.2).
//!
//! CAS operations call [`record`] with a rule name and the expression
//! before/after the rewrite. Recording is off by default and costs one
//! thread-local check; [`trace`] turns it on for the duration of a
//! closure and returns the steps.
//!
//! Algorithms that search (try a strategy, give up, try the next) wrap
//! each attempt in [`attempt`], so the steps of abandoned branches are
//! dropped; internal work that is not part of the derivation (checking a
//! result by differentiation, trying simplification candidates) runs in
//! [`quiet`].
//!
//! A raw trace becomes a readable [`Derivation`] with
//! [`Derivation::build`]: no-op and repeated steps are dropped, runs of
//! trivial normalizations are grouped into one "Simplify" step, the last
//! step is made to end at the final result, and long traces are capped
//! with an "… N more steps" marker.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::fmt;

use super::expr::Sym;
use super::limit::Dir;

/// One side of a step: an expression, or a pending operation on one
/// (`∫ f dx`, `d/dx f`, `lim f`), a signed combination of those
/// (`x·e^x − ∫ e^x dx`), a matrix or a solution set.
#[derive(Clone, Debug, PartialEq)]
pub enum Term {
    Expr(Sym),
    /// `d^order/dvar^order f`.
    Derivative {
        f: Sym,
        var: String,
        order: u32,
    },
    /// `∫ f dvar`, or `∫_lo^hi f dvar`.
    Integral {
        f: Sym,
        var: String,
        bounds: Option<(Sym, Sym)>,
    },
    /// `lim_{var → to} f` (`to` may be the `∞` symbol).
    Limit {
        f: Sym,
        var: String,
        to: Sym,
        dir: Dir,
    },
    /// `∑_{var = lo}^{hi} f`.
    Sum {
        f: Sym,
        var: String,
        lo: Sym,
        hi: Sym,
    },
    /// `k·t` (`3·∫ x² dx`).
    Scaled(Sym, Box<Term>),
    /// `t0 ± t1 ± …`; `true` marks a subtracted term.
    Combo(Vec<(bool, Term)>),
    Matrix(Vec<Vec<Sym>>),
    /// `[A | B]`: the first `split` columns, a bar, the rest.
    Augmented {
        rows: Vec<Vec<Sym>>,
        split: usize,
    },
    /// `det(M)`, shown with vertical bars.
    Determinant(Vec<Vec<Sym>>),
    /// A system or list of equations / conditions (`eq1, eq2`).
    Equations(Vec<Sym>),
    /// A union of intervals given as relations (`x < 1 or 2 ≤ x ≤ 3`);
    /// empty: no solution.
    Intervals(Vec<Sym>),
    /// `var = v1 or var = v2 …` (no values: no solution). A value that is
    /// a relation (`x > 2`) is shown as is.
    Solutions {
        var: String,
        values: Vec<Sym>,
    },
    /// Free text (`u = x^2`, `Δ = 1`).
    Text(String),
}

impl From<Sym> for Term {
    fn from(s: Sym) -> Term {
        Term::Expr(s)
    }
}

impl From<&Sym> for Term {
    fn from(s: &Sym) -> Term {
        Term::Expr(s.clone())
    }
}

impl From<Vec<Vec<Sym>>> for Term {
    fn from(m: Vec<Vec<Sym>>) -> Term {
        Term::Matrix(m)
    }
}

impl Term {
    pub fn integral(f: &Sym, var: &str) -> Term {
        Term::Integral {
            f: f.clone(),
            var: var.to_string(),
            bounds: None,
        }
    }

    pub fn derivative(f: &Sym, var: &str) -> Term {
        Term::Derivative {
            f: f.clone(),
            var: var.to_string(),
            order: 1,
        }
    }

    pub fn solutions(var: &str, values: &[Sym]) -> Term {
        Term::Solutions {
            var: var.to_string(),
            values: values.to_vec(),
        }
    }

    /// Plain text (`∫ x·e^x dx`), with internal names (`_u`) shown
    /// without their underscore.
    pub fn to_text(&self) -> String {
        public_names(&self.to_string())
    }

    /// LaTeX source.
    pub fn to_latex(&self) -> String {
        public_names(&super::latex::term_latex(self))
    }
}

/// Internal symbol names of the CAS (substitution variable, eigenvalue
/// unknown, …), shown without their underscore.
const INTERNAL_NAMES: &[&str] = &["_u", "_t", "_n", "_λ", "_probe"];

/// Shows internal names (`_u`) as `u`. Only whole name tokens are
/// rewritten: a user name such as `v_up` is left alone.
pub fn public_names(s: &str) -> String {
    if !s.contains('_') {
        return s.to_string();
    }
    let is_name_char = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    let mut prev: Option<char> = None;
    'outer: while let Some(c) = rest.chars().next() {
        // A digit before the name is a coefficient (`4_λ` is `4·_λ`).
        if c == '_' && !prev.is_some_and(|p| p.is_alphabetic() || p == '_') {
            for name in INTERNAL_NAMES {
                if let Some(after) = rest.strip_prefix(name)
                    && !after.chars().next().is_some_and(is_name_char)
                {
                    out.push_str(&name[1..]);
                    prev = name.chars().last();
                    rest = after;
                    continue 'outer;
                }
            }
        }
        out.push(c);
        prev = Some(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

fn wrap_text(f: &Sym) -> String {
    use super::expr::Node;
    if matches!(f.node(), Node::Add(_) | Node::Rel(..)) {
        format!("({f})")
    } else {
        f.to_string()
    }
}

impl fmt::Display for Term {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Term::Expr(s) => write!(f, "{s}"),
            Term::Derivative { f: e, var, order } => {
                let var = &public_names(var);
                if *order == 1 {
                    write!(f, "d/d{var} {}", wrap_text(e))
                } else {
                    write!(f, "d^{order}/d{var}^{order} {}", wrap_text(e))
                }
            }
            Term::Integral {
                f: e,
                var,
                bounds: None,
            } => write!(f, "∫ {} d{}", wrap_text(e), public_names(var)),
            Term::Integral {
                f: e,
                var,
                bounds: Some((lo, hi)),
            } => write!(f, "∫({lo}, {hi}) {} d{}", wrap_text(e), public_names(var)),
            Term::Limit { f: e, var, to, dir } => {
                let side = match dir {
                    Dir::Both => "",
                    Dir::Plus => "⁺",
                    Dir::Minus => "⁻",
                };
                write!(f, "lim[{var} → {to}{side}] {}", wrap_text(e))
            }
            Term::Sum { f: e, var, lo, hi } => {
                write!(f, "∑({var} = {lo}, {hi}) {}", wrap_text(e))
            }
            Term::Scaled(k, t) => {
                let ks = k.to_string();
                if ks.contains(' ') {
                    write!(f, "({ks})·{t}")
                } else {
                    write!(f, "{ks}·{t}")
                }
            }
            Term::Combo(ts) => {
                for (k, (neg, t)) in ts.iter().enumerate() {
                    let s = t.to_string();
                    let s = if *neg
                        && matches!(t, Term::Expr(e) if matches!(e.node(), super::expr::Node::Add(_)) || e.is_negative_term())
                    {
                        format!("({s})")
                    } else {
                        s
                    };
                    match (k, neg) {
                        (0, false) => write!(f, "{s}")?,
                        (0, true) => write!(f, "-{s}")?,
                        (_, false) => write!(f, " + {s}")?,
                        (_, true) => write!(f, " - {s}")?,
                    }
                }
                Ok(())
            }
            Term::Matrix(rows) => {
                f.write_str("[")?;
                for (i, r) in rows.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    f.write_str("[")?;
                    for (j, v) in r.iter().enumerate() {
                        if j > 0 {
                            f.write_str(", ")?;
                        }
                        write!(f, "{v}")?;
                    }
                    f.write_str("]")?;
                }
                f.write_str("]")
            }
            Term::Augmented { rows, split } => {
                f.write_str("[")?;
                for (i, r) in rows.iter().enumerate() {
                    if i > 0 {
                        f.write_str("; ")?;
                    }
                    for (j, v) in r.iter().enumerate() {
                        if j == *split {
                            f.write_str(" |")?;
                        }
                        if j > 0 {
                            f.write_str(" ")?;
                        }
                        write!(f, "{v}")?;
                    }
                }
                f.write_str("]")
            }
            Term::Determinant(rows) => write!(f, "det({})", Term::Matrix(rows.clone())),
            Term::Equations(items) => {
                for (k, e) in items.iter().enumerate() {
                    if k > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{e}")?;
                }
                Ok(())
            }
            Term::Intervals(items) => {
                if items.is_empty() {
                    return f.write_str("no solution");
                }
                for (k, e) in items.iter().enumerate() {
                    if k > 0 {
                        f.write_str(" or ")?;
                    }
                    write!(f, "{e}")?;
                }
                Ok(())
            }
            Term::Solutions { var, values } => {
                if values.is_empty() {
                    return f.write_str("no solution");
                }
                for (k, v) in values.iter().enumerate() {
                    if k > 0 {
                        f.write_str(" or ")?;
                    }
                    if v.is_rel() {
                        write!(f, "{v}")?;
                    } else {
                        write!(f, "{var} = {v}")?;
                    }
                }
                Ok(())
            }
            Term::Text(t) => f.write_str(t),
        }
    }
}

/// One rewrite step.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    /// Rule name, lowercase (`"power rule"`, `"quadratic formula"`); see
    /// [`Step::title`] for display.
    pub rule: String,
    pub before: Term,
    pub after: Term,
    /// Side condition or detail (`u = x, dv = e^x dx`, `x ≠ 1`).
    pub note: Option<String>,
}

impl Step {
    pub fn new(rule: &str, before: impl Into<Term>, after: impl Into<Term>) -> Step {
        Step {
            rule: rule.to_string(),
            before: before.into(),
            after: after.into(),
            note: None,
        }
    }

    /// The rule with a capital first letter (`"Product rule"`).
    pub fn title(&self) -> String {
        let mut c = self.rule.chars();
        match c.next() {
            Some(first) => first.to_uppercase().chain(c).collect(),
            None => String::new(),
        }
    }

    /// `Rule: before → after (note)` as plain text.
    pub fn to_plain(&self) -> String {
        let mut s = format!(
            "{}: {} → {}",
            self.title(),
            self.before.to_text(),
            self.after.to_text()
        );
        if let Some(n) = &self.note {
            s.push_str(&format!("  [{}]", public_names(n)));
        }
        s
    }

    /// `before \;\rightarrow\; after` with the rule as a `\text{}` tag.
    pub fn to_latex(&self) -> String {
        let mut s = format!(
            "{} \\;\\longrightarrow\\; {} \\quad \\text{{({})}}",
            self.before.to_latex(),
            self.after.to_latex(),
            latex_text(&self.title())
        );
        if let Some(n) = &self.note {
            s.push_str(&format!(
                " \\quad \\text{{{}}}",
                note_latex(&public_names(n))
            ));
        }
        s
    }
}

/// Escapes text for `\text{…}`.
pub(crate) fn latex_text(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\textbackslash{}"),
            '{' | '}' | '_' | '&' | '%' | '$' | '#' => {
                out.push('\\');
                out.push(c);
            }
            '^' => out.push_str("\\^{}"),
            '~' => out.push_str("\\textasciitilde{}"),
            _ => out.push(c),
        }
    }
    out
}

/// A note for `\text{…}`: escaped, with the math symbols the plain-text
/// notes use (`Δ`, `′`, `ⁿ⁻¹`, `√`, `⇔`…) as inline math.
pub(crate) fn note_latex(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        let math = match c {
            'Δ' => "\\Delta",
            'λ' => "\\lambda",
            'π' => "\\pi",
            'θ' => "\\theta",
            '′' => "'",
            '√' => "\\surd",
            '∫' => "\\int",
            '∑' => "\\sum",
            '⇔' => "\\Leftrightarrow",
            '→' => "\\to",
            '←' => "\\leftarrow",
            '↔' => "\\leftrightarrow",
            '≠' => "\\neq",
            '≤' => "\\leq",
            '≥' => "\\geq",
            '±' => "\\pm",
            '·' => "\\cdot",
            '∞' => "\\infty",
            '⁻' => "^{-}",
            '¹' => "^{1}",
            '²' => "^{2}",
            '³' => "^{3}",
            'ⁿ' => "^{n}",
            'ᵘ' => "^{u}",
            'ᵍ' => "^{g}",
            '⁺' => "^{+}",
            _ => {
                if c == '−' {
                    out.push('-');
                } else {
                    out.push_str(&latex_text(c.encode_utf8(&mut [0; 4])));
                }
                continue;
            }
        };
        out.push('$');
        out.push_str(math);
        out.push('$');
    }
    out
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {} → {}", self.rule, self.before, self.after)
    }
}

/// Maximum number of steps kept per raw trace.
const MAX_STEPS: usize = 500;

thread_local! {
    static TRACE: RefCell<Option<Vec<Step>>> = const { RefCell::new(None) };
    static QUIET: Cell<u32> = const { Cell::new(0) };
    /// Depth of nested CAS operations ([`op`]).
    static NEST: Cell<u32> = const { Cell::new(0) };
}

/// Runs the body of a public CAS operation. Only the outermost operation
/// records: an operation used inside another one (a `factor` inside
/// `solve`, a check by differentiation inside `integrate`) is silent, and
/// the outer operation records the steps worth showing itself.
pub fn op<T>(f: impl FnOnce() -> T) -> T {
    if !enabled() {
        return f();
    }
    if NEST.with(Cell::get) > 0 {
        return quiet(f);
    }
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            NEST.with(|n| n.set(n.get() - 1));
        }
    }
    NEST.with(|n| n.set(n.get() + 1));
    let _g = Guard;
    f()
}

/// Appends steps (from [`capture`]) to the current trace.
pub fn extend(steps: Vec<Step>) {
    if !enabled() {
        return;
    }
    for s in steps {
        push(s);
    }
}

/// Is a trace being recorded?
pub fn enabled() -> bool {
    QUIET.with(Cell::get) == 0 && TRACE.with(|t| t.borrow().is_some())
}

/// The trace is at [`MAX_STEPS`] (further steps are dropped).
fn full() -> bool {
    TRACE.with(|t| t.borrow().as_ref().is_some_and(|v| v.len() >= MAX_STEPS))
}

fn push(step: Step) {
    if step.before == step.after {
        return;
    }
    TRACE.with(|t| {
        if let Some(v) = t.borrow_mut().as_mut()
            && v.len() < MAX_STEPS
        {
            v.push(step);
        }
    });
}

/// Records a step if tracing is on. `make` is only called when recording.
pub fn record<A: Into<Term>, B: Into<Term>>(rule: &str, make: impl FnOnce() -> (A, B)) {
    if !enabled() || full() {
        return;
    }
    let (before, after) = make();
    push(Step::new(rule, before, after));
}

/// [`record`] with a note (side condition or detail).
pub fn record_note<A: Into<Term>, B: Into<Term>>(
    rule: &str,
    make: impl FnOnce() -> (A, B, String),
) {
    if !enabled() || full() {
        return;
    }
    let (before, after, note) = make();
    let mut s = Step::new(rule, before, after);
    s.note = (!note.is_empty()).then_some(note);
    push(s);
}

/// Runs `f` without recording (internal checks, candidate searches).
pub fn quiet<T>(f: impl FnOnce() -> T) -> T {
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            QUIET.with(|q| q.set(q.get() - 1));
        }
    }
    QUIET.with(|q| q.set(q.get() + 1));
    let _g = Guard;
    f()
}

/// Runs one attempt of a search: when it fails (`None`), the steps it
/// recorded are dropped.
pub fn attempt<T>(f: impl FnOnce() -> Option<T>) -> Option<T> {
    if !enabled() {
        return f();
    }
    let mark = TRACE.with(|t| t.borrow().as_ref().map_or(0, Vec::len));
    let r = f();
    if r.is_none() {
        TRACE.with(|t| {
            if let Some(v) = t.borrow_mut().as_mut() {
                v.truncate(mark);
            }
        });
    }
    r
}

/// The current length of the trace (for [`rewind`]).
pub fn mark() -> usize {
    TRACE.with(|t| t.borrow().as_ref().map_or(0, Vec::len))
}

/// Drops the steps recorded since `mark` (an abandoned attempt).
pub fn rewind(mark: usize) {
    TRACE.with(|t| {
        if let Some(v) = t.borrow_mut().as_mut() {
            v.truncate(mark);
        }
    });
}

/// [`attempt`] for any result: the steps `f` recorded are dropped unless
/// `keep(&result)`.
pub fn attempt_if<T>(f: impl FnOnce() -> T, keep: impl FnOnce(&T) -> bool) -> T {
    if !enabled() {
        return f();
    }
    let mark = TRACE.with(|t| t.borrow().as_ref().map_or(0, Vec::len));
    let r = f();
    if !keep(&r) {
        TRACE.with(|t| {
            if let Some(v) = t.borrow_mut().as_mut() {
                v.truncate(mark);
            }
        });
    }
    r
}

/// Runs `f` recording into a separate list that is returned rather than
/// added to the current trace (empty when tracing is off).
/// Restores the outer trace state when a [`capture`] or [`trace`] ends,
/// also when `f` panics (the inner steps are then discarded, never
/// reattached to the outer trace).
struct Restore {
    outer: Option<Option<Vec<Step>>>,
    quiet: Option<u32>,
    nest: Option<u32>,
}

impl Restore {
    /// Takes the inner steps and puts the outer state back; `merge`
    /// appends the inner steps to the outer trace.
    fn finish(mut self, merge: bool) -> Vec<Step> {
        let outer = self.outer.take().expect("restored once");
        let steps = TRACE.with(|t| {
            let mut b = t.borrow_mut();
            let steps = b.take().unwrap_or_default();
            *b = outer;
            if merge && let Some(o) = b.as_mut() {
                o.extend(steps.iter().cloned());
            }
            steps
        });
        self.restore_counters();
        steps
    }

    fn restore_counters(&mut self) {
        if let Some(q) = self.quiet.take() {
            QUIET.with(|c| c.set(q));
        }
        if let Some(n) = self.nest.take() {
            NEST.with(|c| c.set(n));
        }
    }
}

impl Drop for Restore {
    fn drop(&mut self) {
        if let Some(outer) = self.outer.take() {
            // Unwinding: drop the inner steps.
            let _ = TRACE.try_with(|t| {
                if let Ok(mut b) = t.try_borrow_mut() {
                    *b = outer;
                }
            });
        }
        self.restore_counters();
    }
}

/// Runs `f` recording into a separate list that is returned rather than
/// added to the current trace (empty when tracing is off).
pub fn capture<T>(f: impl FnOnce() -> T) -> (T, Vec<Step>) {
    if !enabled() {
        return (f(), Vec::new());
    }
    let guard = Restore {
        outer: Some(TRACE.with(|t| t.borrow_mut().replace(Vec::new()))),
        quiet: None,
        nest: None,
    };
    let r = f();
    (r, guard.finish(false))
}

/// Runs `f` with tracing on; returns its result and the recorded steps.
/// Nested traces are merged into the outer one.
pub fn trace<T>(f: impl FnOnce() -> T) -> (T, Vec<Step>) {
    let guard = Restore {
        outer: Some(TRACE.with(|t| t.borrow_mut().replace(Vec::new()))),
        quiet: Some(QUIET.with(|q| q.replace(0))),
        nest: Some(NEST.with(|n| n.replace(0))),
    };
    let r = f();
    (r, guard.finish(true))
}

/// Rules that are routine normalizations: a run of them is shown as one
/// "Simplify" step.
const NORMALIZATIONS: &[&str] = &[
    "simplify",
    "expand",
    "factor",
    "cancel common factors",
    "collect powers",
    "combine over a common denominator",
    "together",
];

fn is_normalization(rule: &str) -> bool {
    NORMALIZATIONS.contains(&rule)
}

/// One row of a [`Derivation`].
#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    Step(Step),
    /// `… N more steps` (left out by the length cap).
    Elided(usize),
}

/// A readable derivation built from a raw trace.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Derivation {
    pub entries: Vec<Entry>,
}

/// Default cap on the number of rows of a [`Derivation`].
pub const DEFAULT_CAP: usize = 40;

impl Derivation {
    /// Cleans up a raw trace: drops no-op steps (same text before and
    /// after) and repeats, groups runs of two or more normalization steps
    /// into one "simplify" step, makes the derivation end at `result`
    /// (appending a "simplify" step when the last step does not), and
    /// keeps at most `cap` rows (the first `cap − 2`, an
    /// [`Entry::Elided`] marker, and the last step).
    pub fn build(steps: Vec<Step>, result: Option<Term>, cap: usize) -> Derivation {
        // No-ops and repeats (keys computed once).
        let mut seen: HashSet<(String, String, String)> = HashSet::new();
        let mut clean: Vec<(Step, String, String)> = Vec::with_capacity(steps.len());
        for s in steps {
            let (b, a) = (s.before.to_text(), s.after.to_text());
            if b == a || !seen.insert((s.rule.clone(), b.clone(), a.clone())) {
                continue;
            }
            clean.push((s, b, a));
        }
        // Group runs of normalizations that chain (each starts where the
        // previous one ended): their net effect is one rewrite.
        let mut grouped: Vec<Step> = Vec::with_capacity(clean.len());
        let mut i = 0;
        while i < clean.len() {
            let mut j = i;
            if is_normalization(&clean[i].0.rule) {
                while j + 1 < clean.len()
                    && is_normalization(&clean[j + 1].0.rule)
                    && clean[j + 1].1 == clean[j].2
                {
                    j += 1;
                }
            }
            if j == i {
                grouped.push(clean[i].0.clone());
            } else if clean[i].1 != clean[j].2 {
                grouped.push(Step::new(
                    "simplify",
                    clean[i].0.before.clone(),
                    clean[j].0.after.clone(),
                ));
            }
            i = j + 1;
        }
        // End at the result with an explicit final step.
        if let (Some(r), Some(last)) = (result, grouped.last())
            && last.after.to_text() != r.to_text()
        {
            let from = last.after.clone();
            grouped.push(Step::new("simplify", from, r));
        }
        let cap = cap.max(3);
        let mut entries: Vec<Entry> = Vec::with_capacity(grouped.len().min(cap));
        if grouped.len() > cap {
            let n = grouped.len();
            let keep = cap - 2;
            let last = grouped.pop().expect("non-empty");
            entries.extend(grouped.into_iter().take(keep).map(Entry::Step));
            entries.push(Entry::Elided(n - keep - 1));
            entries.push(Entry::Step(last));
        } else {
            entries.extend(grouped.into_iter().map(Entry::Step));
        }
        Derivation { entries }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The steps (without the elision marker).
    pub fn steps(&self) -> impl Iterator<Item = &Step> {
        self.entries.iter().filter_map(|e| match e {
            Entry::Step(s) => Some(s),
            Entry::Elided(_) => None,
        })
    }

    /// The rule names in order (lowercase).
    pub fn rules(&self) -> Vec<&str> {
        self.steps().map(|s| s.rule.as_str()).collect()
    }

    /// One numbered line per step.
    pub fn to_plain(&self) -> String {
        let mut out = String::new();
        let mut n = 0;
        for e in &self.entries {
            match e {
                Entry::Step(s) => {
                    n += 1;
                    out.push_str(&format!("{n}. {}\n", s.to_plain()));
                }
                Entry::Elided(k) => out.push_str(&elided_text(*k)),
            }
        }
        out
    }

    /// An `align*` environment, one step per line.
    pub fn to_latex(&self) -> String {
        let mut out = String::from("\\begin{align*}\n");
        let rows: Vec<String> = self
            .entries
            .iter()
            .map(|e| match e {
                Entry::Step(s) => {
                    let mut r = format!(
                        "{} &\\longrightarrow {} && \\text{{{}}}",
                        s.before.to_latex(),
                        s.after.to_latex(),
                        latex_text(&s.title())
                    );
                    if let Some(n) = &s.note {
                        r.push_str(&format!("\\ ({})", note_latex(&public_names(n))));
                    }
                    r
                }
                Entry::Elided(k) => format!(
                    "&\\vdots && \\text{{{}}}",
                    latex_text(elided_text(*k).trim())
                ),
            })
            .collect();
        out.push_str(&rows.join(" \\\\\n"));
        out.push_str("\n\\end{align*}\n");
        out
    }
}

/// `… 1 more step` / `… N more steps`.
pub fn elided_text(n: usize) -> String {
    if n == 1 {
        "… 1 more step\n".to_string()
    } else {
        format!("… {n} more steps\n")
    }
}
