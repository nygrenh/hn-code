//! Auto-title: one `GenerateTitle` after the first completed turn of an untitled session.
use crate::prelude::*;

use session::{TitleOrigin, TurnState, re_exports::TurnId};
use work_queue::{BackgroundPayload, Delivery, EnqueueCommand, ItemPayload, TurnOverrides};

use crate::ids;

use super::{super::now, master, title_lane};
use crate::actor::SessionActor;

impl SessionActor {
    /// Enqueues `GenerateTitle` after the first completed turn of an untitled session.
    ///
    /// A full queue or a closed gate skips it; a client can still ask for a title.
    pub(in crate::actor) async fn auto_title(&mut self, turn: TurnId) -> Result<(), Error> {
        let state = self.session.state();
        let completed = state
            .tree()
            .turns()
            .filter(|record| record.state == TurnState::Completed)
            .count();
        let first = completed == 1
            && state
                .tree()
                .turn(turn)
                .is_some_and(|record| record.state == TurnState::Completed);
        if self.archived || state.title_origin() != TitleOrigin::None || !first {
            return Ok(());
        }
        let lane = title_lane()?;
        if !self.session.queue().lane_items(&lane).is_empty() {
            return Ok(());
        }
        let command = EnqueueCommand::new(
            lane,
            ItemPayload::Background(BackgroundPayload::GenerateTitle { from_turn: turn }),
            TurnOverrides::default(),
            Delivery::NextTurn,
        )
        .map_err(Error::queue)?;
        let at = now()?;
        let Ok(mutation) = self
            .session
            .queue()
            .enqueue(ids::item_id()?, &command, master(at))
        else {
            return Ok(());
        };
        let mut builder = self.session.begin(at);
        builder.queue(mutation);
        let planned = builder
            .finish()
            .map_err(|source| Error::session(source, "title enqueue planning failed"))?;
        self.commit(planned).await.map(drop)
    }
}
