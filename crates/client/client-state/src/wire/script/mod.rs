//! Converts bounded history pages into client read views.
use crate::prelude::*;

use super::inbound::blob_ref;
use crate::view::{ChildCursor, Effects, ScriptCursor, ScriptPageView, ScriptRowView, ToolStatus};
use event_records::{self as records, BoundedText, BoundedVec};
use protocol::{self as wire, ScriptCallW};

fn invalid(source: records::Error) -> Error {
    client_state_err!(
        Invalid {
            field: "script row"
        },
        "invalid script row",
        source
    )
}

fn texts<const BYTES: usize, const COUNT: usize>(
    values: Vec<String>,
) -> Result<BoundedVec<BoundedText<BYTES>, COUNT>, Error> {
    let values = values
        .into_iter()
        .map(|value| BoundedText::new(&value).map_err(invalid))
        .collect::<Result<Vec<_>, _>>()?;
    BoundedVec::new(values).map_err(invalid)
}

fn group(value: wire::ChildGroupW) -> records::ChildGroup {
    match value {
        wire::ChildGroupW::ReadFile => records::ChildGroup::ReadFile,
        wire::ChildGroupW::Search => records::ChildGroup::Search,
        wire::ChildGroupW::Edit => records::ChildGroup::Edit,
        wire::ChildGroupW::Write => records::ChildGroup::Write,
        wire::ChildGroupW::RunCommand => records::ChildGroup::RunCommand,
        wire::ChildGroupW::Other => records::ChildGroup::Other,
    }
}

fn digest(value: wire::ChildDigestW) -> Result<records::ChildDigest, Error> {
    let [
        ok,
        error,
        timed_out,
        cancelled,
        interrupted,
        not_permitted,
        denied,
        approval_timed_out,
        workspace_busy,
        resource_busy,
        environment_changed,
    ] = value.statuses;
    let notable = value
        .notable
        .into_iter()
        .map(|entry| records::NotableChild {
            id: entry.id,
            ordinal: entry.ordinal,
            group: group(entry.group),
            status: records::ToolStatus::from_code(entry.status.get()),
            exit_code: entry.exit_code,
            partial_effects: records::Effects::from_code(entry.partial_effects.get()),
        })
        .collect();
    Ok(records::ChildDigest {
        total: value.total,
        started: value.started,
        ok,
        error,
        timed_out,
        cancelled,
        interrupted,
        not_permitted,
        denied,
        approval_timed_out,
        workspace_busy,
        resource_busy,
        environment_changed,
        peak_open: value.peak_open,
        undelivered: value.undelivered,
        unconsumed_reads: value.unconsumed_reads,
        unreleased_effects: value.unreleased_effects,
        world_changing_started: value.world_changing_started,
        partial_effects: records::Effects::from_code(value.partial_effects.get()),
        groups: value.groups.map(|group| records::ChildGroupCounts {
            admitted: group.admitted,
            started: group.started,
            statuses: group.statuses,
            nonzero_exit: group.nonzero_exit,
        }),
        notable: BoundedVec::new(notable).map_err(invalid)?,
        notable_omitted: value.notable_omitted,
        nonzero_exit: value.nonzero_exit,
        unreleased_first_names: texts(value.unreleased_first_names)?,
        files: records::FileCounts {
            files_read: value.files.files_read,
            bytes_read: value.files.bytes_read,
            listings: value.files.listings,
            scratch_writes: value.files.scratch_writes,
            scratch_bytes: value.files.scratch_bytes,
        },
    })
}

fn capture(value: wire::CaptureW) -> Result<records::ToolCapture, Error> {
    Ok(records::ToolCapture {
        state: match value.state {
            wire::CaptureStateW::Complete => records::CaptureState::Complete,
            wire::CaptureStateW::Capped => records::CaptureState::Capped,
            wire::CaptureStateW::Incomplete => records::CaptureState::Incomplete,
            wire::CaptureStateW::Missing => records::CaptureState::Missing,
        },
        retained_start: value.retained_start,
        retained_bytes: value.retained_bytes,
        total_bytes: value.total_bytes,
        loss: value.loss.map(|loss| match loss {
            wire::CaptureLossW::Limit => records::CaptureLoss::Limit,
            wire::CaptureLossW::Interrupted => records::CaptureLoss::Interrupted,
            wire::CaptureLossW::Unavailable => records::CaptureLoss::Unavailable,
        }),
        inline: value
            .inline
            .map(|value| BoundedText::new(&value).map_err(invalid))
            .transpose()?,
    })
}

