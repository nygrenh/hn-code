//! Script and child rows, their pages and approval arguments to wire DTOs.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use event_records::{self as records, ArgsContent, ToolOrigin, ToolSubject};
use master_runtime::ArgsRead;
use protocol::{
    CaptureLossW, CaptureStateW, CaptureW, ChildCursorW, ChildDigestW, ChildGroupCountsW,
    ChildGroupW, ChildrenPage, Effects, FileCountsW, NotableChildW, OpenScriptPage, OpenScriptW,
    ScriptCallW, ScriptCursorW, ScriptsPage, ToolArgs, ToolArgsOf, ToolOriginW, ToolStatusW,
    ToolSubjectW, WireBytes, WireDigest, WireEventHash,
};
use session::{ChildPage, OpenChildren, ScriptPage, ToolCallRecord};

use super::{detail::blob_ref, truncate};

pub(crate) fn tool_args(of: ToolArgsOf, read: ArgsRead) -> ToolArgs {
    ToolArgs {
        of,
        digest: WireDigest::from_bytes(read.digest.into_bytes()),
        offset: read.offset,
        total_size: read.total_size,
        data: WireBytes::new(read.data),
    }
}

pub(crate) fn children_page(page: &ChildPage) -> ChildrenPage {
    ChildrenPage {
        head_seq: page.head.seq().get(),
        head_hash: WireEventHash::from_bytes(page.head.hash().into_bytes()),
        total: page.total,
        rows: page.rows.iter().map(row).collect(),
        next: page.next.map(|cursor| ChildCursorW {
            session_id: cursor.session_id,
            parent: cursor.parent,
            high_water: cursor.high_water,
            next_ordinal: cursor.next_ordinal,
        }),
    }
}

pub(crate) fn scripts_page(page: &ScriptPage) -> ScriptsPage {
    ScriptsPage {
        head_seq: page.head.seq().get(),
        head_hash: WireEventHash::from_bytes(page.head.hash().into_bytes()),
        total: page.total,
        rows: page.rows.iter().map(row).collect(),
        next: page.next.map(|cursor| ScriptCursorW {
            session_id: cursor.session_id,
            turn: cursor.turn,
            high_water: cursor.high_water.get(),
            after: cursor.after.map(records::EventSeq::get),
        }),
    }
}

pub(crate) fn open_script(open: Option<&(ToolCallRecord, OpenChildren)>) -> OpenScriptPage {
    OpenScriptPage {
        open: open.map(|(script, children)| {
            Box::new(OpenScriptW {
                head_seq: children.head.seq().get(),
                head_hash: WireEventHash::from_bytes(children.head.hash().into_bytes()),
                script: row(script),
                total: children.total,
                rows: children.rows.iter().map(row).collect(),
            })
        }),
    }
}

fn row(record: &ToolCallRecord) -> ScriptCallW {
    let (preview, args) = match &record.args {
        ArgsContent::Inline(text) => (text.as_str(), None),
        ArgsContent::Blob { blob, preview } => (preview.as_str(), Some(blob_ref(blob))),
    };
    ScriptCallW {
        call_id: record.tool_call_id,
        turn_id: record.turn_id,
        round: record.round,
        origin: origin(&record.origin),
        tool: record.tool_name.as_str().to_owned(),
        subject: subject(&record.subject),
        args_digest: WireDigest::from_bytes(record.args_digest.into_bytes()),
        args_size: record.args_size,
        args_preview: truncate(preview, protocol::MAX_PREVIEW),
        args,
        started: record.started_seq.is_some(),
        status: record.status.map(|status| ToolStatusW::new(status.code())),
        exit_code: record.exit_code,
        duration_ms: record.duration_ms,
        partial_effects: match record.partial_effects {
            work_queue::Effects::None => Effects::NONE,
            work_queue::Effects::Possible => Effects::POSSIBLE,
        },
        capture: record.capture.as_ref().map(capture),
        output: record.output.as_ref().map(blob_ref),
        diff: record.diff.as_ref().map(|diff| blob_ref(&diff.blob)),
        summary: record
            .summary
            .as_ref()
            .map(|summary| summary.as_str().to_owned()),
        // The digest is final only once the parent completed.
        child_digest: record
            .child_digest
            .as_ref()
            .filter(|_| record.status.is_some())
            .map(digest),
        requested_seq: record.requested_seq.get(),
    }
}

