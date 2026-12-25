//! The render thread: sole owner of the inline terminal and its composer.
//! It applies keys and views in batches and draws once per batch.
use crate::prelude::*;

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

use client_present::{ChoiceCard, ChoiceStep, PlanChoice};
use client_state::re_exports::{ApprovalId, ItemId, ProfileId, SummaryChoiceId, TurnId};
use client_state::view::{
    AllowRule, ApprovalDecision, ConflictResolution, Delivery, IntentId, QueueView, SessionView,
    SummaryWriter,
};
use id_base::PlanId;
use tokio::sync::{mpsc, oneshot};
use tui_inline::{
    ApprovalRequest, CallsAction, CallsPanel, ChoicePrompt, ComposerAction, ComposerKey,
    InlineTerminal, PlanAction, PlanPrompt, PlanRequest, PromptAction, PromptKey, QueueAction,
    QueuePanel, TermSize, TerminalBackend,
};

use super::history::{branch_target, last_message, regenerate_target};

/// The approval the prompt shows, with the rule approve-and-remember adds.
#[derive(Clone, Debug)]
pub(crate) struct PendingApproval {
    pub(crate) request: ApprovalRequest,
    pub(crate) rule: Option<AllowRule>,
}

/// The question which model writes a summary.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct QuestionShown {
    pub(crate) card: ChoiceCard,
    /// The device that answered it, when it is not this one.
    pub(crate) other: Option<String>,
}

/// What the event loop tells the render thread.
#[derive(Debug)]
pub(crate) enum RenderMsg {
    Key(ComposerKey),
    Submit(Delivery),
    /// Esc: leaves the deny reason editor or the queue panel, else stops the running turn.
    Escape,
    Interrupt,
    Eof,
    View(Option<Arc<SessionView>>),
    /// The followed queue, if loaded.
    Queue(Option<Arc<QueueView>>),
    /// The approval to prompt for, if any.
    Approval(Option<PendingApproval>),
    /// The plan to ask about, if any.
    Plan(Option<PlanRequest>),
    /// The question which model writes a summary, if one waits.
    Choice(Option<Box<QuestionShown>>),
    /// Moves the keys to the plan's question.
    FocusPlan,
    Status(Option<String>),
    Notice(String),
    /// Ring the terminal bell, unless turned off.
    Bell,
    Resize(TermSize),
    /// Erase the live region before the process stops; answered when done.
    Suspend(oneshot::Sender<()>),
    /// Moves the keys to the queue panel or back.
    ToggleQueue,
    /// The calls panel, while open.
    Calls(Option<CallsPanel>),
    /// Switches the newest fork to an earlier (`false`) or later sibling.
    Branch(bool),
    /// Regenerates the last turn.
    Regenerate,
    /// Loads the last turn's message for edit-and-resend.
    EditLast,
    /// A change of ours lost a revision race: ask rebase or discard.
    Conflict(IntentId, String),
    /// The change no longer waits for an answer.
    ConflictSettled(IntentId),
    /// The time of [`UiEvent::WakeAt`] came.
    Wake,
}

/// What the render thread tells the event loop.
#[derive(Debug)]
pub(crate) enum UiEvent {
    Submitted {
        text: String,
        delivery: Delivery,
    },
    Respond {
        approval: ApprovalId,
        decision: ApprovalDecision,
        remember: Option<AllowRule>,
    },
    /// Answers a plan, as shown with this turn last.
    AnswerPlan {
        plan: PlanId,
        leaf: TurnId,
        choice: PlanChoice,
        note: String,
    },
    /// The user left the question about a plan.
    LeftPlan,
    /// Show the next waiting approval.
    NextApproval,
    /// Deny every waiting call of the script that made this one.
    DenyScript(ApprovalId),
    /// A queue panel edit.
    Queue(QueueAction),
    /// A calls panel key.
    Calls(CallsAction),
    /// Make `leaf` the active branch.
    SwitchBranch(TurnId),
    Regenerate(TurnId),
    EditResend {
        turn: TurnId,
        text: String,
    },
    /// Chooses who writes the summary that `choice` asks about.
    AnswerChoice {
        choice: SummaryChoiceId,
        writer: SummaryWriter,
    },
    /// Has this profile answer the waiting message, which then needs no summary.
    UseOldModel {
        item: ItemId,
        profile: ProfileId,
    },
    /// Takes the request back that waits for an answer.
    RemoveRequest(ItemId),
    /// Reads again what each answer means.
    RereadChoice,
    Resolve {
        intent: IntentId,
        resolution: ConflictResolution,
    },
    Notice(String),
    /// Send [`RenderMsg::Wake`] then, so that a question shows that its keys count.
    WakeAt(Instant),
    Stop,
    Quit,
}

