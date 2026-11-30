//! The palette entries the current app state offers.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::app::App;
use crate::dock::{Dir, Pane};
use crate::icons::Icon;
use crate::layouts::{self, Which};

use super::{Cmd, Entry, Lead, Section};

fn entry(
    cmd: Cmd,
    section: Section,
    lead: Lead,
    title: String,
    detail: &str,
    hint: &'static str,
) -> Entry {
    Entry {
        cmd,
        section,
        lead,
        title,
        detail: detail.into(),
        hint,
    }
}

impl App {
    /// Every entry, in section order.
    pub(crate) fn palette_entries(&self) -> Vec<Entry> {
        let mut v = vec![];
        for s in &self.model.list.sessions {
            let mut detail = self
                .model
                .project_of(s)
                .map_or_else(String::new, |p| p.name.clone());
            if self.active == Some(s.id) {
                detail.push_str(" · current");
            }
            let title = if s.title.is_empty() {
                "Untitled session".into()
            } else {
                s.title.clone()
            };
            v.push(entry(
                Cmd::Session(s.id),
                Section::Sessions,
                Lead::Dot(s.status),
                title,
                &detail,
                "",
            ));
        }
        for (cmd, title, detail) in [
            (
                Cmd::Setup,
                "Setup",
                "Checklist: master, model, project, session",
            ),
            (Cmd::AddMaster, "Add master", "Connect to another master"),
            (
                Cmd::Profiles,
                "Model profiles",
                "Add or edit the models sessions use",
            ),
            (
                Cmd::ConnectDevice,
                "Connect another device",
                "Create a connection link",
            ),
        ] {
            v.push(entry(
                cmd,
                Section::Setup,
                Lead::Icon(Icon::Sparkles),
                title.into(),
                detail,
                "",
            ));
        }
        for (cmd, title, detail) in [
            (
                Cmd::ProjectWizard,
                "Project and first session",
                "Register a repository and start a session",
            ),
            (
                Cmd::SessionWizard,
                "New session",
                "Start a session in a project",
            ),
        ] {
            v.push(entry(
                cmd,
                Section::Sessions,
                Lead::Icon(Icon::Plus),
                title.into(),
                detail,
                "",
            ));
        }
        if let Some(session) = self.active {
            v.push(entry(
                Cmd::SessionSettings(session),
                Section::Sessions,
                Lead::Icon(Icon::Sliders),
                "Session settings".into(),
                "Model, mode and approval timeout",
                "",
            ));
        }
        let single = self.visible_count() <= 1;
        for k in Pane::ALL {
            let vis = self.vis(k);
            if vis && single {
                continue;
            }
            let title = format!("{} {}", if vis { "Hide" } else { "Show" }, k.title());
            let detail = if vis { "visible" } else { "hidden" };
            v.push(entry(
                Cmd::TogglePane(k),
                Section::Panes,
                Lead::Icon(pane_icon(k)),
                title,
                detail,
                "",
            ));
        }
        for k in Pane::ALL {
            let detail = if self.active_pane == k { "active" } else { "" };
            let title = format!("Focus {}", k.title());
            v.push(entry(
                Cmd::FocusPane(k),
                Section::Panes,
                Lead::Icon(Icon::Eye),
                title,
                detail,
                "",
            ));
        }
        let dirs = [
            (Dir::Left, "left", "Alt Shift ←"),
            (Dir::Right, "right", "Alt Shift →"),
            (Dir::Up, "up", "Alt Shift ↑"),
            (Dir::Down, "down", "Alt Shift ↓"),
        ];
        for (dir, name, hint) in dirs {
            if self
                .layout
                .neighbor(self.active_pane, dir, &self.shown)
                .is_some()
            {
                let title = format!("Move {} {name}", self.active_pane.title());
                v.push(entry(
                    Cmd::MovePane(dir),
                    Section::Layout,
                    Lead::Icon(Icon::Columns),
                    title,
                    "",
                    hint,
                ));
            }
        }
        for (i, l) in layouts::builtin().iter().enumerate() {
            let cur = if l.is_current(&self.layout, &self.shown) {
                "current"
            } else {
                ""
            };
            let title = format!("Layout: {}", l.name);
            v.push(entry(
                Cmd::ApplyLayout(Which::Builtin(i)),
                Section::Layout,
                Lead::Icon(Icon::Layout),
                title,
                cur,
                "",
            ));
        }
        for (i, l) in self.saved_layouts.iter().enumerate() {
            let cur = if l.is_current(&self.layout, &self.shown) {
                "saved · current"
            } else {
                "saved"
            };
            let lay = Lead::Icon(Icon::Layout);
            v.push(entry(
                Cmd::ApplyLayout(Which::Saved(i)),
                Section::Layout,
                lay,
                format!("Layout: {}", l.name),
                cur,
                "",
            ));
            let del = format!("Delete layout: {}", l.name);
            v.push(entry(
                Cmd::DeleteLayout(i),
                Section::Layout,
                Lead::Icon(Icon::Trash),
                del,
                "",
                "",
            ));
        }
        let plus = Lead::Icon(Icon::Plus);
        v.push(entry(
            Cmd::SaveLayout,
            Section::Layout,
            plus,
            "Save current layout".into(),
            "",
            "",
        ));
        let reset = Lead::Icon(Icon::Refresh);
        v.push(entry(
            Cmd::ResetLayout,
            Section::Layout,
            reset,
            "Reset layout".into(),
            "",
            "",
        ));
        let (theme_icon, mode) = if self.dark {
            (Icon::Sun, "dark")
        } else {
            (Icon::Moon, "light")
        };
        let lead = Lead::Icon(theme_icon);
        v.push(entry(
            Cmd::ToggleTheme,
            Section::Appearance,
            lead,
            "Toggle theme".into(),
            mode,
            "Ctrl T",
        ));
        let side = if self.sidebar { "visible" } else { "hidden" };
        let lead = Lead::Icon(Icon::Sidebar);
        v.push(entry(
            Cmd::ToggleSidebar,
            Section::Appearance,
            lead,
            "Toggle sidebar".into(),
            side,
            "Ctrl B",
        ));
        let lead = Lead::Icon(Icon::Sliders);
        v.push(entry(
            Cmd::Settings,
            Section::Appearance,
            lead,
            "Open settings".into(),
            "",
            "Ctrl ,",
        ));
        v
    }
}

/// The icon of a pane.
pub(crate) const fn pane_icon(pane: Pane) -> Icon {
    match pane {
        Pane::Conversation => Icon::Message,
        Pane::Queue => Icon::Layout,
        Pane::Changes => Icon::Diff,
        Pane::Activity => Icon::Alert,
        Pane::Editor => Icon::FileCode,
        Pane::Terminal => Icon::Terminal,
    }
}