fn row(value: ScriptCallW) -> Result<ScriptRowView, Error> {
    let origin = match value.origin {
        wire::ToolOriginW::Model {
            provider_call_id,
            ordinal,
        } => records::ToolOrigin::Model {
            provider_call_id: BoundedText::new(&provider_call_id).map_err(invalid)?,
            ordinal,
        },
        wire::ToolOriginW::Script {
            parent,
            ordinal,
            line_hint,
        } => records::ToolOrigin::Script {
            parent,
            ordinal,
            line_hint,
        },
    };
    let subject = match value.subject {
        wire::ToolSubjectW::Refusal => records::ToolSubject::Refusal,
        wire::ToolSubjectW::Delegated { short_description } => records::ToolSubject::Delegated {
            short_description: BoundedText::new(short_description).map_err(invalid)?,
        },
        wire::ToolSubjectW::Paths { paths, omitted } => records::ToolSubject::Paths {
            paths: texts(paths)?,
            omitted,
        },
        wire::ToolSubjectW::Argv { words, omitted } => records::ToolSubject::Argv {
            words: texts(words)?,
            omitted,
        },
        wire::ToolSubjectW::OpaqueCommand {
            text,
            omitted_bytes,
        } => records::ToolSubject::OpaqueCommand {
            text: BoundedText::new(&text).map_err(invalid)?,
            omitted_bytes,
        },
        wire::ToolSubjectW::Other(value) => {
            records::ToolSubject::Other(BoundedText::new(&value).map_err(invalid)?)
        }
    };
    Ok(ScriptRowView {
        call_id: value.call_id,
        turn_id: value.turn_id,
        round: value.round,
        origin,
        tool: value.tool,
        subject,
        args_digest: records::re_exports::BlobDigest::from_bytes(value.args_digest.into_bytes()),
        args_size: value.args_size,
        args_preview: value.args_preview,
        args: value.args.map(blob_ref),
        started: value.started,
        status: value
            .status
            .map(|status| ToolStatus::from_code(status.get())),
        exit_code: value.exit_code,
        duration_ms: value.duration_ms,
        partial_effects: Effects::from_code(value.partial_effects.get()),
        capture: value.capture.map(capture).transpose()?,
        output: value.output.map(blob_ref),
        diff: value.diff.map(blob_ref),
        summary: value.summary,
        child_digest: value.child_digest.map(digest).transpose()?,
        requested_seq: value.requested_seq,
    })
}

pub(super) fn children(page: wire::ChildrenPage) -> Result<ScriptPageView<ChildCursor>, Error> {
    Ok(ScriptPageView {
        head_seq: page.head_seq,
        head_hash: event_log::EventHash::from_bytes(page.head_hash.into_bytes()),
        total: page.total,
        rows: page.rows.into_iter().map(row).collect::<Result<_, _>>()?,
        next: page.next.map(|cursor| ChildCursor {
            high_water: cursor.high_water,
            next_ordinal: cursor.next_ordinal,
        }),
    })
}

/// The running script, its open children and how many of those were left out.
pub(crate) fn open(open: wire::OpenScriptW) -> Result<OpenScript, Error> {
    let omitted = usize::try_from(open.total)
        .unwrap_or(usize::MAX)
        .saturating_sub(open.rows.len());
    Ok(OpenScript {
        head_seq: open.head_seq,
        script: row(open.script)?,
        children: open.rows.into_iter().map(row).collect::<Result<_, _>>()?,
        omitted,
    })
}

/// What runs beyond the verified head.
#[derive(Debug)]
pub(crate) struct OpenScript {
    pub(crate) head_seq: u64,
    pub(crate) script: ScriptRowView,
    pub(crate) children: Vec<ScriptRowView>,
    pub(crate) omitted: usize,
}

pub(super) fn scripts(page: wire::ScriptsPage) -> Result<ScriptPageView<ScriptCursor>, Error> {
    Ok(ScriptPageView {
        head_seq: page.head_seq,
        head_hash: event_log::EventHash::from_bytes(page.head_hash.into_bytes()),
        total: page.total,
        rows: page.rows.into_iter().map(row).collect::<Result<_, _>>()?,
        next: page.next.map(|cursor| ScriptCursor {
            high_water: cursor.high_water,
            after: cursor.after,
        }),
    })
}
