//! A script call: one row, its calls in flight, their approvals, and its history when open.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::sync::Arc;

use client_present::ToolKind;
use client_state::view::{
    ChildCursor, Fetch, IntentReply, ScriptPageView, ScriptRowView, ToolCallState, ToolCallView,
    ToolResultView, ToolStatus, TurnView,
};
use iced::widget::{Space, column, container, row};
use iced::{Center, Element, Fill};

use crate::app::{Message, layers::gate};
use crate::approvals::{ApprovalMsg, CallKey};
use crate::icons::{Icon, icon};
use crate::theme::{self, IconSize, Radius, Type};
use crate::ui::{
    Action, ActionKind, ActionState, CodeBlock, Line, Spacing, Tone, ToolResult, ToolRow,
    keyed_column,
};

use super::entries::TranscriptCtx;
use super::keys::{RowId, RowKey};
use super::prepared::{PreparedTurn, RunningChild, ScriptFacts, WaitingChild, tool_output};
use super::tool;

pub(crate) use history::{PAGE_ROWS, ScriptMsg, ScriptsUi};
pub(crate) use source::{ScriptSource, Source};

mod history;
mod source;

fn command(label: &str, message: Message, id: String) -> Action {
    Action::new(label, ActionKind::Ghost, ActionState::Enabled(message)).id(id)
}

/// Time since `started`, whole seconds; it only moves with rebuilds.
fn elapsed(started: client_state::re_exports::Timestamp) -> Option<String> {
    let now = client_state::re_exports::Timestamp::now().ok()?;
    let millis = now.unix_millis().saturating_sub(started.unix_millis());
    let millis = u64::try_from(millis).ok()?;
    Some(match millis / 1_000 {
        seconds @ 0..60 => format!("{seconds}s"),
        _ => client_present::duration(millis),
    })
}

/// The fact at the end of a finished script's row.
fn finished(t: &ToolCallView, r: &ToolResultView) -> ToolResult {
    let (tone, mark) = tool::status_look(r.status);
    let ended = if r.status == ToolStatus::Ok {
        None
    } else {
        client_present::tool_result(ToolKind::Script, r.status, r.exit_code)
            .map(|said| said.headline.into_owned())
    };
    let counts = client_present::script_counts(&t.child_summary, true);
    let took = r.duration_ms.map(client_present::duration);
    ToolResult::Text {
        label: ended
            .into_iter()
            .chain(counts)
            .chain(took)
            .collect::<Vec<_>>()
            .join(", "),
        tone,
        icon: mark,
    }
}

/// The running calls as quiet tags, the rest counted.
fn chips<'a>(cx: TranscriptCtx<'a>, facts: &ScriptFacts) -> Option<Element<'a, Message>> {
    if facts.running.is_empty() {
        return None;
    }
    let l = cx.look;
    let p = l.pal;
    crate::perf::count(|c| c.script_rows += facts.running.len() as u64);
    let chip = |child: &RunningChild| -> Element<'a, Message> {
        container(
            row![
                icon(
                    tool::icon_of(child.kind),
                    l.icon_size(IconSize::Xs),
                    p.muted
                ),
                Line::new(l, child.text.clone())
                    .size(Type::Caption)
                    .color(p.text),
            ]
            .spacing(l.space(Spacing::Xs))
            .align_y(Center),
        )
        .padding([l.space(Spacing::Xxs), l.space(Spacing::Sm)])
        .style(theme::pill(p.active, l.radius(Radius::Sm)))
        .into()
    };
    let more = (facts.more_running > 0).then(|| {
        l.label(
            format!("+{} more", facts.more_running),
            Type::Caption,
            p.muted,
        )
        .into()
    });
    let chips = facts.running.iter().map(chip).chain(more);
    Some(row(chips).spacing(l.space(Spacing::Xs)).wrap().into())
}