/// What the next draw shows, beyond what the terminal itself holds.
#[derive(Debug, Default)]
pub(crate) struct Shown {
    view: Option<Arc<SessionView>>,
    approval: Option<PendingApproval>,
    /// The turn whose message the composer holds for edit-and-resend.
    editing: Option<TurnId>,
    /// Conflicted changes waiting for an answer, oldest first.
    conflicts: VecDeque<(IntentId, String)>,
    /// Asked in the same place while no conflict waits.
    question: Option<Box<QuestionShown>>,
    /// Set by a suspend; the resize sent on resume clears it.
    suspended: bool,
    /// A wake is on its way.
    waking: bool,
}

/// Runs until `messages` closes or the user quits, then erases the live region.
///
/// # Errors
///
/// [`ErrorKind::Terminal`] when the terminal cannot be written.
pub(crate) fn render_loop<B: TerminalBackend>(
    mut terminal: InlineTerminal<B>,
    mut messages: mpsc::Receiver<RenderMsg>,
    events: &mpsc::Sender<UiEvent>,
) -> Result<(), Error> {
    let mut shown = Shown::default();
    draw(&mut terminal, &shown)?;
    while let Some(first) = messages.blocking_recv() {
        let mut next = Some(first);
        while let Some(message) = next {
            if let Some(event) = apply(&mut terminal, &mut shown, message)? {
                let quit = matches!(event, UiEvent::Quit);
                // A gone event loop is shutting down anyway.
                match events.blocking_send(event) {
                    Ok(()) | Err(_) => {}
                }
                if quit {
                    // History that became final in this batch still reaches scrollback.
                    if !shown.suspended {
                        draw(&mut terminal, &shown)?;
                    }
                    return finish(terminal);
                }
            }
            next = messages.try_recv().ok();
        }
        if !shown.suspended {
            draw(&mut terminal, &shown)?;
        }
        if !shown.waking
            && let Some(at) = terminal.opens_at()
        {
            shown.waking = true;
            match events.blocking_send(UiEvent::WakeAt(at)) {
                Ok(()) | Err(_) => {}
            }
        }
    }
    finish(terminal)
}

fn draw<B: TerminalBackend>(terminal: &mut InlineTerminal<B>, shown: &Shown) -> Result<(), Error> {
    terminal
        .draw(shown.view.as_deref())
        .map_err(|error| Error::terminal("the terminal cannot be drawn", error))
}

fn finish<B: TerminalBackend>(terminal: InlineTerminal<B>) -> Result<(), Error> {
    terminal
        .finish()
        .map_err(|error| Error::terminal("the terminal cannot be restored", error))
}

/// The answer a prompt key chose, if any.
fn answer(shown: &Shown, action: PromptAction) -> Option<UiEvent> {
    let pending = shown.approval.as_ref()?;
    let approval = pending.request.approval();
    match action {
        PromptAction::Approve { remember } => Some(UiEvent::Respond {
            approval,
            decision: ApprovalDecision::Approve,
            remember: remember.then(|| pending.rule.clone()).flatten(),
        }),
        PromptAction::Deny { reason } => Some(UiEvent::Respond {
            approval,
            decision: ApprovalDecision::Deny { reason },
            remember: None,
        }),
        PromptAction::Next => Some(UiEvent::NextApproval),
        PromptAction::DenyScript => Some(UiEvent::DenyScript(approval)),
        _ => None,
    }
}

