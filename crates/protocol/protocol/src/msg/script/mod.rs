//! Indexed reads for script parents and their admitted children.
use crate::prelude::*;

pub use open::{OpenScriptPage, OpenScriptW, ReadOpenScript};
pub use pages::{
    ChildCursorW, ChildrenPage, MAX_SCRIPT_PAGE_BYTES, ReadChildren, ReadScripts, ScriptCursorW,
    ScriptsPage,
};
pub use rows::{
    CaptureLossW, CaptureStateW, CaptureW, ChildDigestW, ChildGroupCountsW, ChildGroupW,
    FileCountsW, NotableChildW, ScriptCallW, ToolOriginW, ToolStatusW, ToolSubjectW,
};

pub use tool_args::{ReadToolArgs, ToolArgs, ToolArgsOf};

mod open;
mod pages;
mod rows;
mod tool_args;

wire_body! {
    ReadChildren => READ_CHILDREN,
    ChildrenPage => CHILDREN_PAGE,
    ReadScripts => READ_SCRIPTS,
    ScriptsPage => SCRIPTS_PAGE,
    ReadToolArgs => READ_TOOL_ARGS,
    ToolArgs => TOOL_ARGS,
    ReadOpenScript => READ_OPEN_SCRIPT,
    OpenScriptPage => OPEN_SCRIPT_PAGE,
}
