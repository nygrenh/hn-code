//! The inline approval prompt: takes the composer's place while an approval waits.
use crate::prelude::*;

use client_present::{
    Case, args_folder, args_unavailable, change_cut, change_missing, change_unreadable, deny_all,
    fetching_args, incomplete_args, new_text_instead, next_approval, reading_change, tool_effect,
    waiting_for_approval,
};

use client_state::re_exports::ApprovalId;
use client_state::view::{ApprovalView, ToolEffect, json_str_field};

use crate::composer::{Composer, ComposerAction, ComposerKey};
use crate::quiet::Answers;
use crate::text::{prefixed_rows, sanitize};

pub use change::ChangeState;
use change::{Proposal, Scroll};

mod change;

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
    args: ArgsState,
    /// The change it would make, when the master stored its diff.
    proposal: Option<Box<Proposal>>,
    /// This request's position and how many wait, when more than one does.
    queue: Option<(u32, u32)>,
    script: Option<ScriptOrigin>,
}

/// How much of the arguments the prompt holds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ArgsState {
    /// The exact arguments.
    Complete,
    /// A prefix, with nothing reading the rest.
    Incomplete,
    /// A prefix, while the rest is read.
    Reading,
    /// A prefix; the rest could not be read.
    Unavailable,
}

/// The script a request comes from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScriptOrigin {
    /// The line the call was made at and its text; a hint only.
    line: Option<(u32, String)>,
}