/// Whether a plan's question has the keys.
fn planning<B: TerminalBackend>(terminal: &InlineTerminal<B>) -> bool {
    terminal.prompt().is_none()
        && terminal.choice().is_none()
        && terminal.plan().is_some_and(PlanPrompt::focused)
}

fn queue_focused<B: TerminalBackend>(terminal: &InlineTerminal<B>) -> bool {
    terminal.queue().is_some_and(QueuePanel::focused)
}

fn plan_event<B: TerminalBackend>(
    terminal: &InlineTerminal<B>,
    action: PlanAction,
) -> Option<UiEvent> {
    let request = terminal.plan()?.request();
    match action {
        PlanAction::Answer { choice, note } => Some(UiEvent::AnswerPlan {
            plan: request.plan(),
            leaf: request.leaf(),
            choice,
            note,
        }),
        PlanAction::Leave => Some(UiEvent::LeftPlan),
        _ => None,
    }
}

/// Shows the oldest waiting conflict, else the question which model writes a summary.
fn show_choice<B: TerminalBackend>(terminal: &mut InlineTerminal<B>, shown: &Shown) {
    let conflict = shown.conflicts.front().map(|(_, text)| {
        ChoicePrompt::new(text)
            .with_choice('r', "rebase on the current item")
            .with_choice('d', "discard the change")
    });
    let question = || shown.question.as_deref().map(question_prompt);
    terminal.set_choice(conflict.or_else(question));
}

const fn writer_key(writer: SummaryWriter) -> char {
    match writer {
        SummaryWriter::Old => 'o',
        SummaryWriter::New | SummaryWriter::Unknown(_) => 'n',
    }
}

/// The question with a key for everything that can be done about it now.
pub(crate) fn question_prompt(shown: &QuestionShown) -> ChoicePrompt {
    let QuestionShown { card, other } = shown;
    let detail = crate::output::choice_text(card, other.as_deref());
    let mut prompt = ChoicePrompt::new(&card.title()).with_detail(&detail.join("\n"));
    for answer in card.answers().iter().filter(|answer| answer.usable) {
        prompt = prompt.with_choice(writer_key(answer.writer), &answer.label);
    }
    if let Some((_, label)) = card.old_model_instead() {
        prompt = prompt.with_choice('k', &lower(&label));
    }
    if card.removable() {
        prompt = prompt.with_choice('d', &lower(card.remove_label()));
    }
    if card.rereadable() {
        prompt = prompt.with_choice('r', &lower(client_present::choice_reread()));
    }
    prompt
}

fn lower(label: &str) -> String {
    client_present::Case::Lower.apply(label)
}

/// What `key` does about the question; an answer cannot be given twice.
fn question_event<B: TerminalBackend>(
    terminal: &mut InlineTerminal<B>,
    shown: &mut Shown,
    key: char,
) -> Option<UiEvent> {
    let card = &mut shown.question.as_mut()?.card;
    let event = match key {
        'd' => UiEvent::RemoveRequest(card.question.as_ref()?.item),
        'k' => UiEvent::UseOldModel {
            item: card.question.as_ref()?.item,
            profile: card.old_model_instead()?.0,
        },
        'r' => UiEvent::RereadChoice,
        _ => {
            let writers = [SummaryWriter::Old, SummaryWriter::New];
            let writer = writers
                .into_iter()
                .find(|writer| writer_key(*writer) == key)?;
            UiEvent::AnswerChoice {
                choice: card.id,
                writer: card.usable(writer)?.writer,
            }
        }
    };
    // Until the event loop knows more.
    match key {
        'r' => card.step = ChoiceStep::Reading,
        'd' => card.removing(),
        'k' => card.changing(),
        _ => card.answering(),
    }
    show_choice(terminal, shown);
    Some(event)
}

