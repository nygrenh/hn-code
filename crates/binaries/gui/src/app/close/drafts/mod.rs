//! Unsaved forms that a workspace checkpoint cannot reconstruct.
use crate::prelude::*;

use crate::app::App;
use crate::app::layers::Unsaved;

pub(super) fn count(app: &App) -> usize {
    app.layers
        .iter()
        .filter(|layer| app.unsaved(layer) != Unsaved::Clean)
        .count()
}
