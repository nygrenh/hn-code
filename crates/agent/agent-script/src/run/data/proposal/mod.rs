//! Plans that a script proposes, as text or as a file in scratch.
use crate::prelude::*;

use agent::{
    FileErrorKind, FileForm, FileKind, FilePlace, FileReply, FileRequest, ScriptContext,
    ScriptFiles, ScriptProposals, re_exports::Links,
};
use frame_protocol::{RaisedKind, SafeError};

use super::{Answer, raise, refused};

/// Stands in a listing for bytes of a name that are not UTF-8.
const REPLACEMENT: char = '\u{FFFD}';

/// Stages a plan given as text.
pub(super) fn text(context: &ScriptContext<'_>, title: &str, plan: Option<Value>) -> Answer {
    let proposals = open(context)?;
    let Some(Value::String(plan)) = plan else {
        return Err(raise(
            RaisedKind::Type,
            "the plan must be a string or a Path in SCRATCH",
        ));
    };
    if let Some(files) = context.files()
        && names_scratch(files, &plan)
    {
        return Err(wrong(
            "the plan is only a path; pass a Path to propose the file",
        ));
    }
    stage(proposals, title, &plan)
}

/// Stages the text that the scratch file `path` holds now; later changes do not reach the plan.
pub(super) async fn file(context: &ScriptContext<'_>, title: &str, path: Option<Value>) -> Answer {
    let proposals = open(context)?;
    let (Some(files), Some(Value::String(path))) = (context.files(), path) else {
        return Err(wrong("the plan file cannot be read here"));
    };
    let place = files
        .locate(&path)
        .map_err(|error| wrong(error.text().trim_end_matches('.')))?;
    if matches!(place, FilePlace::Project(_)) {
        return Err(wrong(format!(
            "'{path}' is in the project; write the plan in SCRATCH, or pass its text"
        )));
    }
    let ask = async |request| {
        let reply = files.call(request, context.cancellation().clone()).await;
        reply.map_err(|error| match error.kind() {
            FileErrorKind::NotUtf8 => wrong(format!("'{path}' is not UTF-8 text")),
            FileErrorKind::NotFound if path.contains(REPLACEMENT) => wrong(format!(
                "the name of '{path}' is not UTF-8; rename it first"
            )),
            _ => wrong(error.text().trim_end_matches('.')),
        })
    };
    let stat = ask(FileRequest::Stat {
        place: place.clone(),
        links: Links::Follow,
    })
    .await?;
    if let FileReply::Stat(stat) = stat {
        if stat.kind == FileKind::Folder {
            return Err(wrong(format!("'{path}' is a folder; pass a file")));
        }
        // Known before the read, which may be of a much larger file.
        let limit = proposals.max_plan_bytes();
        if stat.size > limit as u64 {
            return Err(wrong(format!(
                "the plan is {} bytes and the limit is {limit}; shorten it",
                stat.size
            )));
        }
    }
    let form = FileForm::Text;
    match ask(FileRequest::Read { place, form }).await? {
        FileReply::Text(plan) => stage(proposals, title, &plan),
        _ => Err(wrong(format!("'{path}' could not be read"))),
    }
}

fn open<'a>(context: &ScriptContext<'a>) -> Result<&'a dyn ScriptProposals, SafeError> {
    context.proposals().ok_or_else(|| {
        raise(
            RaisedKind::Runtime,
            "plans can be proposed only in \"Plan first\" mode, and this turn is in another mode",
        )
    })
}

fn stage(proposals: &dyn ScriptProposals, title: &str, plan: &str) -> Answer {
    proposals
        .propose(title, plan)
        .map(|()| Value::None)
        .map_err(|error| refused(&error))
}

/// Whether `plan` is no plan but the path of something in scratch.
fn names_scratch(files: &dyn ScriptFiles, plan: &str) -> bool {
    let plan = plan.trim();
    !plan.contains('\n')
        && plan
            .strip_prefix(files.folders().scratch.as_str())
            .is_some_and(|rest| rest.starts_with('/'))
        && files.locate(plan).is_ok()
}

fn wrong(message: impl Into<String>) -> SafeError {
    raise(RaisedKind::Value, message)
}
