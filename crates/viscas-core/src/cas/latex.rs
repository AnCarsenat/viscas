//! LaTeX output for symbolic expressions ([`Sym::to_latex`]) and step
//! terms: `\frac{x^{2}}{2}`, `\sqrt{2}`, `e^{-x}`, `\sin^{2}\left(x\right)`,
//! `\left|x\right|`, `\begin{pmatrix}…\end{pmatrix}`.
//!
//! The layout follows the text printer (same term order, same split into
//! numerator and denominator), with fractions instead of `/`.

use num_traits::Signed;

use super::expr::{Const, Func, Node, Sym};
use super::limit::Dir;
use super::print::{
    ADD, ATOM, MUL, display_terms, is_negative_display, is_root, negate_display, prec,
};
use super::steps::Term;
use crate::number::Number;
use crate::syntax::CmpOp;

impl Sym {
    /// LaTeX source for the expression.
    pub fn to_latex(&self) -> String {
        let mut out = String::new();
        expr(self, &mut out);
        out
    }
}

/// Greek letters written out (`theta`) or as Unicode (`θ`).
const GREEK: &[(&str, char)] = &[
    ("alpha", 'α'),
    ("beta", 'β'),
    ("gamma", 'γ'),
    ("delta", 'δ'),
    ("epsilon", 'ε'),
    ("zeta", 'ζ'),
    ("eta", 'η'),
    ("theta", 'θ'),
    ("iota", 'ι'),
    ("kappa", 'κ'),
    ("lambda", 'λ'),
    ("mu", 'μ'),
    ("nu", 'ν'),
    ("xi", 'ξ'),
    ("pi", 'π'),
    ("rho", 'ρ'),
    ("sigma", 'σ'),
    ("tau", 'τ'),
    ("phi", 'φ'),
    ("chi", 'χ'),
    ("psi", 'ψ'),
    ("omega", 'ω'),
    ("Gamma", 'Γ'),
    ("Delta", 'Δ'),
    ("Theta", 'Θ'),
    ("Lambda", 'Λ'),
    ("Sigma", 'Σ'),
    ("Phi", 'Φ'),
    ("Psi", 'Ψ'),
    ("Omega", 'Ω'),
];

/// A name as LaTeX: `x`, `\theta`, `x_{1}`, `\mathrm{speed}`, `\infty`.
pub(crate) fn ident(name: &str) -> String {
    let name = name.trim_start_matches('_');
    if name == "∞" {
        return "\\infty".into();
    }
    if let Some((base, sub)) = name.split_once('_')
        && !base.is_empty()
        && !sub.is_empty()
    {
        return format!("{}_{{{}}}", ident(base), ident(sub));
    }
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        if let Some((g, _)) = GREEK.iter().find(|(_, u)| *u == c) {
            return format!("\\{g}");
        }
        return c.to_string();
    }
    if let Some((g, _)) = GREEK.iter().find(|(g, _)| *g == name) {
        return format!("\\{g}");
    }
    // Letters followed by digits: `x1` → `x_{1}`.
    let digits = name.trim_start_matches(|c: char| !c.is_ascii_digit());
    let letters = &name[..name.len() - digits.len()];
    if letters.chars().count() == 1
        && !digits.is_empty()
        && digits.chars().all(|c| c.is_ascii_digit())
    {
        return format!("{letters}_{{{digits}}}");
    }
    format!("\\mathrm{{{name}}}")
}

/// The LaTeX command for a function name, if it has one.
pub(crate) fn func_command(name: &str) -> Option<&'static str> {
    Some(match name {
        "sin" => "\\sin",
        "cos" => "\\cos",
        "tan" => "\\tan",
        "cot" => "\\cot",
        "sec" => "\\sec",
        "csc" => "\\csc",
        "asin" | "arcsin" => "\\arcsin",
        "acos" | "arccos" => "\\arccos",
        "atan" | "arctan" => "\\arctan",
        "sinh" => "\\sinh",
        "cosh" => "\\cosh",
        "tanh" => "\\tanh",
        "coth" => "\\coth",
        "asinh" | "arsinh" => "\\operatorname{arsinh}",
        "acosh" | "arcosh" => "\\operatorname{arcosh}",
        "atanh" | "artanh" => "\\operatorname{artanh}",
        "ln" => "\\ln",
        "log" => "\\log",
        "exp" => "\\exp",
        "sign" | "sgn" => "\\operatorname{sgn}",
        "gamma" => "\\Gamma",
        "zeta" => "\\zeta",
        "det" => "\\det",
        "gcd" => "\\gcd",
        "max" => "\\max",
        "min" => "\\min",
        _ => return None,
    })
}

