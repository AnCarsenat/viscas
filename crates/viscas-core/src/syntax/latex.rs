//! LaTeX output for the syntax tree ([`Expr::to_latex`],
//! [`Stmt::to_latex`]): what the user typed, typeset. CAS calls are shown
//! as the operation they denote (`integrate(f, x)` → `\int f \, dx`,
//! `diff(f, x)` → `\frac{d}{dx} f`, `limit(f, x, a)` → `\lim_{x \to a} f`).

use super::ast::*;
use crate::cas::latex::{func_command, ident};

/// Binding strength, loosest first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Prec {
    Rel,
    Add,
    Mul,
    Unary,
    Pow,
    Atom,
}

fn prec(e: &Expr) -> Prec {
    match &*e.kind {
        ExprKind::Compare { .. } | ExprKind::And(_) | ExprKind::Or(_) => Prec::Rel,
        ExprKind::Add(_) => Prec::Add,
        ExprKind::Mul(fs) => {
            if fs.iter().any(|f| f.op == MulOp::Div) {
                // Typeset as a fraction: an atom.
                Prec::Atom
            } else {
                Prec::Mul
            }
        }
        ExprKind::Binary { op: BinOp::Pow, .. } => Prec::Pow,
        ExprKind::Binary { .. } => Prec::Mul,
        ExprKind::Unary { .. } => Prec::Unary,
        ExprKind::Number { text, .. } if text.starts_with('-') => Prec::Unary,
        ExprKind::Derivative { .. } | ExprKind::Integral { .. } | ExprKind::BigOp { .. } => {
            Prec::Mul
        }
        _ => Prec::Atom,
    }
}

fn paren(s: &str) -> String {
    format!("\\left({s}\\right)")
}

fn wrap(e: &Expr, min: Prec) -> String {
    let s = e.to_latex();
    if prec(e) < min { paren(&s) } else { s }
}

impl Expr {
    /// LaTeX source for the expression.
    pub fn to_latex(&self) -> String {
        latex(self)
    }
}

impl Stmt {
    /// LaTeX for an expression, equation or definition (`f(x) := x^{2}`);
    /// other statements give their canonical text in `\text{}`.
    pub fn to_latex(&self) -> String {
        match &self.kind {
            StmtKind::Expr { expr, .. } => expr.to_latex(),
            StmtKind::Equation { lhs, rhs, .. } => {
                format!("{} = {}", lhs.to_latex(), rhs.to_latex())
            }
            StmtKind::Definition {
                lhs, rhs, with_eq, ..
            } => format!(
                "{} {} {}",
                lhs.to_latex(),
                if *with_eq { "=" } else { ":=" },
                rhs.to_latex()
            ),
            StmtKind::Regression { lhs, rhs, .. } => {
                format!("{} \\sim {}", lhs.to_latex(), rhs.to_latex())
            }
            _ => format!("\\text{{{}}}", text_escape(&self.to_string())),
        }
    }
}

fn text_escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '{' | '}' | '_' | '&' | '%' | '$' | '#' => {
                out.push('\\');
                out.push(c);
            }
            '\\' => out.push_str("\\textbackslash{}"),
            '^' => out.push_str("\\^{}"),
            _ => out.push(c),
        }
    }
    out
}

fn number(text: &str, imaginary: bool) -> String {
    let mut s = text.replace('_', "");
    if let Some((m, e)) = s.split_once(['e', 'E'])
        && !m.is_empty()
        && e.trim_start_matches(['+', '-'])
            .chars()
            .all(|c| c.is_ascii_digit())
        && !e.is_empty()
    {
        s = format!("{m} \\times 10^{{{}}}", e.trim_start_matches('+'));
    }
    if imaginary {
        if s == "1" {
            return "i".into();
        }
        s.push('i');
    }
    s
}

fn name_of(e: &Expr) -> Option<&str> {
    match &*e.kind {
        ExprKind::Ident(n) => Some(n),
        _ => None,
    }
}

