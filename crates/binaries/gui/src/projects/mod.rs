//! Catalog management: projects, session actions, search, runtime-provided
//! modes and profiles, and branch actions, with the UI state they need.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

pub(crate) use actions::RENAME_ID;
pub(crate) use dialog::{Dialog, DialogMsg, MasterChoice, view as dialog_view};
pub(crate) use group::{Filter, ProjectGroup, groups};
#[cfg(test)]
pub(crate) use manage::archive_blocked;
pub(crate) use offers::{ModeChoice, Offers, ProfileChoice};
#[cfg(test)]
pub(crate) use state::MAX_TRACKED;
pub(crate) use state::{Catalog, CatalogMsg, EditDraft, Tracked};

mod actions;
mod dialog;
mod group;
mod manage;
mod offers;
mod replies;
mod state;
mod unarchive;
pub(crate) mod wizard;
