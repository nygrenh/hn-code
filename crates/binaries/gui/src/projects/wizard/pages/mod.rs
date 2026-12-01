//! The pages of each wizard kind.
use crate::prelude::*;

use client_state::re_exports::SessionId;
use client_state::view::Q;

/// Which wizard is open.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Kind {
    /// Register a project.
    Project,
    /// Create a session, adding its project or model on the way.
    Session,
    /// Change an existing session's model, mode and permissions.
    Settings(Q<SessionId>),
}

/// One step of a wizard.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Page {
    Folder,
    Name,
    Project,
    Model,
    Mode,
    Permissions,
    Wait,
    Title,
    Review,
}

impl Page {
    pub(crate) const fn title(self) -> &'static str {
        match self {
            Self::Folder => "Folder",
            Self::Name => "Name",
            Self::Project => "Project",
            Self::Model => "Model",
            Self::Mode => "How it works",
            Self::Permissions => "Permissions",
            Self::Wait => "Waiting",
            Self::Title => "Title",
            Self::Review => "Review",
        }
    }
}

impl Kind {
    pub(crate) const fn pages(self) -> &'static [Page] {
        match self {
            Self::Project => &[Page::Folder, Page::Name, Page::Review],
            Self::Session => &[
                Page::Project,
                Page::Model,
                Page::Mode,
                Page::Permissions,
                Page::Wait,
                Page::Title,
                Page::Review,
            ],
            Self::Settings(_) => &[
                Page::Model,
                Page::Mode,
                Page::Permissions,
                Page::Wait,
                Page::Review,
            ],
        }
    }

    pub(crate) const fn title(self) -> &'static str {
        match self {
            Self::Project => "Add a project",
            Self::Session => "Start a session",
            Self::Settings(_) => "Session settings",
        }
    }

    /// The primary button on the review.
    pub(crate) const fn action(self) -> &'static str {
        match self {
            Self::Project => "Add project",
            Self::Session => "Start session",
            Self::Settings(_) => "Save settings",
        }
    }

    pub(crate) fn titles(self) -> Vec<&'static str> {
        self.pages().iter().map(|page| page.title()).collect()
    }
}
