//! Symbolic differentiation.

use super::expr::{Const, Func, Node, Sym};
use super::steps::{Term, enabled, record_note};

/// Derivative failure (a function without a known derivative).
#[derive(Clone, Debug, PartialEq)]
pub struct DiffError(pub String);

/// `d/dx e`.
pub fn diff(e: &Sym, x: &str) -> Result<Sym, DiffError> {
    super::steps::op(|| diff_rec(e, x))
}

fn diff_rec(e: &Sym, x: &str) -> Result<Sym, DiffError> {
    if !e.has_var(x) {
        return Ok(Sym::zero());
    }
    let (rule, d) = match e.node() {
        Node::Var(_) => ("d/dx x = 1", Sym::one()),
        Node::Add(ts) => {
            let mut v = Vec::with_capacity(ts.len());
            for t in ts {
                v.push(diff_rec(t, x)?);
            }
            ("sum rule", Sym::add(v))
        }
        Node::Mul(fs) => {
            let (konst, var): (Vec<Sym>, Vec<Sym>) =
                fs.iter().cloned().partition(|f| !f.has_var(x));
            if var.len() == 1 {
                let d = diff_rec(&var[0], x)?;
                ("constant factor", Sym::mul(konst) * d)
            } else {
                let mut terms = Vec::with_capacity(var.len());
                for i in 0..var.len() {
                    let mut prod = konst.clone();
                    for (j, f) in var.iter().enumerate() {
                        prod.push(if i == j { diff_rec(f, x)? } else { f.clone() });
                    }
                    terms.push(Sym::mul(prod));
                }
                ("product rule", Sym::add(terms))
            }
        }
        Node::Pow(b, n) => {
            if !n.has_var(x) {
                let db = diff_rec(b, x)?;
                let rule = if b.as_var() == Some(x) {
                    "power rule"
                } else {
                    "power rule + chain rule"
                };
                (
                    rule,
                    Sym::mul(vec![n.clone(), Sym::pow(b.clone(), n - &Sym::one()), db]),
                )
            } else if !b.has_var(x) {
                let dn = diff_rec(n, x)?;
                let lnb = if matches!(b.node(), Node::Const(Const::E)) {
                    Sym::one()
                } else {
                    b.ln()
                };
                ("exponential rule", Sym::mul(vec![e.clone(), lnb, dn]))
            } else {
                // d(f^g) = f^g (g' ln f + g f'/f)
                let (db, dn) = (diff_rec(b, x)?, diff_rec(n, x)?);
                let inner = dn * b.ln() + n * &db / b;
                ("logarithmic differentiation", e * &inner)
            }
        }
        Node::Fn(f, u) => {
            let du = diff_rec(u, x)?;
            let outer = match f {
                Func::Sin => u.apply(Func::Cos),
                Func::Cos => -u.apply(Func::Sin),
                Func::Tan => u.apply(Func::Tan).powi(2) + Sym::one(),
                Func::Asin => (Sym::one() - u.powi(2)).sqrt().recip(),
                Func::Acos => -(Sym::one() - u.powi(2)).sqrt().recip(),
                Func::Atan => (Sym::one() + u.powi(2)).recip(),
                Func::Sinh => u.apply(Func::Cosh),
                Func::Cosh => u.apply(Func::Sinh),
                Func::Tanh => Sym::one() - u.apply(Func::Tanh).powi(2),
                Func::Asinh => (u.powi(2) + Sym::one()).sqrt().recip(),
                Func::Acosh => (u.powi(2) - Sym::one()).sqrt().recip(),
                Func::Atanh => (Sym::one() - u.powi(2)).recip(),
                Func::Ln => u.recip(),
                Func::Abs => u.apply(Func::Sign),
                Func::Sign | Func::Floor | Func::Ceil => Sym::zero(),
                Func::Gamma => {
                    return Err(DiffError(
                        "the derivative of gamma (digamma) is not supported".into(),
                    ));
                }
                Func::Zeta => {
                    return Err(DiffError("the derivative of zeta is not supported".into()));
                }
            };
            let rule = if u.as_var() == Some(x) {
                f.name()
            } else {
                "chain rule"
            };
            let rule_text: &str = rule;
            (rule_text, outer * du)
        }
        Node::Rel(items, ops) => {
            let mut v = Vec::with_capacity(items.len());
            for it in items {
                v.push(diff_rec(it, x)?);
            }
            ("differentiate both sides", Sym::rel(v, ops.clone()))
        }
        Node::Undefined => return Ok(e.clone()),
        Node::Num(_) | Node::Const(_) => ("constant", Sym::zero()),
    };
    if enabled() && worth_recording(e, x, rule) {
        let label = if matches!(e.node(), Node::Fn(..)) && rule.len() <= 5 {
            format!("derivative of {rule}")
        } else {
            rule.to_string()
        };
        record_note(&label, || {
            (Term::derivative(e, x), d.clone(), rule_note(e, x, rule))
        });
    }
    Ok(d)
}

/// `n`-th derivative.
pub fn diff_n(e: &Sym, x: &str, n: u32) -> Result<Sym, DiffError> {
    super::steps::op(|| {
        let mut d = e.clone();
        for _ in 0..n {
            d = diff_rec(&d, x)?;
        }
        Ok(d)
    })
}

/// Leaf rules (`d/dx x = 1`, constants, `d/dx 3x = 3`, sums of such) are
/// not worth a step of their own.
fn worth_recording(e: &Sym, x: &str, rule: &str) -> bool {
    fn trivial(e: &Sym, x: &str) -> bool {
        if !e.has_var(x) || e.as_var() == Some(x) {
            return true;
        }
        match e.node() {
            Node::Mul(fs) => {
                let var: Vec<&Sym> = fs.iter().filter(|f| f.has_var(x)).collect();
                var.len() == 1 && var[0].as_var() == Some(x)
            }
            _ => false,
        }
    }
    match rule {
        "d/dx x = 1" | "constant" => false,
        "constant factor" | "sum rule" => {
            !trivial(e, x) && !e.children().iter().all(|c| trivial(c, x))
        }
        _ => true,
    }
}

/// The formula behind the rule, with the inner function for the chain
/// rule.
fn rule_note(e: &Sym, x: &str, rule: &str) -> String {
    match rule {
        "product rule" => "(f·g)′ = f′·g + f·g′".into(),
        "sum rule" => "(f + g)′ = f′ + g′".into(),
        "constant factor" => "(c·f)′ = c·f′".into(),
        "power rule" => "(xⁿ)′ = n·xⁿ⁻¹".into(),
        "power rule + chain rule" | "chain rule" => {
            let inner = match e.node() {
                Node::Pow(b, _) => Some(b),
                Node::Fn(_, u) => Some(u),
                _ => None,
            };
            match inner {
                Some(u) if u.as_var() != Some(x) => format!("u = {u}: (f(u))′ = f′(u)·u′"),
                _ => String::new(),
            }
        }
        "exponential rule" => "(aᵘ)′ = aᵘ·ln(a)·u′".into(),
        "logarithmic differentiation" => "(fᵍ)′ = fᵍ·(g′·ln f + g·f′/f)".into(),
        _ => String::new(),
    }
}
