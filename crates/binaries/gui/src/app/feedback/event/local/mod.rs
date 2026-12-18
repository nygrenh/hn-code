//! Local desktop actions that can fail.
use crate::prelude::*;

/// The local action that failed.
#[derive(Clone, Copy, Debug)]
pub(crate) enum LocalOperation {
    SaveUi,
    Shutdown,
    CloseCheck,
    Submit,
    OpenLink,
}

impl LocalOperation {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::SaveUi => "Window preferences could not be saved",
            Self::Shutdown => "The client did not stop cleanly",
            Self::CloseCheck => "The current changes could not be verified",
            Self::Submit => "The request was not sent",
            Self::OpenLink => "The link could not be opened",
        }
    }
}