/// The waiting approvals: how many, refusing them all, and a few cards at a time.
fn approvals<'a>(
    cx: TranscriptCtx<'a>,
    turn: &'a TurnView,
    script: CallKey,
    waiting: &[WaitingChild],
    source: Option<&ScriptSource>,
) -> Option<Element<'a, Message>> {
    if waiting.is_empty() {
        return None;
    }
    let l = cx.look;
    let p = l.pal;
    let seqs: Vec<u64> = waiting.iter().map(|child| child.seq).collect();
    let window = cx.approvals.window(script, &seqs);
    let name = |what: &str| format!("script-{what}:{}:{}", script.0.id(), script.1);
    let count = u32::try_from(waiting.len()).unwrap_or(u32::MAX);
    let mut head = row![
        icon(Icon::Alert, l.icon_size(IconSize::Sm), p.amber),
        Line::new(l, client_present::waiting_for_approval(count))
            .size(Type::Small)
            .color(p.text)
            .width(Fill),
    ]
    .spacing(l.space(Spacing::Sm))
    .align_y(Center);
    if cx.connected && waiting.len() > 1 {
        let deny = Message::Approval(ApprovalMsg::DenyScript(script));
        head = head.push(command(client_present::deny_all(), deny, name("deny")).view(l));
    }
    let cards = waiting
        .get(window.clone())
        .unwrap_or_default()
        .iter()
        .filter_map(|child| {
            let call = turn.tool_call(child.call)?;
            let approval = call.approval.as_ref()?;
            let line = child.line.clone().or_else(|| source?.line(child.hint?));
            let card = tool::approval_card(cx, call, approval, line);
            // Under an open editor only its own card stays usable.
            let editing = cx.layers.approval_editor().map(|(key, _)| *key);
            let usable = editing.map_or(cx.layers.inline().is_none(), |key| {
                key == (cx.session, approval.id)
            });
            Some((child.call, gate(card, usable)))
        });
    let cards = keyed_column(cards.collect::<Vec<_>>()).spacing(l.space(Spacing::Sm));
    let mut body = column![head, cards].spacing(l.space(Spacing::Sm));
    if window.len() < waiting.len() {
        let show = |at: usize| {
            let seq = waiting.get(at).map_or(0, |child| child.seq);
            Message::Approval(ApprovalMsg::ShowFrom(script, seq))
        };
        let earlier = window.start.saturating_sub(window.len().max(1));
        let place = format!("{}–{} of {}", window.start + 1, window.end, waiting.len());
        body = body.push(pager(
            cx,
            place,
            (window.start > 0).then(|| show(earlier)),
            (window.end < waiting.len()).then(|| show(window.end)),
            &name("approvals"),
        ));
    }
    Some(body.into())
}

/// Where a list stands, with the ways back and on that exist.
fn pager<'a>(
    cx: TranscriptCtx<'a>,
    place: String,
    back: Option<Message>,
    on: Option<Message>,
    id: &str,
) -> Element<'a, Message> {
    let l = cx.look;
    let step = |label: &str, message: Option<Message>| {
        message.map(|message| command(label, message, format!("{id}:{label}")).view(l))
    };
    row![
        l.label(place, Type::Caption, l.pal.muted),
        Space::new().width(Fill),
        step("Previous", back),
        step("Next", on),
    ]
    .spacing(l.space(Spacing::Sm))
    .align_y(Center)
    .into()
}

fn history_row<'a>(cx: TranscriptCtx<'a>, child: &ScriptRowView) -> Element<'a, Message> {
    let kind = client_present::tool_kind(&child.tool);
    let subject = client_present::row_line(child);
    let subject = subject.lines().next().unwrap_or_default().to_owned();
    let verb = client_present::tool_verb(kind, child.status.is_some());
    let head = ToolRow::new(tool::icon_of(kind), verb, subject);
    let result = match child.status {
        None if child.started => Some(ToolResult::Running { elapsed: None }),
        None => Some(ToolResult::Text {
            label: "Waiting".into(),
            tone: Tone::Neutral,
            icon: None,
        }),
        Some(status) => client_present::tool_result(kind, status, child.exit_code).map(|said| {
            let (tone, icon) = tool::status_look(status);
            ToolResult::Text {
                label: said.headline.into_owned(),
                tone,
                icon,
            }
        }),
    };
    match result {
        Some(result) => head.result(result).view(cx.look),
        None => head.view(cx.look),
    }
}

