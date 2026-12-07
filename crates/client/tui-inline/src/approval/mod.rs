//! The inline approval prompt: takes the composer's place while an approval waits.
use crate::prelude::*;

use client_present::{Case, tool_effect};

use client_state::re_exports::ApprovalId;
use client_state::view::{ApprovalView, ToolEffect};

use crate::composer::{Composer, ComposerAction, ComposerKey};
use crate::text::{prefixed_rows, sanitize};

/// Prefixes of the question's first and later rows.
const QUESTION: (&str, &str) = ("? ", "  ");
/// Prefix of the key hint rows.
const HINT: (&str, &str) = ("  ", "  ");

/// What the prompt asks about.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApprovalRequest {
    approval: ApprovalId,
    tool: String,
    args_preview: String,
    effects: Vec<ToolEffect>,
    remember: Option<String>,
}

impl ApprovalRequest {
    /// A request for `approval`, without an approve-and-remember choice.
    pub fn new(approval: &ApprovalView) -> Self {
        Self {
            approval: approval.id,
            tool: approval.tool.clone(),
            args_preview: approval.args_preview.clone(),
            effects: approval.effects.clone(),
            remember: None,
        }
    }

    /// Offers approve-and-remember, showing `rule` as the rule to add.
    #[must_use]
    pub fn with_remember(mut self, rule: String) -> Self {
        self.remember = Some(rule);
        self
    }

    /// The approval.
    pub const fn approval(&self) -> ApprovalId {
        self.approval
    }

    /// The rule text approve-and-remember adds, when offered.
    pub fn remember(&self) -> Option<&str> {
        self.remember.as_deref()
    }
}

/// A key the prompt understands; the front end maps terminal events to it.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum PromptKey {
    /// A composer key: letters choose, and the reason editor takes the rest.
    Key(ComposerKey),
    /// Esc: leaves the reason editor; otherwise not handled.
    Cancel,
}

/// What a key did to the prompt.
#[derive(Clone, Eq, PartialEq)]
#[non_exhaustive]
pub enum PromptAction {
    /// The prompt does not use this key; the caller applies its own binding.
    Unhandled,
    /// Nothing to send; redraw.
    Edited,
    /// Approve, optionally adding the offered rule.
    Approve {
        /// Whether to add the rule shown.
        remember: bool,
    },
    /// Deny with this reason, which may be empty.
    Deny {
        /// Reason shown to the model.
        reason: String,
    },
}

impl std::fmt::Debug for PromptAction {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unhandled => formatter.write_str("Unhandled"),
            Self::Edited => formatter.write_str("Edited"),
            Self::Approve { remember } => write!(formatter, "Approve {{ remember: {remember} }}"),
            Self::Deny { reason } => write!(formatter, "Deny({} bytes)", reason.len()),
        }
    }
}

/// Where the prompt is.
#[derive(Clone, Debug, Eq, PartialEq)]
enum Stage {
    Choosing,
    Reason(Composer),
    Sent,
}

/// An approval prompt with its own reason editor.
///
/// Choosing: `a`/`y` approves, `r` approves and remembers (when offered),
/// `d`/`n` asks for a deny reason. In the reason editor Enter denies and Esc
/// goes back. After an answer the prompt shows it was sent until the view
/// resolves the approval.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApprovalPrompt {
    request: ApprovalRequest,
    stage: Stage,
}

impl ApprovalPrompt {
    /// A prompt that waits for a choice.
    pub const fn new(request: ApprovalRequest) -> Self {
        Self {
            request,
            stage: Stage::Choosing,
        }
    }

    /// What the prompt asks about.
    pub const fn request(&self) -> &ApprovalRequest {
        &self.request
    }

    /// Whether the deny reason editor is open.
    pub const fn editing_reason(&self) -> bool {
        matches!(self.stage, Stage::Reason(_))
    }

    /// Whether an answer was chosen.
    pub const fn sent(&self) -> bool {
        matches!(self.stage, Stage::Sent)
    }