/// Where keys go: the approval prompt, then a conflict, then a panel the user opened, then the
/// question which model writes a summary, then a plan the user moved to, then the composer.
fn on_key<B: TerminalBackend>(
    terminal: &mut InlineTerminal<B>,
    shown: &mut Shown,
    key: ComposerKey,
) -> Option<UiEvent> {
    if terminal.prompt().is_some() {
        let action = terminal.prompt_key(PromptKey::Key(key));
        return answer(shown, action);
    }
    let panel = terminal.calls().is_some() || queue_focused(terminal);
    if terminal.choice().is_some() && (!shown.conflicts.is_empty() || !panel) {
        let picked = terminal.choice_key(&key)?;
        let Some((intent, _)) = shown.conflicts.pop_front() else {
            return question_event(terminal, shown, picked);
        };
        let resolution = match picked {
            'r' => ConflictResolution::Rebase,
            _ => ConflictResolution::Discard,
        };
        show_choice(terminal, shown);
        return Some(UiEvent::Resolve { intent, resolution });
    }
    if planning(terminal) {
        let action = terminal.plan_key(PromptKey::Key(key.clone()));
        if action != PlanAction::Unhandled {
            return plan_event(terminal, action);
        }
    } else if key == ComposerKey::Char('\t')
        && terminal.calls().is_none()
        && !queue_focused(terminal)
    {
        // Tab goes to a waiting plan; without one it is text.
        if terminal.focus_plan() {
            return None;
        }
    }
    if terminal.calls().is_some() {
        return CallsPanel::action(&key).map(UiEvent::Calls);
    }
    if let Some(panel) = terminal.queue_mut().filter(|panel| panel.focused()) {
        return match panel.apply(&key) {
            QueueAction::Unhandled | QueueAction::Edited => None,
            action => Some(UiEvent::Queue(action)),
        };
    }
    terminal.composer_mut().apply(key);
    None
}

