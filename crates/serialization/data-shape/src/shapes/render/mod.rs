//! Writes shapes as indented fields, folding detail until the text fits.
use crate::prelude::*;
use crate::{
    output::{Style, name, quote},
    shapes::{
        Id, MAX_FIELDS, ROOT, SINK, Shapes,
        kinds::kinds,
        shape::{Field, Shape},
    },
};

/// How much detail one attempt shows.
#[derive(Clone, Copy)]
struct Fold {
    depth: usize,
    /// Fields of one plain type share a line, so mixed fields keep theirs.
    plain_together: bool,
}

struct Writer<'a> {
    shapes: &'a Shapes,
    style: Style,
    limit: usize,
    out: String,
}

impl Shapes {
    /// The root shape under `label`, in about `limit` bytes.
    pub(crate) fn render(&self, label: &str, style: Style, limit: usize) -> String {
        if !self.full {
            return self.fit(label, style, limit);
        }
        let note = "NOT SHOWN: some nested values, as there are too many different fields\n";
        self.fit(label, style, limit.saturating_sub(note.len())) + note
    }

    fn fit(&self, label: &str, style: Style, limit: usize) -> String {
        let mut writer = Writer {
            shapes: self,
            style,
            limit,
            out: String::new(),
        };
        for depth in [12, 6, 4, 3, 2, 1, 0] {
            for plain_together in [false, true] {
                writer.out.clear();
                writer.shape(
                    label,
                    ROOT,
                    0,
                    Fold {
                        depth,
                        plain_together,
                    },
                    0,
                );
                if writer.out.len() <= limit {
                    return writer.out;
                }
            }
        }
        writer.out
    }
}

impl Writer<'_> {
    fn shape(&mut self, label: &str, id: Id, missing: u64, fold: Fold, indent: usize) {
        // Stop early: this attempt is already too long.
        if self.out.len() > self.limit.saturating_mul(2) {
            return;
        }
        let Some(shape) = self.shapes.get(id).filter(|_| id != SINK) else {
            self.out.push_str(&format!(
                "{:indent$}{label}: NOT SHOWN, too many nested fields\n",
                ""
            ));
            return;
        };
        let kinds = kinds(shape, missing, self.style);
        self.out
            .push_str(&format!("{:indent$}{label}: {kinds}", ""));
        let deeper = Fold {
            depth: fold.depth.saturating_sub(1),
            ..fold
        };
        if let Some(any) = shape.any {
            self.map_note(shape);
            if fold.depth > 0 {
                self.out.push('\n');
                self.shape("[any key]", any, 0, deeper, indent + 2);
            } else {
                self.out
                    .push_str(&format!(", values {}\n", self.type_names(any)));
            }
        } else if shape.fields.is_empty() {
            self.out.push('\n');
        } else if fold.depth == 0 {
            let names: Vec<String> = shape.fields.iter().map(|f| self.named_type(f)).collect();
            self.out.push_str(&format!(
                " with {} keys: {}\n",
                names.len(),
                names.join(", ")
            ));
        } else {
            self.out.push('\n');
            self.fields(shape, fold, deeper, indent + 2);
        }
        if let Some(item) = shape.item
            && self.shapes.get(item).is_some_and(|s| s.count > 0)
        {
            if fold.depth > 0 {
                self.shape("[item]", item, 0, deeper, indent + 2);
            } else {
                self.out.pop();
                self.out
                    .push_str(&format!(" [{}]\n", self.type_names(item)));
            }
        }
    }

    fn fields(&mut self, shape: &Shape, fold: Fold, deeper: Fold, indent: usize) {
        let mut plain = Vec::new();
        for field in &shape.fields {
            let inner = self.shapes.get(field.shape);
            let missing = shape
                .read_dicts
                .saturating_sub(inner.map_or(0, |s| s.present))
                * u64::from(field.shape != SINK);
            if fold.plain_together && missing == 0 && inner.is_some_and(is_plain) {
                plain.push(self.named_type(field));
            } else {
                self.shape(&name(&field.name), field.shape, missing, deeper, indent);
            }
        }
        if !plain.is_empty() {
            self.out.push_str(&format!(
                "{:indent$}always one type: {}\n",
                "",
                plain.join(", ")
            ));
        }
    }

    fn map_note(&mut self, shape: &Shape) {
        let many = if shape.fields.len() >= MAX_FIELDS {
            "over 60"
        } else {
            ""
        };
        let keys = if shape.dicts == 1 {
            format!(
                "{}{} keys",
                shape.dict_len.high,
                if shape.unfinished { "+" } else { "" }
            )
        } else if many.is_empty() {
            format!("{} different keys", shape.fields.len())
        } else {
            format!("{many} different keys")
        };
        self.out.push_str(&format!(", {keys}"));
        if self.style.mode == Mode::Full {
            let some: Vec<String> = shape
                .fields
                .iter()
                .take(2)
                .map(|f| quote(&f.name))
                .collect();
            self.out
                .push_str(&format!(" that look like data, e.g. {}", some.join(", ")));
        } else {
            self.out.push_str(" (keys look like data, not shown)");
        }
    }

    fn named_type(&self, field: &Field) -> String {
        format!("{} {}", name(&field.name), self.type_names(field.shape))
    }

    fn type_names(&self, id: Id) -> String {
        let Some(s) = self.shapes.get(id) else {
            return "?".to_owned();
        };
        let all = [
            (s.ints + s.big_ints, "int"),
            (s.floats + s.nans, "float"),
            (s.strings, "str"),
            (s.bools, "bool"),
            (s.lists, "list"),
            (s.dicts, "dict"),
            (s.nulls, self.style.null),
        ];
        let known = all.iter().filter(|kind| kind.0 > 0).map(|kind| kind.1);
        let names: Vec<&str> = known.chain(s.others.iter().map(|o| o.0)).collect();
        if names.is_empty() {
            "?".to_owned()
        } else {
            names.join("|")
        }
    }
}

/// One type, no children and nothing unusual inside.
fn is_plain(shape: &Shape) -> bool {
    let one = [
        shape.ints,
        shape.floats,
        shape.bools,
        shape.nulls,
        shape.strings,
    ];
    one.contains(&shape.count) && (shape.strings == 0 || shape.tally.view().kinds.len() == 1)
}
