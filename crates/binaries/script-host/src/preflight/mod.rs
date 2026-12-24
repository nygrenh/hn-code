//! Teaching errors for source mistakes the parser and type checker accept or explain badly.
use crate::prelude::*;

use ruff_python_ast::{
    ExceptHandler, Expr, ExprCall, ModModule, Number, Stmt,
    visitor::{Visitor, walk_except_handler, walk_expr, walk_stmt},
};
use ruff_python_parser::Parsed;
use ruff_text_size::{Ranged, TextRange, TextSize};

use crate::sites::Names;

mod files;

/// Functions that answer at once, so their value is never awaited.
const DIRECT: [&str; 9] = [
    "store",
    "load",
    "delete",
    "describe_tool",
    "read_output",
    "recall",
    "recent_calls",
    "propose_plan",
    "shape",
];

/// Names a script cannot rebind. `shape` is left out: it is a common variable name.
const RESERVED: [&str; 11] = [
    "tools",
    "print",
    "store",
    "load",
    "delete",
    "describe_tool",
    "read_output",
    "recall",
    "recent_calls",
    "propose_plan",
    "SCRATCH",
];

/// Returns findings, one per line; empty when there are none. The first `located` say where.
pub(crate) fn check(source: &str, parsed: &Parsed<ModModule>, located: usize) -> String {
    let names = Names::scan(source, parsed);
    let mut scan = Scan {
        source,
        names: &names,
        located,
        depth: 0,
        unread: Vec::new(),
        decoding: Vec::new(),
        findings: Vec::new(),
    };
    scan.visit_body(&parsed.syntax().body);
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
    names: &'a Names,
    /// How many findings get a position; each one takes a scan of the source.
    located: usize,
    /// Enclosing functions and classes; reserved names matter only at module level.
    depth: usize,
    /// Open files whose only use follows, so nothing has read them.
    unread: Vec<String>,
    /// Names of the decode errors that enclosing handlers caught.
    decoding: Vec<String>,
    findings: Vec<String>,
}

impl Scan<'_> {
    fn report(&mut self, range: TextRange, message: &str) {
        let place = if self.findings.len() < self.located {
            position(self.source, range.start())
        } else {
            SCRIPT.to_owned()
        };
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

    /// Reports an awaited `value` that calls a function in [`DIRECT`], once per function.
    fn awaited(&mut self, value: &Expr) {
        if let Expr::Call(call) = value
            && let Expr::Name(name) = call.func.as_ref()
            && DIRECT.contains(&name.id.as_str())
            && self.names.genuine(name.id.as_str())
        {
            let name = name.id.as_str();
            let message = format!(
                "`{name}` returns its value directly and is not awaited; call `{name}(...)` without await or gather"
            );
            if !self.findings.iter().any(|known| known.ends_with(&message)) {
                self.report(call.range(), &message);
            }
        }
    }

    fn gathered(&mut self, call: &ExprCall) {
        if !self.names.is_gather(call) {
            return;
        }
        if let Some(keyword) = call.arguments.keywords.first() {
            self.report(
                keyword.range(),
                "`gather` takes only calls, no keyword arguments; to go on after a failed call, use try/except inside an async function per call",
            );
        }
        for argument in &call.arguments.args {
            match argument {
                Expr::Starred(starred) => match starred.value.as_ref() {
                    Expr::List(list) => list.elts.iter().for_each(|item| self.awaited(item)),
                    Expr::ListComp(list) => self.awaited(&list.elt),
                    _ => {}
                },
                _ => self.awaited(argument),
            }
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
                    self.file_module(alias.name.as_str(), alias.range());
                    let name = alias.asname.as_ref().unwrap_or(&alias.name);
                    self.bound(name.as_str(), name.range());
                }
            }
            Stmt::ImportFrom(import) => {
                if let Some(module) = import.module.as_ref().filter(|_| import.level == 0) {
                    self.file_module(module.as_str(), module.range());
                }
                for alias in &import.names {
                    let name = alias.asname.as_ref().unwrap_or(&alias.name);
                    self.bound(name.as_str(), name.range());
                }
            }
            Stmt::With(with) => self.opened(with),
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
            Expr::Await(awaited) => self.awaited(&awaited.value),
            Expr::Call(call) => {
                self.sleep(call);
                self.gathered(call);
                self.file_call(call);
            }
            Expr::Attribute(attribute) => self.decode_detail(attribute),
            _ => {}
        }
        walk_expr(self, expr);
    }

    fn visit_except_handler(&mut self, handler: &'a ExceptHandler) {
        let caught = self.decoding.len();
        self.decoding.extend(files::decode_error(handler));
        walk_except_handler(self, handler);
        self.decoding.truncate(caught);
    }
}

#[cfg(test)]
mod tests;