/// One page of the script's calls; nothing before the first one.
fn calls<'a>(cx: TranscriptCtx<'a>, t: &ToolCallView) -> Option<Element<'a, Message>> {
    let l = cx.look;
    let p = l.pal;
    let key = (cx.session, t.id);
    let history = cx.scripts.history(key)?;
    if t.child_summary.admitted == 0 {
        return None;
    }
    let remote = cx.model.remote(&history.request());
    let page: Option<&ScriptPageView<ChildCursor>> = match remote.value.as_deref() {
        Some(IntentReply::Children(page)) => Some(page),
        _ => None,
    };
    let mut body = column![].spacing(l.space(Spacing::Xs)).width(Fill);
    if let Some(page) = page {
        let shown = history.rows(page.rows.len());
        let rows = page.rows.get(shown).unwrap_or_default();
        crate::perf::count(|c| c.script_rows += rows.len() as u64);
        let place = rows.first().zip(rows.last()).map(|(first, last)| {
            format!(
                "Calls {}–{} of {}",
                first.ordinal() + 1,
                last.ordinal() + 1,
                page.total
            )
        });
        body = body.push(keyed_column(
            rows.iter()
                .map(|child| (child.call_id, history_row(cx, child)))
                .collect::<Vec<_>>(),
        ));
        let (first, last) = (history.first(), history.last(page));
        if !(first && last) {
            body = body.push(pager(
                cx,
                place.unwrap_or_default(),
                (!first).then_some(Message::Script(ScriptMsg::Newer(key))),
                (!last).then_some(Message::Script(ScriptMsg::Older(key))),
                &format!("script-calls:{}:{}", cx.session.id(), t.id),
            ));
        }
    }
    match &remote.fetch {
        Fetch::Failed(failure) => {
            let retry = Message::Script(ScriptMsg::Retry(key));
            let id = format!("script-retry:{}:{}", cx.session.id(), t.id);
            body = body.push(
                row![
                    l.label(crate::errors::human_failure(failure), Type::Small, p.red),
                    command("Try again", retry, id).view(l),
                ]
                .spacing(l.space(Spacing::Sm))
                .align_y(Center)
                .wrap(),
            );
        }
        Fetch::Idle | Fetch::InFlight if page.is_none() => {
            body = body.push(l.label("Reading the calls…", Type::Small, p.muted));
        }
        Fetch::Idle | Fetch::InFlight => {}
    }
    Some(body.into())
}

/// What opens under the row: the source, what the script returned, then its calls.
fn details<'a>(
    cx: TranscriptCtx<'a>,
    t: &ToolCallView,
    facts: &ScriptFacts,
    prepared: Option<&PreparedTurn>,
) -> Element<'a, Message> {
    let l = cx.look;
    let script = (cx.session, t.id);
    let whole = cx.scripts.source(script);
    let p = l.pal;
    let key = |row| RowKey {
        session: cx.session,
        row,
    };
    let block = |text: Arc<str>, what: &str, row| {
        let id = format!("script-{what}:{}:{}", cx.session.id(), t.id);
        let row = key(row);
        CodeBlock::new(l, text, id).fold(cx.toggled.contains(&row), Message::ToggleRow(row))
    };
    let mut body = column![].spacing(l.space(Spacing::Sm)).width(Fill);
    let ready = whole.and_then(Source::ready);
    if facts.cut && ready.is_none() {
        body = body.push(match whole {
            Some(Source::Failed) => {
                let again = Message::Script(ScriptMsg::ReadSource(script));
                let id = format!("script-source-retry:{}:{}", cx.session.id(), t.id);
                row![
                    l.label(client_present::source_unavailable(), Type::Small, p.red),
                    command("Try again", again, id).view(l),
                ]
                .spacing(l.space(Spacing::Sm))
                .align_y(Center)
                .wrap()
                .into()
            }
            Some(_) => l
                .label(client_present::fetching_source(), Type::Caption, p.muted)
                .into(),
            None => {
                Element::from(l.label(client_present::incomplete_source(), Type::Caption, p.muted))
            }
        });
    }
    body = body.push(
        block(
            ready.map_or_else(
                || Arc::clone(&facts.source),
                |whole| Arc::clone(&whole.text),
            ),
            "source",
            RowId::ScriptSource(t.id),
        )
        .language(Some("python".into())),
    );
    if let ToolCallState::Completed(result) = &t.state {
        let text = tool_output(result);
        if !text.is_empty() {
            let text = prepared
                .and_then(|turn| turn.output(t.id))
                .map_or_else(|| Arc::from(text), Arc::clone);
            body = body.push(block(text, "output", RowId::ToolMore(t.id)));
        }
        let files = result.child_digest.as_ref();
        if let Some(files) = files.and_then(client_present::file_counts) {
            body = body.push(crate::ui::para(l, files, Type::Small, p.muted));
        }
    }
    body.push(calls(cx, t)).into()
}