/// `matrix` if `items` is a non-empty list of equal-length lists.
fn matrix(items: &[Expr]) -> Option<String> {
    let rows: Vec<&Vec<Expr>> = items
        .iter()
        .map(|r| match &*r.kind {
            ExprKind::List(v) => Some(v),
            _ => None,
        })
        .collect::<Option<_>>()?;
    let n = rows.first()?.len();
    if n == 0 || rows.iter().any(|r| r.len() != n) {
        return None;
    }
    let body: Vec<String> = rows
        .iter()
        .map(|r| r.iter().map(Expr::to_latex).collect::<Vec<_>>().join(" & "))
        .collect();
    Some(format!(
        "\\begin{{pmatrix}} {} \\end{{pmatrix}}",
        body.join(" \\\\ ")
    ))
}

fn join(items: &[Expr]) -> String {
    items
        .iter()
        .map(Expr::to_latex)
        .collect::<Vec<_>>()
        .join(", ")
}

fn cmp(op: CmpOp) -> &'static str {
    match op {
        CmpOp::Eq => " = ",
        CmpOp::Ne => " \\neq ",
        CmpOp::Lt => " < ",
        CmpOp::Le => " \\leq ",
        CmpOp::Gt => " > ",
        CmpOp::Ge => " \\geq ",
    }
}

/// CAS calls typeset as the operation.
fn cas_call(name: &str, args: &[Expr]) -> Option<String> {
    let var = |i: usize| args.get(i).and_then(name_of).map(ident);
    match (name, args.len()) {
        ("integrate" | "int", 2) => Some(format!(
            "\\int {} \\, d{}",
            wrap(&args[0], Prec::Mul),
            var(1)?
        )),
        ("integrate" | "int", 4) => Some(format!(
            "\\int_{{{}}}^{{{}}} {} \\, d{}",
            args[2].to_latex(),
            args[3].to_latex(),
            wrap(&args[0], Prec::Mul),
            var(1)?
        )),
        ("diff" | "derivative", 2) => Some(format!(
            "\\frac{{d}}{{d{}}} {}",
            var(1)?,
            wrap(&args[0], Prec::Mul)
        )),
        ("diff" | "derivative", 3) => {
            let n = args[2].to_latex();
            Some(format!(
                "\\frac{{d^{{{n}}}}}{{d{}^{{{n}}}}} {}",
                var(1)?,
                wrap(&args[0], Prec::Mul)
            ))
        }
        ("limit" | "lim", 3) => Some(format!(
            "\\lim_{{{} \\to {}}} {}",
            var(1)?,
            args[2].to_latex(),
            wrap(&args[0], Prec::Mul)
        )),
        ("sum" | "summation", 4) => Some(format!(
            "\\sum_{{{} = {}}}^{{{}}} {}",
            var(1)?,
            args[2].to_latex(),
            args[3].to_latex(),
            wrap(&args[0], Prec::Mul)
        )),
        ("product", 4) => Some(format!(
            "\\prod_{{{} = {}}}^{{{}}} {}",
            var(1)?,
            args[2].to_latex(),
            args[3].to_latex(),
            wrap(&args[0], Prec::Mul)
        )),
        _ => None,
    }
}

fn call(callee: &Expr, args: &[Expr]) -> String {
    let Some(name) = name_of(callee) else {
        return format!("{}{}", wrap(callee, Prec::Atom), paren(&join(args)));
    };
    if let Some(s) = cas_call(name, args) {
        return s;
    }
    match (name, args) {
        ("sqrt", [a]) => return format!("\\sqrt{{{}}}", a.to_latex()),
        ("cbrt", [a]) => return format!("\\sqrt[3]{{{}}}", a.to_latex()),
        ("root", [a, n]) => return format!("\\sqrt[{}]{{{}}}", n.to_latex(), a.to_latex()),
        ("abs", [a]) => return format!("\\left|{}\\right|", a.to_latex()),
        ("floor", [a]) => return format!("\\left\\lfloor {}\\right\\rfloor", a.to_latex()),
        ("ceil", [a]) => return format!("\\left\\lceil {}\\right\\rceil", a.to_latex()),
        ("exp", [a]) => return format!("e^{{{}}}", a.to_latex()),
        ("log", [b, a]) => return format!("\\log_{{{}}}{}", b.to_latex(), paren(&a.to_latex())),
        ("binomial" | "nCr", [n, k]) => {
            return format!("\\binom{{{}}}{{{}}}", n.to_latex(), k.to_latex());
        }
        _ => {}
    }
    let f = match func_command(name) {
        Some(c) => c.to_string(),
        None => ident(name),
    };
    format!("{f}{}", paren(&join(args)))
}

