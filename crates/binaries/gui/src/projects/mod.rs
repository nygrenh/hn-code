//! Catalog management: projects, session actions, search, runtime-provided
//! modes and profiles, and branch actions, with the UI state they need.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

pub(crate) use actions::RENAME_ID;
pub(crate) use dialog::{Dialog, DialogFeedback, DialogMsg, MasterChoice, view as dialog_view};
pub(crate) use group::{Filter, ProjectGroup, groups};
pub(crate) use manage::archive_blocked;
pub(crate) use manage::rename_view;
pub(crate) use offers::{ModeChoice, Offers, ProfileChoice};
pub(crate) use state::{Catalog, CatalogMsg, EditDraft};

mod actions;
mod dialog;
mod group;
mod manage;
mod offers;
mod replies;
mod state;
mod unarchive;
pub(crate) mod wizard;