/// A script call of the model.
pub(super) fn view<'a>(
    cx: TranscriptCtx<'a>,
    prepared: Option<&PreparedTurn>,
    turn: &'a TurnView,
    t: &'a ToolCallView,
) -> Element<'a, Message> {
    let l = cx.look;
    let p = l.pal;
    let facts = prepared
        .and_then(|turn| turn.script(t.id))
        .map_or_else(|| Arc::new(ScriptFacts::of(turn, t)), Arc::clone);
    let source = cx
        .scripts
        .source((cx.session, t.id))
        .and_then(Source::ready);
    let toggle = RowKey {
        session: cx.session,
        row: RowId::Tool(t.id),
    };
    let done = matches!(t.state, ToolCallState::Completed(_));
    let open = cx.toggled.contains(&toggle);
    let mut head = ToolRow::new(
        tool::icon_of(ToolKind::Script),
        client_present::tool_verb(ToolKind::Script, done),
        source.map_or_else(|| facts.title.clone(), |source| source.title.clone()),
    )
    .disclosure(open, Message::ToggleRow(toggle));
    head = match &t.state {
        ToolCallState::Requested => head,
        ToolCallState::Running { started_at, .. } => head.result(ToolResult::Running {
            elapsed: elapsed(*started_at),
        }),
        ToolCallState::Completed(result) => head.result(finished(t, result)),
    };
    let usable = cx.layers.inline().is_none();
    let mut under = column![].spacing(l.space(Spacing::Sm)).width(Fill);
    let mut any = false;
    if !done {
        let counts = client_present::script_counts(&t.child_summary, false).join(", ");
        let latest = client_present::latest_child(&t.child_summary);
        let said = [Some(counts), latest].into_iter().flatten();
        let said = crate::errors::sentences(said.filter(|part| !part.is_empty()));
        if !said.is_empty() {
            any = true;
            under = under.push(Line::new(l, said).size(Type::Small).color(p.muted));
        }
        let queue = cx.model.queues.get(&cx.session);
        if queue.is_some_and(|queue| queue.steer_waits()) {
            any = true;
            under = under.push(l.label(client_present::steer_pending(), Type::Small, p.amber));
        }
        if let Some(chips) = chips(cx, &facts) {
            any = true;
            under = under.push(chips);
        }
        if let Some(cards) = approvals(cx, turn, (cx.session, t.id), &facts.waiting, source) {
            any = true;
            under = under.push(cards);
        }
    }
    if open {
        any = true;
        under = under.push(gate(details(cx, t, &facts, prepared), usable));
    }
    let head = gate(head.view(l), usable);
    if !any {
        return head;
    }
    column![
        head,
        container(under).padding(iced::padding::left(l.space(Spacing::Xl)))
    ]
    .spacing(l.space(Spacing::Xs))
    .into()
}
