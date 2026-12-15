//! What the new-session screen reads from the app.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::app::App;

use super::{NewSession, ProjectRow, Props};

impl App {
    pub(crate) fn new_session_props<'a>(&'a self, screen: &'a NewSession) -> Props<'a> {
        let master = screen.master;
        Props {
            screen,
            projects: self
                .model
                .list
                .projects
                .iter()
                .filter(|project| !project.archived && project.id.master() == master)
                .map(|project| ProjectRow {
                    id: project.id,
                    name: project.name.clone(),
                    path: crate::folder_pick::shorten(std::path::Path::new(&project.repo_path)),
                })
                .collect(),
            defaults: self.session_defaults(master),
            models: self.profile_choices(master),
        }
    }

    /// The model profiles of `master`, by id and name.
    pub(crate) fn profile_choices(
        &self,
        master: client_state::re_exports::MasterId,
    ) -> Vec<(client_state::re_exports::ProfileId, String)> {
        self.catalog
            .offers
            .get(&master)
            .into_iter()
            .flat_map(|offers| &offers.profiles)
            .map(|profile| (*profile.id.id(), profile.name.clone()))
            .collect()
    }
}