fn mul(fs: &[Factor]) -> String {
    let piece = |e: &Expr| wrap(e, Prec::Unary);
    let joined = |v: &[&Expr]| -> String {
        let mut out = String::new();
        for e in v {
            let p = piece(e);
            if !out.is_empty() {
                let digit = p.starts_with(|c: char| c.is_ascii_digit());
                out.push_str(if digit { " \\cdot " } else { " " });
            }
            out.push_str(&p);
        }
        out
    };
    let num: Vec<&Expr> = fs
        .iter()
        .filter(|f| f.op == MulOp::Mul)
        .map(|f| &f.expr)
        .collect();
    let den: Vec<&Expr> = fs
        .iter()
        .filter(|f| f.op == MulOp::Div)
        .map(|f| &f.expr)
        .collect();
    if den.is_empty() {
        return joined(&num);
    }
    // In a fraction, a lone sum needs no parentheses.
    let side = |v: &[&Expr]| -> String {
        match v {
            [] => "1".into(),
            [one] => one.to_latex(),
            _ => joined(v),
        }
    };
    format!("\\frac{{{}}}{{{}}}", side(&num), side(&den))
}

fn latex(e: &Expr) -> String {
    match &*e.kind {
        ExprKind::Number { text, imaginary } => number(text, *imaginary),
        ExprKind::Str(s) => format!("\\text{{``{}''}}", text_escape(s)),
        ExprKind::Ident(n) => match n.as_str() {
            "pi" | "π" => "\\pi".into(),
            "inf" | "infinity" | "∞" => "\\infty".into(),
            _ => ident(n),
        },
        ExprKind::Prime { expr, order } => {
            format!("{}{}", wrap(expr, Prec::Atom), "'".repeat(*order as usize))
        }
        ExprKind::Unary { op, expr } => match op {
            UnaryOp::Neg => format!("-{}", wrap(expr, Prec::Mul)),
            UnaryOp::Pos => format!("+{}", wrap(expr, Prec::Mul)),
            UnaryOp::Not => format!("\\neg {}", wrap(expr, Prec::Unary)),
        },
        ExprKind::Binary { op, lhs, rhs } => match op {
            BinOp::Pow => {
                let base = match &*lhs.kind {
                    ExprKind::Call { .. } | ExprKind::Binary { op: BinOp::Pow, .. } => {
                        paren(&lhs.to_latex())
                    }
                    _ => wrap(lhs, Prec::Atom),
                };
                format!("{base}^{{{}}}", rhs.to_latex())
            }
            BinOp::Mod => format!("{} \\bmod {}", wrap(lhs, Prec::Mul), wrap(rhs, Prec::Unary)),
            BinOp::To => format!("{} \\to {}", lhs.to_latex(), rhs.to_latex()),
        },
        ExprKind::Add(ts) => {
            let mut out = String::new();
            for (k, t) in ts.iter().enumerate() {
                let s = wrap(&t.expr, Prec::Mul);
                match (k, t.op) {
                    (0, AddOp::Add) => {}
                    (0, AddOp::Sub) => out.push('-'),
                    (_, AddOp::Add) => out.push_str(" + "),
                    (_, AddOp::Sub) => out.push_str(" - "),
                }
                out.push_str(&s);
            }
            out
        }
        ExprKind::Mul(fs) => mul(fs),
        ExprKind::And(v) => v
            .iter()
            .map(|x| wrap(x, Prec::Add))
            .collect::<Vec<_>>()
            .join(" \\land "),
        ExprKind::Or(v) => v
            .iter()
            .map(|x| wrap(x, Prec::Add))
            .collect::<Vec<_>>()
            .join(" \\lor "),
        ExprKind::Postfix { op, expr } => match op {
            PostfixOp::Factorial => format!("{}!", wrap(expr, Prec::Atom)),
            PostfixOp::Percent => format!("{}\\%", wrap(expr, Prec::Atom)),
        },
        ExprKind::Compare { first, rest } => {
            let mut out = wrap(first, Prec::Add);
            for (op, x) in rest {
                out.push_str(cmp(*op));
                out.push_str(&wrap(x, Prec::Add));
            }
            out
        }
        ExprKind::Call { callee, args } => call(callee, args),
        ExprKind::Member { expr, name } => {
            format!(
                "{}.\\mathrm{{{}}}",
                wrap(expr, Prec::Atom),
                text_escape(name)
            )
        }
        ExprKind::Index { expr, indices } => {
            format!("{}_{{{}}}", wrap(expr, Prec::Atom), join(indices))
        }
        ExprKind::List(items) => {
            matrix(items).unwrap_or_else(|| format!("\\left[{}\\right]", join(items)))
        }
        ExprKind::Range { start, second, end } => match second {
            Some(s) => format!(
                "\\left[{}, {}, \\ldots, {}\\right]",
                start.to_latex(),
                s.to_latex(),
                end.to_latex()
            ),
            None => format!(
                "\\left[{} \\ldots {}\\right]",
                start.to_latex(),
                end.to_latex()
            ),
        },
        ExprKind::Comprehension { body, bindings } => {
            let b: Vec<String> = bindings
                .iter()
                .map(|b| format!("{} \\in {}", ident(&b.name), b.iter.to_latex()))
                .collect();
            format!("\\left[{} \\mid {}\\right]", body.to_latex(), b.join(", "))
        }
        ExprKind::Tuple(items) => paren(&join(items)),
        ExprKind::Piecewise {
            branches,
            otherwise,
        } => {
            let mut rows: Vec<String> = branches
                .iter()
                .map(|b| {
                    let v = b.value.as_ref().map_or_else(|| "1".into(), Expr::to_latex);
                    format!("{v} & \\text{{if }} {}", b.cond.to_latex())
                })
                .collect();
            if let Some(o) = otherwise {
                rows.push(format!("{} & \\text{{otherwise}}", o.to_latex()));
            }
            format!("\\begin{{cases}} {} \\end{{cases}}", rows.join(" \\\\ "))
        }
        ExprKind::Restrict { expr, conds } => {
            format!("{} \\;\\middle|\\; {}", expr.to_latex(), join(conds))
        }
        ExprKind::Derivative { var, order, expr } => {
            let v = ident(var);
            if *order == 1 {
                format!("\\frac{{d}}{{d{v}}} {}", wrap(expr, Prec::Mul))
            } else {
                format!(
                    "\\frac{{d^{{{order}}}}}{{d{v}^{{{order}}}}} {}",
                    wrap(expr, Prec::Mul)
                )
            }
        }
        ExprKind::Integral { bounds, body, var } => {
            let b = bounds
                .as_ref()
                .map(|(lo, hi)| format!("_{{{}}}^{{{}}}", lo.to_latex(), hi.to_latex()))
                .unwrap_or_default();
            format!("\\int{b} {} \\, d{}", wrap(body, Prec::Mul), ident(var))
        }
        ExprKind::BigOp {
            op,
            var,
            from,
            to,
            body,
        } => {
            let sym = match op {
                BigOpKind::Sum => "\\sum",
                BigOpKind::Product => "\\prod",
            };
            format!(
                "{sym}_{{{} = {}}}^{{{}}} {}",
                ident(var),
                from.to_latex(),
                to.to_latex(),
                wrap(body, Prec::Mul)
            )
        }
    }
}