fn num(n: &Number, out: &mut String) {
    if !n.is_real() {
        let (re, im) = (n.re(), n.im());
        if !re.is_zero() {
            num(&re, out);
            out.push_str(if im.is_negative() { " - " } else { " + " });
            let a = im.abs();
            if !a.is_exact_one() {
                num(&a, out);
            }
        } else {
            if im.is_negative() {
                out.push('-');
            }
            let a = im.abs();
            if !a.is_exact_one() {
                num(&a, out);
            }
        }
        out.push('i');
        return;
    }
    if n.is_exact() {
        if let Some(r) = n.to_rational()
            && !r.is_integer()
        {
            if r.is_negative() {
                out.push('-');
            }
            out.push_str(&format!("\\frac{{{}}}{{{}}}", r.numer().abs(), r.denom()));
            return;
        }
        out.push_str(&n.to_string());
    } else {
        out.push_str(&n.to_decimal_string(12));
    }
}

fn paren(inner: &str, out: &mut String) {
    out.push_str("\\left(");
    out.push_str(inner);
    out.push_str("\\right)");
}

fn wrapped(s: &Sym, min: u8, out: &mut String) {
    if prec(s) < min {
        paren(&s.to_latex(), out);
    } else {
        expr(s, out);
    }
}

fn expr(s: &Sym, out: &mut String) {
    match s.node() {
        Node::Num(n) => num(n, out),
        Node::Const(Const::Pi) => out.push_str("\\pi"),
        Node::Const(Const::E) => out.push('e'),
        Node::Var(v) => out.push_str(&ident(v)),
        Node::Undefined => out.push_str("\\text{undefined}"),
        Node::Add(ts) => add(ts, out),
        Node::Mul(_) => mul(s, out),
        Node::Pow(b, e) => pow(b, e, out),
        Node::Fn(f, a) => func(*f, a, None, out),
        Node::Rel(items, ops) => {
            for (k, it) in items.iter().enumerate() {
                if k > 0 {
                    out.push_str(rel_op(ops[k - 1]));
                }
                expr(it, out);
            }
        }
    }
}

pub(crate) fn rel_op(op: CmpOp) -> &'static str {
    match op {
        CmpOp::Eq => " = ",
        CmpOp::Ne => " \\neq ",
        CmpOp::Lt => " < ",
        CmpOp::Le => " \\leq ",
        CmpOp::Gt => " > ",
        CmpOp::Ge => " \\geq ",
    }
}

fn func(f: Func, a: &Sym, power: Option<&Sym>, out: &mut String) {
    let arg = a.to_latex();
    match f {
        Func::Abs => {
            out.push_str("\\left|");
            out.push_str(&arg);
            out.push_str("\\right|");
        }
        Func::Floor => {
            out.push_str("\\left\\lfloor ");
            out.push_str(&arg);
            out.push_str("\\right\\rfloor");
        }
        Func::Ceil => {
            out.push_str("\\left\\lceil ");
            out.push_str(&arg);
            out.push_str("\\right\\rceil");
        }
        _ => {
            out.push_str(func_command(f.name()).unwrap_or("\\operatorname{?}"));
            if let Some(p) = power {
                out.push_str("^{");
                expr(p, out);
                out.push('}');
            }
            paren(&arg, out);
        }
    }
}

fn add(ts: &[Sym], out: &mut String) {
    for (k, t) in display_terms(ts).iter().enumerate() {
        if let Some(n) = t.as_num()
            && !n.is_real()
        {
            if k > 0 {
                out.push_str(" + ");
            }
            num(n, out);
            continue;
        }
        let neg = is_negative_display(t);
        match (k, neg) {
            (0, false) => wrapped(t, ADD + 1, out),
            (0, true) => {
                out.push('-');
                wrapped(&negate_display(t), MUL, out);
            }
            (_, false) => {
                out.push_str(" + ");
                wrapped(t, ADD + 1, out);
            }
            (_, true) => {
                out.push_str(" - ");
                wrapped(&negate_display(t), MUL, out);
            }
        }
    }
}

