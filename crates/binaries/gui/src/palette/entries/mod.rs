//! Palette projections of the command registry.
use crate::prelude::*;

use crate::app::{App, Availability, CommandId};
use crate::dock::{Dir, Pane};
use crate::layouts::{self, Which};

use super::Entry;

impl App {
    pub(crate) fn palette_entries(&self) -> Vec<Entry> {
        use CommandId::*;
        let mut ids = Vec::new();
        ids.extend(
            self.model
                .list
                .sessions
                .iter()
                .map(|session| Session(session.id)),
        );
        ids.extend([
            Setup,
            AddMaster,
            Profiles,
            ConnectDevice,
            ProjectWizard,
            SessionWizard,
        ]);
        ids.extend(self.active.map(SessionSettings));
        ids.extend(Pane::ALL.map(TogglePane));
        ids.extend(Pane::ALL.map(FocusPane));
        ids.extend([Dir::Left, Dir::Right, Dir::Up, Dir::Down].map(MovePane));
        ids.extend((0..layouts::builtin().len()).map(|i| ApplyLayout(Which::Builtin(i))));
        for i in 0..self.saved_layouts.len() {
            ids.extend([ApplyLayout(Which::Saved(i)), DeleteLayout(i)]);
        }
        ids.extend([
            SaveLayout,
            ResetLayout,
            ToggleTheme,
            ToggleSidebar,
            Settings,
            Stop,
        ]);
        ids.into_iter()
            .filter_map(|cmd| {
                let command = self.command(cmd);
                (command.availability == Availability::Ready).then_some(Entry {
                    cmd,
                    section: command.section,
                    lead: command.lead,
                    title: command.title,
                    detail: command.detail,
                    hint: command.hint.unwrap_or(""),
                })
            })
            .collect()
    }
}
