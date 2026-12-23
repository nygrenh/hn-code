//! Teaching errors for source mistakes the parser and type checker accept or explain badly.
use crate::prelude::*;

use ruff_python_ast::{
    Expr, ExprCall, ModModule, Number, Stmt,
    visitor::{Visitor, walk_expr, walk_stmt},
};
use ruff_text_size::{Ranged, TextRange, TextSize};

/// Names a script cannot rebind. `shape` is left out: it is a common variable name.
const RESERVED: [&str; 9] = [
    "tools",
    "print",
    "store",
    "load",
    "delete",
    "describe_tool",
    "read_output",
    "recall",
    "recent_calls",
];

/// Returns located findings, one per line; empty when there are none.
pub(crate) fn check(source: &str, module: &ModModule) -> String {
    let mut scan = Scan {
        source,
        depth: 0,
        findings: Vec::new(),
    };
    scan.visit_body(&module.body);
    scan.findings.join("\n")
}

/// Renders `offset` as the `script.py:line:column` prefix the type checker uses.
fn position(source: &str, offset: TextSize) -> String {
    let before = source.get(..offset.to_usize()).unwrap_or(source);
    let line = before.matches('\n').count() + 1;
    let column = before
        .rsplit('\n')
        .next()
        .unwrap_or_default()
        .chars()
        .count()
        + 1;
    format!("{SCRIPT}:{line}:{column}")
}

struct Scan<'a> {
    source: &'a str,
    /// Enclosing functions and classes; reserved names matter only at module level.
    depth: usize,
    findings: Vec<String>,
}

impl Scan<'_> {
    fn report(&mut self, range: TextRange, message: &str) {
        let place = position(self.source, range.start());
        self.findings.push(format!("{place}: error: {message}"));
    }

    fn bound(&mut self, name: &str, range: TextRange) {
        if self.depth == 0 && RESERVED.contains(&name) {
            self.report(
                range,
                &format!("`{name}` is provided by the script API; use another name"),
            );
        }
    }

    fn sleep(&mut self, call: &ExprCall) {
        let Expr::Attribute(function) = call.func.as_ref() else {
            return;
        };
        let is_sleep = function.attr.as_str() == "sleep"
            && matches!(function.value.as_ref(), Expr::Name(name)
                if matches!(name.id.as_str(), "time" | "asyncio"));
        let zero = matches!(call.arguments.args.first(), Some(Expr::NumberLiteral(number))
        if match &number.value {
            Number::Int(value) => value.as_u64() == Some(0),
            Number::Float(value) => value.to_bits() == 0,
            Number::Complex { .. } => false,
        });
        if is_sleep && !zero {
            self.report(
                call.range(),
                "sleep is unavailable; use bounded tools and return to the model",
            );
        }
    }
}

impl<'a> Visitor<'a> for Scan<'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::Return(_) if self.depth == 0 => self.report(
                stmt.range(),
                "`return` outside a function; end the script with the value as its last expression",
            ),
            Stmt::FunctionDef(function) => {
                self.bound(function.name.as_str(), function.name.range())
            }
            Stmt::ClassDef(class) => self.bound(class.name.as_str(), class.name.range()),
            Stmt::Import(import) => {
                for alias in &import.names {
                    let name = alias.asname.as_ref().unwrap_or(&alias.name);
                    self.bound(name.as_str(), name.range());
                }
            }
            Stmt::ImportFrom(import) => {
                for alias in &import.names {
                    let name = alias.asname.as_ref().unwrap_or(&alias.name);
                    self.bound(name.as_str(), name.range());
                }
            }
            _ => {}
        }
        let nested = usize::from(matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)));
        self.depth += nested;
        walk_stmt(self, stmt);
        self.depth -= nested;
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Name(name) if !name.ctx.is_load() => self.bound(name.id.as_str(), name.range()),
            Expr::Call(call) => self.sleep(call),
            _ => {}
        }
        walk_expr(self, expr);
    }
}

#[cfg(test)]
mod tests;