    /// Applies one key.
    pub fn apply(&mut self, key: PromptKey) -> PromptAction {
        match (&mut self.stage, key) {
            (Stage::Sent, _) => PromptAction::Edited,
            (Stage::Choosing, PromptKey::Cancel) => PromptAction::Unhandled,
            (Stage::Reason(_), PromptKey::Cancel) => {
                self.stage = Stage::Choosing;
                PromptAction::Edited
            }
            (Stage::Choosing, PromptKey::Key(ComposerKey::Char(ch))) => {
                match ch.to_ascii_lowercase() {
                    'a' | 'y' => self.answer(PromptAction::Approve { remember: false }),
                    'r' if self.request.remember.is_some() => {
                        self.answer(PromptAction::Approve { remember: true })
                    }
                    'd' | 'n' => {
                        self.stage = Stage::Reason(Composer::new());
                        PromptAction::Edited
                    }
                    _ => PromptAction::Edited,
                }
            }
            (Stage::Choosing, PromptKey::Key(_)) => PromptAction::Edited,
            (Stage::Reason(editor), PromptKey::Key(ComposerKey::Submit)) => {
                let reason = editor.text().trim().to_owned();
                self.answer(PromptAction::Deny { reason })
            }
            (Stage::Reason(editor), PromptKey::Key(key)) => match editor.apply(key) {
                ComposerAction::Submitted(_) | ComposerAction::Edited | ComposerAction::None => {
                    PromptAction::Edited
                }
            },
        }
    }

    fn answer(&mut self, action: PromptAction) -> PromptAction {
        self.stage = Stage::Sent;
        action
    }

    /// Rows wanted at `width`.
    pub(crate) fn wanted_rows(&self, width: u16) -> usize {
        self.layout(width, usize::MAX).0.len()
    }

    /// Rows within `max_rows` (at least one) and the cursor, when the reason
    /// editor shows one. The question row is kept; hints go first.
    pub(crate) fn layout(&self, width: u16, max_rows: usize) -> (Vec<Row>, Option<(usize, usize)>) {
        let wrap = WrapWidth::Columns(width);
        let request = &self.request;
        let effects = request
            .effects
            .iter()
            .map(|effect| tool_effect(*effect).headline(Case::Lower))
            .collect::<Vec<_>>()
            .join(", ");
        let args = sanitize(&request.args_preview)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let question = match &self.stage {
            Stage::Reason(_) => format!("deny {}: reason for the model", request.tool),
            _ => format!("allow {} [{effects}]: {args}", request.tool),
        };
        let mut rows = prefixed_rows(&question, wrap, RowStyle::Bold, QUESTION);
        rows.truncate(max_rows.saturating_sub(1).max(1));
        let hint = match &self.stage {
            Stage::Choosing => {
                let mut hint = String::from("a approve · d deny");
                if let Some(rule) = &request.remember {
                    hint.push_str(&format!(" · r approve and remember {rule}"));
                }
                hint.push_str(" · Esc stop");
                hint
            }
            Stage::Reason(_) => String::from("Enter deny · Esc back"),
            Stage::Sent => String::from("answer sent"),
        };
        let left = max_rows.saturating_sub(rows.len());
        let mut cursor = None;
        if let Stage::Reason(editor) = &self.stage {
            let editor_rows = left.saturating_sub(1).max(usize::from(left > 0));
            if editor_rows > 0 {
                let (input, (row, column)) = editor.layout(width, editor_rows);
                cursor = Some((rows.len() + row, column));
                rows.extend(input);
            }
        }
        let left = max_rows.saturating_sub(rows.len());
        let mut hints = prefixed_rows(&hint, wrap, RowStyle::Dim, HINT);
        hints.truncate(left);
        rows.extend(hints);
        if rows.is_empty() {
            let text = format!("? {}", request.tool);
            rows.push(Row::truncated(&text, RowStyle::Bold, wrap));
        }
        (rows, cursor)
    }
}