fn mul(s: &Sym, out: &mut String) {
    if is_negative_display(s) {
        out.push('-');
        let pos = negate_display(s);
        if matches!(pos.node(), Node::Add(_)) {
            paren(&pos.to_latex(), out);
        } else {
            expr(&pos, out);
        }
        return;
    }
    let mut num_c = Number::one();
    let mut den_c = Number::one();
    let mut other_c: Option<Number> = None;
    let mut numer: Vec<Sym> = Vec::new();
    let mut denom: Vec<Sym> = Vec::new();
    for f in s.factors() {
        if let Some(n) = f.as_num() {
            match n.to_rational() {
                Some(r) if n.is_real() && n.is_exact() => {
                    num_c = Number::Integer(r.numer().clone());
                    den_c = Number::Integer(r.denom().clone());
                }
                _ => other_c = Some(n.clone()),
            }
            continue;
        }
        let (b, e) = f.base_exp();
        if let Some(en) = e.as_num()
            && en.is_real()
            && en.is_negative()
        {
            denom.push(Sym::pow(b, Sym::num(-en)));
            continue;
        }
        if e.is_negative_term() && !e.is_num() {
            denom.push(Sym::pow(b, -&e));
            continue;
        }
        numer.push(f);
    }
    numer.sort_by_key(|f| match f.node() {
        Node::Pow(b, e) if b.is_num() && e.is_num() => 0,
        Node::Const(_) => 1,
        _ => 2,
    });
    let top = product(&num_c, other_c.as_ref(), &numer);
    if denom.is_empty() && den_c.is_exact_one() {
        out.push_str(&top);
        return;
    }
    let bottom = product(&den_c, None, &denom);
    out.push_str(&format!("\\frac{{{top}}}{{{bottom}}}"));
}

/// `c f1 f2 …`; `\cdot` only between two numbers.
fn product(c: &Number, other: Option<&Number>, fs: &[Sym]) -> String {
    let mut out = String::new();
    if !c.is_exact_one() || (fs.is_empty() && other.is_none()) {
        num(c, &mut out);
    }
    if let Some(o) = other {
        if !out.is_empty() {
            out.push_str(" \\cdot ");
        }
        if o.is_real() {
            num(o, &mut out);
        } else {
            let mut t = String::new();
            num(o, &mut t);
            paren(&t, &mut out);
        }
    }
    for f in fs {
        let mut piece = String::new();
        wrapped(f, MUL + 1, &mut piece);
        if !out.is_empty() {
            let digit_after_digit = piece.starts_with(|c: char| c.is_ascii_digit())
                && out.ends_with(|c: char| c.is_ascii_digit() || c == '}');
            out.push_str(if digit_after_digit { " \\cdot " } else { " " });
        }
        out.push_str(&piece);
    }
    out
}

fn pow(b: &Sym, e: &Sym, out: &mut String) {
    if let Some(n) = e.as_num()
        && n.is_real()
        && n.is_negative()
    {
        let inv = Sym::pow(b.clone(), Sym::num(-n));
        out.push_str(&format!("\\frac{{1}}{{{}}}", inv.to_latex()));
        return;
    }
    if let Some(k) = is_root(e) {
        if k == 2 {
            out.push_str(&format!("\\sqrt{{{}}}", b.to_latex()));
        } else {
            out.push_str(&format!("\\sqrt[{k}]{{{}}}", b.to_latex()));
        }
        return;
    }
    // sin²(x) style for positive integer powers of named functions.
    if let Node::Fn(f, a) = b.node()
        && e.as_i64().is_some_and(|k| k > 0)
        && !matches!(f, Func::Abs | Func::Floor | Func::Ceil)
    {
        func(*f, a, Some(e), out);
        return;
    }
    let base_needs = match b.node() {
        Node::Num(n) => !(n.is_real() && n.is_integer() && !n.is_negative()),
        Node::Pow(..) | Node::Fn(..) => true,
        _ => prec(b) < ATOM,
    };
    if base_needs {
        paren(&b.to_latex(), out);
    } else {
        expr(b, out);
    }
    out.push_str("^{");
    expr(e, out);
    out.push('}');
}

fn wrap_operand(f: &Sym) -> String {
    if matches!(f.node(), Node::Add(_) | Node::Rel(..)) {
        let mut s = String::new();
        paren(&f.to_latex(), &mut s);
        s
    } else {
        f.to_latex()
    }
}