fn origin(origin: &ToolOrigin) -> ToolOriginW {
    match origin {
        ToolOrigin::Model {
            provider_call_id,
            ordinal,
        } => ToolOriginW::Model {
            provider_call_id: provider_call_id.as_str().to_owned(),
            ordinal: *ordinal,
        },
        ToolOrigin::Script {
            parent,
            ordinal,
            line_hint,
        } => ToolOriginW::Script {
            parent: *parent,
            ordinal: *ordinal,
            line_hint: *line_hint,
        },
    }
}

fn subject(subject: &ToolSubject) -> ToolSubjectW {
    match subject {
        ToolSubject::Refusal => ToolSubjectW::Refusal,
        ToolSubject::Delegated { short_description } => ToolSubjectW::Delegated {
            short_description: short_description.as_str().to_owned(),
        },
        ToolSubject::Paths { paths, omitted } => ToolSubjectW::Paths {
            paths: paths.iter().map(|path| path.as_str().to_owned()).collect(),
            omitted: *omitted,
        },
        ToolSubject::Argv { words, omitted } => ToolSubjectW::Argv {
            words: words.iter().map(|word| word.as_str().to_owned()).collect(),
            omitted: *omitted,
        },
        ToolSubject::OpaqueCommand {
            text,
            omitted_bytes,
        } => ToolSubjectW::OpaqueCommand {
            text: text.as_str().to_owned(),
            omitted_bytes: *omitted_bytes,
        },
        ToolSubject::Other(other) => ToolSubjectW::Other(other.as_str().to_owned()),
    }
}

fn capture(capture: &records::ToolCapture) -> CaptureW {
    CaptureW {
        state: match capture.state {
            records::CaptureState::Complete => CaptureStateW::Complete,
            records::CaptureState::Capped => CaptureStateW::Capped,
            records::CaptureState::Incomplete => CaptureStateW::Incomplete,
            records::CaptureState::Missing => CaptureStateW::Missing,
        },
        retained_start: capture.retained_start,
        retained_bytes: capture.retained_bytes,
        total_bytes: capture.total_bytes,
        loss: capture.loss.map(|loss| match loss {
            records::CaptureLoss::Limit => CaptureLossW::Limit,
            records::CaptureLoss::Interrupted => CaptureLossW::Interrupted,
            records::CaptureLoss::Unavailable => CaptureLossW::Unavailable,
        }),
        inline: capture
            .inline
            .as_ref()
            .map(|inline| inline.as_str().to_owned()),
    }
}

fn digest(digest: &records::ChildDigest) -> ChildDigestW {
    ChildDigestW {
        total: digest.total,
        started: digest.started,
        // Indexed by status code minus one, as the group counters are.
        statuses: [
            digest.ok,
            digest.error,
            digest.timed_out,
            digest.cancelled,
            digest.interrupted,
            digest.not_permitted,
            digest.denied,
            digest.approval_timed_out,
            digest.workspace_busy,
            digest.resource_busy,
            digest.environment_changed,
        ],
        peak_open: digest.peak_open,
        undelivered: digest.undelivered,
        unconsumed_reads: digest.unconsumed_reads,
        unreleased_effects: digest.unreleased_effects,
        world_changing_started: digest.world_changing_started,
        partial_effects: Effects::new(digest.partial_effects.code()),
        groups: digest.groups.map(|group| ChildGroupCountsW {
            admitted: group.admitted,
            started: group.started,
            statuses: group.statuses,
            nonzero_exit: group.nonzero_exit,
        }),
        notable: digest.notable.iter().map(notable).collect(),
        notable_omitted: digest.notable_omitted,
        nonzero_exit: digest.nonzero_exit,
        unreleased_first_names: digest
            .unreleased_first_names
            .iter()
            .map(|name| name.as_str().to_owned())
            .collect(),
        files: FileCountsW {
            files_read: digest.files.files_read,
            bytes_read: digest.files.bytes_read,
            listings: digest.files.listings,
            scratch_writes: digest.files.scratch_writes,
            scratch_bytes: digest.files.scratch_bytes,
        },
    }
}

fn notable(child: &records::NotableChild) -> NotableChildW {
    NotableChildW {
        id: child.id,
        ordinal: child.ordinal,
        group: match child.group {
            records::ChildGroup::ReadFile => ChildGroupW::ReadFile,
            records::ChildGroup::Search => ChildGroupW::Search,
            records::ChildGroup::Edit => ChildGroupW::Edit,
            records::ChildGroup::Write => ChildGroupW::Write,
            records::ChildGroup::RunCommand => ChildGroupW::RunCommand,
            records::ChildGroup::Other => ChildGroupW::Other,
        },
        status: ToolStatusW::new(child.status.code()),
        exit_code: child.exit_code,
        partial_effects: Effects::new(child.partial_effects.code()),
    }
}