impl ScriptOrigin {
    /// A request made by a script, at `line` when it is known.
    pub const fn new(line: Option<(u32, String)>) -> Self {
        Self { line }
    }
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
            args: if approval.args.is_some() {
                ArgsState::Incomplete
            } else {
                ArgsState::Complete
            },
            proposal: approval
                .proposed_diff
                .as_ref()
                .map(|diff| Box::new(Proposal::new(diff))),
            queue: None,
            script: None,
        }
    }

    /// Sets how much of the proposed change is at hand; nothing for a request without one.
    #[must_use]
    pub fn with_change(mut self, state: ChangeState) -> Self {
        if let Some(proposal) = &mut self.proposal {
            proposal.state = state;
        }
        self
    }

    /// Replaces the preview by the exact arguments.
    #[must_use]
    pub fn with_exact_args(mut self, args: String) -> Self {
        self.args_preview = args;
        self.args = ArgsState::Complete;
        self
    }

    /// Sets how the shown prefix relates to the exact arguments.
    #[must_use]
    pub const fn with_args_state(mut self, state: ArgsState) -> Self {
        self.args = state;
        self
    }

    /// Shows that this is request `position` (from 1) of `total` and offers the next one.
    #[must_use]
    pub const fn with_queue(mut self, position: u32, total: u32) -> Self {
        self.queue = if total > 1 {
            Some((position, total))
        } else {
            None
        };
        self
    }

    /// Names the script the call comes from and offers to refuse all its waiting calls.
    #[must_use]
    pub fn with_script(mut self, script: ScriptOrigin) -> Self {
        self.script = Some(script);
        self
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

impl ApprovalRequest {
    /// The change, when the prompt shows it instead of the arguments.
    fn shown_proposal(&self) -> Option<&Proposal> {
        self.proposal
            .as_deref()
            .filter(|proposal| proposal.is_shown())
    }

    /// Whether the change is still being read; nobody approves what they have not seen.
    pub(crate) fn unseen(&self) -> bool {
        self.shown_proposal()
            .is_some_and(|proposal| proposal.diff().is_none())
    }

    /// Why a call that changes a file shows its new text and not a diff.
    fn no_diff(&self) -> Option<&'static str> {
        match &self.proposal {
            Some(_) => Some(change_unreadable()),
            None => change_missing(&self.tool, None),
        }
    }

    /// Rows under the question: whether it is complete, where it comes from, how many wait.
    fn notes(&self, wrap: WrapWidth) -> Vec<Row> {
        let change = match self.shown_proposal() {
            // First, since it is why the prompt cannot approve yet.
            Some(proposal) if proposal.diff().is_none() => {
                Some(format!("{}\n{}", reading_change(), proposal.headline()))
            }
            Some(proposal) => Some(proposal.headline().to_owned()),
            // A cut preview is not the new text; its own note follows.
            None if self.args != ArgsState::Complete => self.no_diff().map(str::to_owned),
            None => self.no_diff().map(|why| {
                let content = json_str_field(&self.args_preview, "content");
                new_text_instead(why, content.as_deref() == Some(""))
            }),
        };
        let diff = self.shown_proposal().and_then(Proposal::diff);
        let mut notes = Vec::new();
        notes.extend(diff.and_then(change_cut));
        notes.extend(args_folder(&self.tool, &self.args_preview));
        match self.args {
            _ if self.shown_proposal().is_some() => {}
            ArgsState::Complete => {}
            ArgsState::Incomplete => notes.push(incomplete_args().to_owned()),
            ArgsState::Reading => {
                notes.push(format!("{}. {}", incomplete_args(), fetching_args()));
            }
            ArgsState::Unavailable => {
                notes.push(format!("{}. {}", incomplete_args(), args_unavailable()));
            }
        }
        if let Some((line, text)) = self.script.as_ref().and_then(|s| s.line.as_ref()) {
            let mut note = format!("line {line} of the script");
            if !text.is_empty() {
                note.push_str(&format!(": {text}"));
            }
            notes.push(note);
        }
        if let Some((position, total)) = self.queue {
            notes.push(format!(
                "{}, this is {position} of {total}",
                waiting_for_approval(total)
            ));
        }
        let mut rows = change.map_or_else(Vec::new, |text| {
            prefixed_rows(&text, wrap, RowStyle::Plain, HINT)
        });
        let cut = |note: &String| {
            let text = format!("  {}", sanitize(note));
            Row::truncated(&text, RowStyle::Dim, wrap)
        };
        rows.extend(notes.iter().map(cut));
        rows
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
    /// Show the next waiting approval; this one stays unanswered.
    Next,
    /// Deny every waiting call of this request's script.
    DenyScript,
}

impl std::fmt::Debug for PromptAction {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unhandled => formatter.write_str("Unhandled"),
            Self::Edited => formatter.write_str("Edited"),
            Self::Approve { remember } => write!(formatter, "Approve {{ remember: {remember} }}"),
            Self::Deny { reason } => write!(formatter, "Deny({} bytes)", reason.len()),
            Self::Next => formatter.write_str("Next"),
            Self::DenyScript => formatter.write_str("DenyScript"),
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
/// neither while the proposed change is still being read. `d`/`n` asks for a deny
/// reason, Tab shows the next waiting request and `x` refuses every waiting call of
/// the same script (when offered). Up, Down, Space, Home and End move a diff that does
/// not fit. In the reason editor Enter denies and Esc goes back. After an answer the
/// prompt shows it was sent until the view resolves the approval.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApprovalPrompt {
    request: ApprovalRequest,
    stage: Stage,
    scroll: Scroll,
}

impl ApprovalPrompt {
    /// A prompt that waits for a choice.
    pub const fn new(request: ApprovalRequest) -> Self {
        Self {
            request,
            stage: Stage::Choosing,
            scroll: Scroll::START,
        }
    }

    /// Shows newer facts about the same approval; the place in an unchanged diff stays.
    pub(crate) fn replace(&mut self, request: ApprovalRequest) {
        let scroll = self.scroll;
        let same = self.request.proposal == request.proposal;
        *self = Self::new(request);
        if same {
            self.scroll = scroll;
        }
    }

    /// Applies the movement the keys asked for, now that the size is known.
    pub(crate) fn settle(&mut self, width: u16, max_rows: usize, answers: Answers) {
        let room = self.diff_room(width, max_rows, answers);
        let diff = self.request.shown_proposal().and_then(Proposal::diff);
        if let Some(diff) = diff {
            let wrap = WrapWidth::Columns(width);
            self.scroll.settle(diff, wrap, room.saturating_sub(1));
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

    /// Applies a key that cannot answer: it moves a diff or shows the next request.
    pub(crate) fn browse(&mut self, key: &ComposerKey) -> PromptAction {
        let next = *key == ComposerKey::Char('\t') && self.request.queue.is_some();
        if next {
            return PromptAction::Next;
        }
        if self.stage == Stage::Choosing {
            self.scroll.apply(key);
        }
        PromptAction::Edited
    }

    /// Applies one key.
    pub fn apply(&mut self, key: PromptKey) -> PromptAction {
        match (&mut self.stage, key) {
            (Stage::Sent, PromptKey::Key(ComposerKey::Char('\t')))
                if self.request.queue.is_some() =>
            {
                PromptAction::Next
            }
            (Stage::Sent, _) => PromptAction::Edited,
            (Stage::Choosing, PromptKey::Cancel) => PromptAction::Unhandled,
            (Stage::Reason(_), PromptKey::Cancel) => {
                self.stage = Stage::Choosing;
                PromptAction::Edited
            }
            (Stage::Choosing, PromptKey::Key(key)) if self.scroll.apply(&key) => {
                PromptAction::Edited
            }
            (Stage::Choosing, PromptKey::Key(ComposerKey::Char(ch))) => {
                match ch.to_ascii_lowercase() {
                    'a' | 'y' | 'r' if self.request.unseen() => PromptAction::Edited,
                    'a' | 'y' => self.answer(PromptAction::Approve { remember: false }),
                    'r' if self.request.remember.is_some() => {
                        self.answer(PromptAction::Approve { remember: true })
                    }
                    'd' | 'n' => {
                        self.stage = Stage::Reason(Composer::new());
                        PromptAction::Edited
                    }
                    '\t' if self.request.queue.is_some() => PromptAction::Next,
                    'x' if self.request.script.is_some() => self.answer(PromptAction::DenyScript),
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
    pub(crate) fn wanted_rows(&self, width: u16, answers: Answers) -> usize {
        self.layout(width, usize::MAX, answers).0.len()
    }

    fn question(&self) -> String {
        let request = &self.request;
        if matches!(self.stage, Stage::Reason(_)) {
            return format!("deny {}: reason for the model", request.tool);
        }
        let effects = request
            .effects
            .iter()
            .map(|effect| tool_effect(*effect).headline(Case::Lower))
            .collect::<Vec<_>>()
            .join(", ");
        // Spaces stay as they are: they can matter inside an argument.
        let args = match request.shown_proposal() {
            Some(proposal) => proposal.path(),
            None => &request.args_preview,
        };
        let args = sanitize(args).replace('\n', " ");
        format!("allow {} [{effects}]: {args}", request.tool)
    }

    /// The question within `max_rows`, and the notes under it.
    fn head(&self, wrap: WrapWidth, max_rows: usize) -> Vec<Row> {
        let mut rows = prefixed_rows(&self.question(), wrap, RowStyle::Bold, QUESTION);
        let notes = if matches!(self.stage, Stage::Reason(_)) {
            Vec::new()
        } else {
            self.request.notes(wrap)
        };
        // The notes and one hint row stay; a long question says how much of it is cut.
        let kept = max_rows.saturating_sub(1 + notes.len()).max(1);
        if rows.len() > kept {
            let hidden = rows.len() - kept + usize::from(kept > 1);
            if kept > 1 {
                rows.truncate(kept - 1);
                let cut = format!("  … {hidden} more rows; enlarge the terminal to read them");
                rows.push(Row::truncated(&cut, RowStyle::Dim, wrap));
            } else {
                rows.truncate(kept);
            }
        }
        rows.extend(notes.into_iter().take(max_rows.saturating_sub(kept)));
        rows
    }

    fn hints(&self, wrap: WrapWidth, answers: Answers) -> Vec<Row> {
        let request = &self.request;
        let hint = match &self.stage {
            Stage::Choosing => {
                let approves = !request.unseen();
                let mut hint = String::from(if approves {
                    "a approve   d deny"
                } else {
                    "d deny"
                });
                if let Some(rule) = request.remember.as_ref().filter(|_| approves) {
                    hint.push_str(&format!("   r approve and remember {rule}"));
                }
                if request.queue.is_some() {
                    let next = next_approval().to_lowercase();
                    hint.push_str(&format!("   Tab {next}"));
                }
                if request.script.is_some() {
                    let all = deny_all().to_lowercase();
                    hint.push_str(&format!("   x {all}"));
                }
                hint.push_str("   Esc stop");
                answers.mark(hint)
            }
            Stage::Reason(_) => String::from("Enter deny   Esc back"),
            Stage::Sent => String::from("answer sent"),
        };
        prefixed_rows(&hint, wrap, RowStyle::Dim, HINT)
    }

    /// Rows left for the diff between the question and the hints.
    fn diff_room(&self, width: u16, max_rows: usize, answers: Answers) -> usize {
        let wrap = WrapWidth::Columns(width);
        max_rows
            .saturating_sub(self.head(wrap, max_rows).len())
            .saturating_sub(self.hints(wrap, answers).len())
    }

    /// Rows within `max_rows` (at least one) and the cursor, when the reason
    /// editor shows one. The question row is kept, then the hints; a diff gets what is left.
    pub(crate) fn layout(
        &self,
        width: u16,
        max_rows: usize,
        answers: Answers,
    ) -> (Vec<Row>, Option<(usize, usize)>) {
        let wrap = WrapWidth::Columns(width);
        let request = &self.request;
        if max_rows == 1 && matches!(self.stage, Stage::Choosing) && request.unseen() {
            let text = format!("? {}", reading_change());
            return (vec![Row::truncated(&text, RowStyle::Bold, wrap)], None);
        }
        let mut rows = self.head(wrap, max_rows);
        let mut cursor = None;
        if let Stage::Reason(editor) = &self.stage {
            let left = max_rows.saturating_sub(rows.len());
            let editor_rows = left.saturating_sub(1).max(usize::from(left > 0));
            if editor_rows > 0 {
                let (input, (row, column)) = editor.layout(width, editor_rows);
                cursor = Some((rows.len() + row, column));
                rows.extend(input);
            }
        } else if let Some(diff) = request.shown_proposal().and_then(Proposal::diff) {
            let room = self.diff_room(width, max_rows, answers);
            rows.extend(change::rows(diff, self.scroll, wrap, room));
        }
        let left = max_rows.saturating_sub(rows.len());
        let mut hints = self.hints(wrap, answers);
        hints.truncate(left);
        rows.extend(hints);
        if rows.is_empty() {
            let text = format!("? {}", request.tool);
            rows.push(Row::truncated(&text, RowStyle::Bold, wrap));
        }
        (rows, cursor)
    }
}