pub(crate) fn apply<B: TerminalBackend>(
    terminal: &mut InlineTerminal<B>,
    shown: &mut Shown,
    message: RenderMsg,
) -> Result<Option<UiEvent>, Error> {
    let empty = terminal.composer().is_empty();
    let prompting = terminal.prompt().is_some();
    let calls = terminal.calls().is_some();
    let panel_focused = queue_focused(terminal);
    let planning = planning(terminal);
    Ok(match message {
        RenderMsg::Key(key) => on_key(terminal, shown, key),
        RenderMsg::Submit(_) if prompting => {
            let action = terminal.prompt_key(PromptKey::Key(ComposerKey::Submit));
            answer(shown, action)
        }
        RenderMsg::Submit(_) if planning => {
            let action = terminal.plan_key(PromptKey::Key(ComposerKey::Submit));
            plan_event(terminal, action)
        }
        RenderMsg::Submit(_) if calls || panel_focused => None,
        RenderMsg::Submit(_) if terminal.choice().is_some() => {
            // Enter picks nothing, but the keyboard is not quiet.
            terminal.choice_key(&ComposerKey::Submit);
            None
        }
        RenderMsg::Submit(delivery) => match terminal.composer_mut().apply(ComposerKey::Submit) {
            ComposerAction::Submitted(text) => Some(match shown.editing.take() {
                Some(turn) => UiEvent::EditResend { turn, text },
                None => UiEvent::Submitted { text, delivery },
            }),
            _ => None,
        },
        RenderMsg::Escape => match terminal.prompt_key(PromptKey::Cancel) {
            PromptAction::Unhandled if planning => {
                let action = terminal.plan_key(PromptKey::Cancel);
                plan_event(terminal, action)
            }
            PromptAction::Unhandled if calls => Some(UiEvent::Calls(CallsAction::Close)),
            PromptAction::Unhandled if panel_focused => {
                if let Some(panel) = terminal.queue_mut() {
                    panel.set_focused(false);
                }
                None
            }
            PromptAction::Unhandled => Some(UiEvent::Stop),
            _ => None,
        },
        RenderMsg::ToggleQueue => match terminal.queue_mut() {
            Some(panel) if !panel.is_empty() || panel.focused() => {
                panel.set_focused(!panel.focused());
                None
            }
            _ => Some(UiEvent::Notice(String::from("the queue is empty"))),
        },
        RenderMsg::Queue(view) => {
            let focused = terminal.queue().is_some_and(QueuePanel::focused);
            let panel = view.map(|view| {
                let mut panel = terminal.queue().cloned().unwrap_or_default();
                panel.update(&view);
                panel.set_focused(focused && !panel.is_empty());
                panel
            });
            terminal.set_queue(panel);
            None
        }
        RenderMsg::Calls(panel) => {
            terminal.set_calls(panel);
            None
        }
        RenderMsg::Branch(later) => {
            let target = shown
                .view
                .as_deref()
                .and_then(|view| branch_target(view, later));
            Some(target.map_or_else(
                || UiEvent::Notice(String::from("no other response in that direction")),
                UiEvent::SwitchBranch,
            ))
        }
        RenderMsg::Regenerate => {
            let target = shown.view.as_deref().and_then(regenerate_target);
            Some(target.map_or_else(
                || UiEvent::Notice(String::from("no completed response to regenerate")),
                UiEvent::Regenerate,
            ))
        }
        RenderMsg::EditLast => match shown.view.as_deref().and_then(last_message) {
            Some((turn, text)) => {
                terminal.composer_mut().set_text(&text);
                shown.editing = Some(turn);
                Some(UiEvent::Notice(String::from(
                    "editing the last message: Enter resends it on a new conversation path, Ctrl-C cancels",
                )))
            }
            None => Some(UiEvent::Notice(String::from("no message to edit"))),
        },
        RenderMsg::Conflict(intent, text) => {
            if !shown
                .conflicts
                .iter()
                .any(|(waiting, _)| *waiting == intent)
            {
                shown.conflicts.push_back((intent, text));
            }
            show_choice(terminal, shown);
            None
        }
        RenderMsg::ConflictSettled(intent) => {
            shown.conflicts.retain(|(waiting, _)| *waiting != intent);
            show_choice(terminal, shown);
            None
        }
        RenderMsg::Approval(approval) => {
            terminal.set_approval(approval.as_ref().map(|pending| pending.request.clone()));
            shown.approval = approval;
            None
        }
        RenderMsg::Choice(question) => {
            if shown.question != question {
                shown.question = question;
                show_choice(terminal, shown);
            }
            None
        }
        RenderMsg::Plan(request) => {
            terminal.set_plan(request);
            None
        }
        RenderMsg::FocusPlan => {
            terminal.focus_plan();
            None
        }
        RenderMsg::Bell => {
            terminal
                .bell()
                .map_err(|error| Error::terminal("the terminal bell cannot be rung", error))?;
            None
        }
        RenderMsg::Interrupt | RenderMsg::Eof if empty => Some(UiEvent::Quit),
        RenderMsg::Interrupt => {
            terminal.composer_mut().apply(ComposerKey::Clear);
            shown.editing = None;
            None
        }
        RenderMsg::Eof => None,
        RenderMsg::View(next) => {
            shown.view = next;
            None
        }
        RenderMsg::Wake => {
            shown.waking = false;
            None
        }
        RenderMsg::Status(status) => {
            terminal.live_mut().set_status(status);
            None
        }
        RenderMsg::Notice(text) => {
            terminal.notice(&text);
            None
        }
        RenderMsg::Resize(size) => {
            shown.suspended = false;
            terminal.resize(size);
            None
        }
        RenderMsg::Suspend(done) => {
            terminal
                .suspend()
                .map_err(|error| Error::terminal("the terminal cannot be suspended", error))?;
            shown.suspended = true;
            // The waiter may have given up; resuming redraws regardless.
            match done.send(()) {
                Ok(()) | Err(()) => {}
            }
            None
        }
    })
}
