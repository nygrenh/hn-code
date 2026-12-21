use crate::prelude::*;

use std::collections::BTreeSet;

use frame_protocol::SourceRange;
use ruff_python_ast::{
    Expr,
    visitor::{Visitor, walk_expr},
};
use ruff_text_size::Ranged;

/// The exact call expressions that form direct operands of `await`.
#[derive(Default)]
pub(crate) struct AwaitOperands(BTreeSet<(u32, u32)>);

impl AwaitOperands {
    pub(crate) fn parse(source: &str) -> Result<Self, Error> {
        let parsed = ruff_python_parser::parse_module(source)
            .map_err(|error| host_err!(Check, format!("invalid python source: {error}")))?;
        let mut operands = Self::default();
        operands.visit_body(&parsed.syntax().body);
        Ok(operands)
    }

    pub(crate) fn contains(&self, range: SourceRange) -> bool {
        self.0.contains(&(range.start, range.end))
    }
}

impl<'a> Visitor<'a> for AwaitOperands {
    fn visit_expr(&mut self, expr: &'a Expr) {
        if let Expr::Await(awaited) = expr
            && matches!(awaited.value.as_ref(), Expr::Call(_))
        {
            let range = awaited.value.range();
            self.0
                .insert((range.start().to_u32(), range.end().to_u32()));
        }
        walk_expr(self, expr);
    }
}

#[cfg(test)]
mod tests;
