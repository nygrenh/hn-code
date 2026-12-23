//! Which identifiers of a source still mean what they appear to mean.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::collections::BTreeMap;

use ruff_python_ast::{
    Alias, Expr, ExprCall, Stmt,
    token::TokenKind,
    visitor::{Visitor, walk_expr, walk_stmt},
};
use ruff_python_parser::Parsed;
use ruff_text_size::Ranged;

/// Names through which code can rebind a global unseen by the syntax tree.
const ESCAPES: [&str; 10] = [
    "exec",
    "eval",
    "globals",
    "locals",
    "vars",
    "builtins",
    "modules",
    "__import__",
    "__globals__",
    "__dict__",
];

/// Names whose use can swallow an exception raised inside a coroutine.
const DETACHERS: [&str; 4] = ["create_task", "ensure_future", "wait", "TaskGroup"];

/// How often each identifier occurs, and how often it is only read or imported.
#[derive(Default)]
pub(crate) struct Names {
    total: BTreeMap<String, usize>,
    harmless: BTreeMap<String, usize>,
    asyncio_imports: usize,
    gather_imports: usize,
    escapes: bool,
    swallows: bool,
}

impl Names {
    pub(crate) fn scan(source: &str, parsed: &Parsed<ruff_python_ast::ModModule>) -> Self {
        let mut names = Self::default();
        for token in parsed.tokens() {
            match token.kind() {
                TokenKind::Identifier => {
                    let text = source.get(token.range().to_std_range()).unwrap_or_default();
                    names.escapes |= !text.chars().all(plain) || ESCAPES.contains(&text);
                    names.swallows |= DETACHERS.contains(&text);
                    *names.total.entry(text.to_owned()).or_default() += 1;
                }
                TokenKind::Try | TokenKind::With => names.swallows = true,
                _ => {}
            }
        }
        names.visit_body(&parsed.syntax().body);
        names
    }

    /// Whether `name` is never rebound, so every use means its import or injected global.
    pub(crate) fn genuine(&self, name: &str) -> bool {
        !self.escapes && self.total.get(name) == self.harmless.get(name)
    }

    /// Whether `asyncio` is the module of that name.
    fn asyncio_imported(&self) -> bool {
        self.asyncio_imports > 0 && self.genuine("asyncio")
    }

    /// Whether a bare `gather` is `asyncio.gather`.
    fn gather_imported(&self) -> bool {
        self.gather_imports > 0 && self.genuine("gather")
    }

    /// Whether `call` is certainly one of `asyncio.gather`.
    pub(crate) fn is_gather(&self, call: &ExprCall) -> bool {
        match call.func.as_ref() {
            Expr::Attribute(function) => {
                function.attr.as_str() == "gather"
                    && matches!(function.value.as_ref(), Expr::Name(name) if name.id.as_str() == "asyncio")
                    && self.asyncio_imported()
            }
            Expr::Name(name) => name.id.as_str() == "gather" && self.gather_imported(),
            _ => false,
        }
    }

    /// Whether an exception may be caught, so an abandoned expression can run again.
    pub(crate) const fn swallows(&self) -> bool {
        self.swallows
    }

    /// How often `name` occurs in any role.
    pub(crate) fn count(&self, name: &str) -> usize {
        self.total.get(name).copied().unwrap_or_default()
    }

    fn harmless(&mut self, name: &str) {
        *self.harmless.entry(name.to_owned()).or_default() += 1;
    }

    fn plain_alias(alias: &Alias, name: &str) -> bool {
        alias.name.as_str() == name && alias.asname.is_none()
    }
}

impl<'a> Visitor<'a> for Names {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::Import(import) => {
                for _ in import
                    .names
                    .iter()
                    .filter(|alias| Self::plain_alias(alias, "asyncio"))
                {
                    self.asyncio_imports += 1;
                    self.harmless("asyncio");
                }
            }
            Stmt::ImportFrom(import)
                if import.level == 0
                    && import
                        .module
                        .as_ref()
                        .is_some_and(|m| m.as_str() == "asyncio") =>
            {
                self.harmless("asyncio");
                for _ in import
                    .names
                    .iter()
                    .filter(|alias| Self::plain_alias(alias, "gather"))
                {
                    self.gather_imports += 1;
                    self.harmless("gather");
                }
            }
            _ => {}
        }
        walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Name(name) if name.ctx.is_load() => self.harmless(name.id.as_str()),
            Expr::Attribute(attribute) if attribute.ctx.is_load() => {
                self.harmless(attribute.attr.as_str());
            }
            _ => {}
        }
        walk_expr(self, expr);
    }
}

/// Whether Python's identifier normalization cannot turn `c` into ASCII letters.
const fn plain(c: char) -> bool {
    c.is_ascii()
        || matches!(c,
            '\u{c0}'..='\u{131}'
            | '\u{370}'..='\u{52f}'
            | '\u{3040}'..='\u{30ff}'
            | '\u{4e00}'..='\u{9fff}'
            | '\u{ac00}'..='\u{d7a3}')
}
