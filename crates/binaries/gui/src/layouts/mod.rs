//! Named dock layouts: built-in presets and user-saved ones. Pure.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::dock::{Axis, Node, Pane, Panes, SplitId};

/// Which layout to apply: a built-in by index, or a saved one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Which {
    Builtin(usize),
    Saved(usize),
}

/// A named arrangement and visibility.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Layout {
    pub(crate) name: String,
    pub(crate) tree: Node,
    pub(crate) shown: Panes<bool>,
}

/// A tree of visible panes, before ids are assigned.
enum Spec {
    Pane(Pane),
    Split(Axis, f32, Box<Spec>, Box<Spec>),
}

fn row(r: f32, a: Spec, b: Spec) -> Spec {
    Spec::Split(Axis::Row, r, Box::new(a), Box::new(b))
}

fn col(r: f32, a: Spec, b: Spec) -> Spec {
    Spec::Split(Axis::Col, r, Box::new(a), Box::new(b))
}

impl Spec {
    fn node(&self, next: &mut SplitId) -> Node {
        match self {
            Self::Pane(k) => Node::Leaf(*k),
            Self::Split(axis, ratio, a, b) => {
                *next = next.next();
                let id = *next;
                Node::split(id, *axis, *ratio, a.node(next), b.node(next))
            }
        }
    }

    fn panes(&self, out: &mut Panes<bool>) {
        match self {
            Self::Pane(k) => out[*k] = true,
            Self::Split(_, _, a, b) => {
                a.panes(out);
                b.panes(out);
            }
        }
    }

    fn layout(self, name: &str) -> Layout {
        let mut shown = Panes::default();
        self.panes(&mut shown);
        let tree = self.node(&mut SplitId::new(0)).complete();
        Layout {
            name: name.into(),
            tree,
            shown,
        }
    }
}

impl Layout {
    /// Whether the arrangement and visibility equal `tree` and `shown` (ratios aside).
    pub(crate) fn is_current(&self, tree: &Node, shown: &Panes<bool>) -> bool {
        self.shown == *shown && self.tree.same_shape(tree)
    }

    /// Valid and showing at least one pane.
    pub(crate) fn is_valid(&self) -> bool {
        self.tree.is_valid() && self.shown.count() > 0
    }
}

/// The built-in presets.
pub(crate) fn builtin() -> Vec<Layout> {
    use Pane::{Activity, Changes, Conversation, Editor, Queue, Terminal};
    let p = Spec::Pane;
    vec![
        p(Conversation).layout("Focus conversation"),
        row(0.6, p(Conversation), p(Changes)).layout("Review changes"),
        row(0.66, p(Conversation), col(0.6, p(Queue), p(Activity))).layout("Queue and activity"),
        row(
            0.42,
            p(Conversation),
            col(
                0.5,
                row(0.5, p(Queue), p(Changes)),
                row(0.5, p(Activity), col(0.6, p(Editor), p(Terminal))),
            ),
        )
        .layout("Everything"),
    ]
}

/// The default arrangement.
pub(crate) fn default_layout() -> Layout {
    use Pane::{Changes, Conversation, Queue};
    let p = Spec::Pane;
    let mut layout = row(0.68, p(Conversation), col(0.6, p(Queue), p(Changes))).layout("Default");
    // Changes starts hidden in its slot.
    layout.shown[Changes] = false;
    layout
}

/// `base`, or `base 2`, `base 3`... when taken.
pub(crate) fn unique_name(base: &str, taken: impl Fn(&str) -> bool) -> String {
    let base = base.trim();
    let base = if base.is_empty() { "Layout" } else { base };
    if !taken(base) {
        return base.into();
    }
    (2_u64..)
        .map(|n| format!("{base} {n}"))
        .find(|n| !taken(n))
        .unwrap_or_else(|| base.into())
}
