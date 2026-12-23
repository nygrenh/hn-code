//! Reads from the syntax tree which tool calls are certain to be awaited.
//!
//! A call counts only where its value can go nowhere else: the operand of an
//! `await`, or a direct argument of an awaited, genuine `asyncio.gather`.
//! Every doubt leaves the call out, which keeps its effect from starting.
use crate::prelude::*;

use std::collections::{BTreeMap, BTreeSet};

use ruff_python_ast::{
    Expr, ExprCall, ModModule, Stmt,
    visitor::{Visitor, walk_expr, walk_stmt},
};
use ruff_python_parser::Parsed;
use ruff_text_size::Ranged;

use names::Names;

mod names;

/// The proven call sites of one source, by call range.
pub(crate) struct CallSites(BTreeMap<(u32, u32), CallSite>);

impl CallSites {
    pub(crate) fn find(source: &str, parsed: &Parsed<ModModule>) -> Self {
        let names = Names::scan(source, parsed);
        if !names.genuine("tools") {
            return Self(BTreeMap::new());
        }
        let mut uses = TopLevelUses {
            names: &names,
            single: BTreeSet::new(),
        };
        uses.visit_body(&parsed.syntax().body);
        let mut scan = Scan {
            single: uses.single,
            names: &names,
            once: true,
            sites: BTreeMap::new(),
        };
        scan.visit_body(&parsed.syntax().body);
        Self(scan.sites)
    }

    pub(crate) fn get(&self, range: SourceRange) -> CallSite {
        self.0
            .get(&(range.start, range.end))
            .copied()
            .unwrap_or(CallSite::Unproven)
    }
}

/// Functions named exactly once besides their definition, in code that runs at most once.
struct TopLevelUses<'a> {
    names: &'a Names,
    single: BTreeSet<&'a str>,
}

impl<'a> Visitor<'a> for TopLevelUses<'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if !matches!(
            stmt,
            Stmt::For(_) | Stmt::While(_) | Stmt::FunctionDef(_) | Stmt::ClassDef(_)
        ) {
            walk_stmt(self, stmt);
        }
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if let Expr::Name(name) = expr
            && self.names.count(name.id.as_str()) == 2
        {
            self.single.insert(name.id.as_str());
        }
        if !repeats(expr) {
            walk_expr(self, expr);
        }
    }
}

struct Scan<'a> {
    names: &'a Names,
    single: BTreeSet<&'a str>,
    /// Whether the current code can run at most once.
    once: bool,
    sites: BTreeMap<(u32, u32), CallSite>,
}

impl Scan<'_> {
    fn record(&mut self, call: &ExprCall, site: CallSite) {
        if is_tool(call) {
            let range = span(call);
            self.sites.insert((range.start, range.end), site);
        }
    }

    fn awaited(&mut self, call: &ExprCall, await_range: SourceRange) {
        self.record(call, CallSite::Awaited);
        if !self.is_gather(call) || !call.arguments.keywords.is_empty() {
            return;
        }
        let once = CallSite::Gathered {
            await_range,
            repeats: false,
        };
        for argument in &call.arguments.args {
            match argument {
                Expr::Call(call) => self.record(call, once),
                Expr::Starred(starred) => match starred.value.as_ref() {
                    Expr::List(list) => {
                        for item in &list.elts {
                            if let Expr::Call(call) = item {
                                self.record(call, once);
                            }
                        }
                    }
                    // A caught error could leave calls of an abandoned run behind, and
                    // nothing tells them from those of the next run.
                    Expr::ListComp(list) if self.once || !self.names.swallows() => {
                        if let Expr::Call(call) = list.elt.as_ref() {
                            self.record(
                                call,
                                CallSite::Gathered {
                                    await_range,
                                    repeats: true,
                                },
                            );
                        }
                    }
                    _ => {}
                },
                _ => {}
            }
        }
    }

    fn is_gather(&self, call: &ExprCall) -> bool {
        match call.func.as_ref() {
            Expr::Attribute(function) => {
                function.attr.as_str() == "gather"
                    && matches!(function.value.as_ref(), Expr::Name(name) if name.id.as_str() == "asyncio")
                    && self.names.asyncio_imported()
            }
            Expr::Name(name) => name.id.as_str() == "gather" && self.names.gather_imported(),
            _ => false,
        }
    }

    fn within(&mut self, once: bool, walk: impl FnOnce(&mut Self)) {
        let outer = std::mem::replace(&mut self.once, once);
        walk(self);
        self.once = outer;
    }
}

impl<'a> Visitor<'a> for Scan<'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        let once = self.once
            && match stmt {
                Stmt::For(_) | Stmt::While(_) => false,
                Stmt::FunctionDef(function) => {
                    function.decorator_list.is_empty()
                        && self.single.contains(function.name.as_str())
                }
                _ => true,
            };
        self.within(once, |scan| walk_stmt(scan, stmt));
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if let Expr::Await(awaited) = expr
            && let Expr::Call(call) = awaited.value.as_ref()
        {
            self.awaited(call, span(awaited));
        }
        self.within(self.once && !repeats(expr), |scan| walk_expr(scan, expr));
    }
}

/// Whether the parts of `expr` may run more than once, or later.
const fn repeats(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::Lambda(_)
            | Expr::ListComp(_)
            | Expr::SetComp(_)
            | Expr::DictComp(_)
            | Expr::Generator(_)
    )
}

fn is_tool(call: &ExprCall) -> bool {
    matches!(call.func.as_ref(), Expr::Attribute(function)
        if matches!(function.value.as_ref(), Expr::Name(name) if name.id.as_str() == "tools"))
}

fn span(node: &impl Ranged) -> SourceRange {
    SourceRange {
        start: node.start().to_u32(),
        end: node.end().to_u32(),
    }
}

#[cfg(test)]
mod tests;