/// `a & b \\ c & d`.
fn matrix_body(rows: &[Vec<Sym>]) -> String {
    rows.iter()
        .map(|r| r.iter().map(Sym::to_latex).collect::<Vec<_>>().join(" & "))
        .collect::<Vec<_>>()
        .join(" \\\\ ")
}

/// LaTeX for a step term.
pub(crate) fn term_latex(t: &Term) -> String {
    match t {
        Term::Expr(s) => s.to_latex(),
        Term::Derivative { f, var, order } => {
            let v = ident(var);
            if *order == 1 {
                format!("\\frac{{d}}{{d{v}}} {}", wrap_operand(f))
            } else {
                format!(
                    "\\frac{{d^{{{order}}}}}{{d{v}^{{{order}}}}} {}",
                    wrap_operand(f)
                )
            }
        }
        Term::Integral { f, var, bounds } => {
            let b = bounds
                .as_ref()
                .map(|(lo, hi)| format!("_{{{}}}^{{{}}}", lo.to_latex(), hi.to_latex()))
                .unwrap_or_default();
            format!("\\int{b} {} \\, d{}", wrap_operand(f), ident(var))
        }
        Term::Limit { f, var, to, dir } => {
            let side = match dir {
                Dir::Both => "",
                Dir::Plus => "^{+}",
                Dir::Minus => "^{-}",
            };
            format!(
                "\\lim_{{{} \\to {}{side}}} {}",
                ident(var),
                to.to_latex(),
                wrap_operand(f)
            )
        }
        Term::Sum { f, var, lo, hi } => format!(
            "\\sum_{{{} = {}}}^{{{}}} {}",
            ident(var),
            lo.to_latex(),
            hi.to_latex(),
            wrap_operand(f)
        ),
        Term::Scaled(k, t) => {
            let ks = if matches!(k.node(), Node::Add(_)) {
                let mut p = String::new();
                paren(&k.to_latex(), &mut p);
                p
            } else {
                k.to_latex()
            };
            format!("{ks} {}", term_latex(t))
        }
        Term::Combo(ts) => {
            let mut out = String::new();
            for (k, (neg, t)) in ts.iter().enumerate() {
                let mut s = term_latex(t);
                if *neg
                    && matches!(t, Term::Expr(e) if matches!(e.node(), Node::Add(_)) || e.is_negative_term())
                {
                    let mut p = String::new();
                    paren(&s, &mut p);
                    s = p;
                }
                match (k, neg) {
                    (0, false) => {}
                    (0, true) => out.push('-'),
                    (_, false) => out.push_str(" + "),
                    (_, true) => out.push_str(" - "),
                }
                out.push_str(&s);
            }
            out
        }
        Term::Matrix(rows) => {
            format!("\\begin{{pmatrix}} {} \\end{{pmatrix}}", matrix_body(rows))
        }
        Term::Solutions { var, values } => {
            if values.is_empty() {
                return "\\text{no solution}".into();
            }
            let v = ident(var);
            values
                .iter()
                .map(|s| {
                    if s.is_rel() {
                        s.to_latex()
                    } else {
                        format!("{v} = {}", s.to_latex())
                    }
                })
                .collect::<Vec<_>>()
                .join(" \\quad\\text{or}\\quad ")
        }
        Term::Text(s) => format!("\\text{{{}}}", super::steps::note_latex(s)),
        Term::Augmented { rows, split } => {
            let n = rows.first().map_or(0, Vec::len);
            let spec: String = (0..n)
                .map(|j| if j == *split { "|c" } else { "c" })
                .collect();
            format!(
                "\\left(\\begin{{array}}{{{spec}}} {} \\end{{array}}\\right)",
                matrix_body(rows)
            )
        }
        Term::Determinant(rows) => {
            format!("\\begin{{vmatrix}} {} \\end{{vmatrix}}", matrix_body(rows))
        }
        Term::Equations(items) => {
            if items.len() == 1 {
                return items[0].to_latex();
            }
            format!(
                "\\begin{{cases}} {} \\end{{cases}}",
                items
                    .iter()
                    .map(Sym::to_latex)
                    .collect::<Vec<_>>()
                    .join(" \\\\ ")
            )
        }
        Term::Intervals(items) => {
            if items.is_empty() {
                return "\\text{no solution}".into();
            }
            items
                .iter()
                .map(Sym::to_latex)
                .collect::<Vec<_>>()
                .join(" \\quad\\text{or}\\quad ")
        }
    }
}
