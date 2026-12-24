//! File code that is ordinary Python but that the interpreter lacks or limits.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use ruff_python_ast::{Arguments, ExceptHandler, Expr, ExprAttribute, ExprCall, StmtWith};
use ruff_text_size::{Ranged, TextRange};

use super::Scan;

/// Functions that read an iterable without letting the script wait, so a file cannot load.
const EAGER: [&str; 3] = ["enumerate", "sorted", "zip"];

/// Fields the type checker accepts and the interpreter's `UnicodeDecodeError` lacks.
const DECODE_FIELDS: [&str; 5] = ["encoding", "object", "start", "end", "reason"];

impl Scan<'_> {
    /// Reports a module that does not exist here but has a direct replacement.
    pub(super) fn file_module(&mut self, module: &str, range: TextRange) {
        let instead = match module.split('.').next() {
            Some("glob") => "`Path(folder).glob(pattern)` from pathlib",
            Some("shutil") => "tools.run_command to copy, move or delete files",
            Some("tempfile") => "a file in `SCRATCH`",
            _ => return,
        };
        self.report(
            range,
            &format!("there is no module `{module}`; use {instead}"),
        );
    }

    pub(super) fn file_call(&mut self, call: &ExprCall) {
        if let Expr::Attribute(method) = call.func.as_ref() {
            self.path_method(call, method);
        }
        self.exclusive(call);
        self.eager(call);
    }

    /// Remembers names of files that are used exactly once after `with open(...) as name`.
    pub(super) fn opened(&mut self, with: &StmtWith) {
        for item in &with.items {
            if let Some(Expr::Name(name)) = item.optional_vars.as_deref()
                && self.opens(&item.context_expr)
                && self.names.count(name.id.as_str()) == 2
            {
                self.unread.push(name.id.to_string());
            }
        }
    }

    fn path_method(&mut self, call: &ExprCall, method: &ExprAttribute) {
        let name = method.attr.as_str();
        // A class of the script may have a method of the same name.
        if !self.names.genuine(name) {
            return;
        }
        let Arguments { args, keywords, .. } = &call.arguments;
        let message = match name {
            "read_text" if args.len() + keywords.len() > 0 => {
                "`read_text` takes no arguments; files are always UTF-8"
            }
            "write_text" if args.len() > 1 || !keywords.is_empty() => {
                "`write_text` takes only the text, as in `write_text(text)`; files are always UTF-8"
            }
            "touch" => "there is no `touch`; create an empty file with `write_text(\"\")`",
            "chdir" if is_name(&method.value, "os") => {
                "do not change the folder; use full paths, or `cwd=` in tools.run_command"
            }
            _ => return,
        };
        self.report(call.range(), message);
    }

    pub(super) fn decode_detail(&mut self, attribute: &ExprAttribute) {
        let field = attribute.attr.as_str();
        if DECODE_FIELDS.contains(&field)
            && matches!(attribute.value.as_ref(), Expr::Name(name)
                if self.decoding.iter().any(|error| error.as_str() == name.id.as_str()))
        {
            self.report(
                attribute.range(),
                &format!("a `UnicodeDecodeError` has no `{field}` here; its text is `str(error)`"),
            );
        }
    }

    fn exclusive(&mut self, call: &ExprCall) {
        let mode = call.arguments.find_argument_value("mode", 1);
        if self.is_open(call)
            && let Some(Expr::StringLiteral(mode)) = mode
            && mode.value.to_str().contains('x')
        {
            self.report(
                call.range(),
                "`open` has no mode \"x\"; check `Path(p).exists()` first",
            );
        }
    }

    fn eager(&mut self, call: &ExprCall) {
        let consumes = match call.func.as_ref() {
            Expr::Name(name) => {
                EAGER.contains(&name.id.as_str()) && self.names.genuine(name.id.as_str())
            }
            Expr::Attribute(method) => {
                method.attr.as_str() == "join" && method.value.is_string_literal_expr()
            }
            _ => false,
        };
        if !consumes {
            return;
        }
        for argument in &call.arguments.args {
            let unread = matches!(argument, Expr::Name(name)
                if self.unread.iter().any(|file| file.as_str() == name.id.as_str()));
            if unread || self.opens(argument) {
                self.report(
                    argument.range(),
                    "a file cannot be read here; use `Path(p).read_text().splitlines()`",
                );
            }
        }
    }

    fn opens(&self, expr: &Expr) -> bool {
        matches!(expr, Expr::Call(call) if self.is_open(call))
    }

    fn is_open(&self, call: &ExprCall) -> bool {
        is_name(&call.func, "open") && self.names.genuine("open")
    }
}

/// The name under which `handler` catches exactly a `UnicodeDecodeError`.
pub(super) fn decode_error(handler: &ExceptHandler) -> Option<String> {
    let ExceptHandler::ExceptHandler(handler) = handler;
    let caught = handler.type_.as_ref()?;
    is_name(caught, "UnicodeDecodeError")
        .then(|| handler.name.as_ref().map(ToString::to_string))
        .flatten()
}

fn is_name(expr: &Expr, wanted: &str) -> bool {
    matches!(expr, Expr::Name(name) if name.id.as_str() == wanted)
}

#[cfg(test)]
mod tests;
