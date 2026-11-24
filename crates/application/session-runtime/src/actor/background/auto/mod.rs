//! Auto-title: one `GenerateTitle` after the first completed turn of an untitled session,
//! enqueued again at open when a crash or shutdown cut it short.
use crate::prelude::*;

use session::{TitleOrigin, TurnState, re_exports::TurnId};
use work_queue::{
    BackgroundPayload, Delivery, EnqueueCommand, ItemPayload, ItemState, TurnOverrides,
};

use crate::ids;

use super::{super::now, master, title_lane};
use crate::actor::SessionActor;

/// Terminal items read at open to tell whether a title job already ran.
const RECENT_TERMINAL: u32 = 256;

impl SessionActor {
    /// Enqueues `GenerateTitle` after the first completed turn of an untitled session.
    ///
    /// A full queue or a closed gate skips it; a client can still ask for a title.
    pub(in crate::actor) async fn auto_title(&mut self, turn: TurnId) -> Result<(), Error> {
        let state = self.session.state();
        let first = completed_turns(&self.session) == 1
            && state
                .tree()
                .turn(turn)
                .is_some_and(|record| record.state == TurnState::Completed);
        if !first {
            return Ok(());
        }
        self.enqueue_title(turn).await
    }

    /// At open, after recovery: enqueues the title job again when the newest one was
    /// interrupted (crash or shutdown), or when the first turn completed but no job was
    /// ever enqueued. A failed or stopped job is not retried.
    ///
    /// # Errors
    ///
    /// Store failures of the snapshot read or the enqueue commit.
    pub(in crate::actor) async fn requeue_title(&mut self) -> Result<(), Error> {
        let lane = title_lane()?;
        if self.session.state().title_origin() != TitleOrigin::None
            || !self.session.queue().lane_items(&lane).is_empty()
            || completed_turns(&self.session) == 0
        {
            return Ok(());
        }
        let snapshot = self
            .read(
                self.db.queue_snapshot(RECENT_TERMINAL),
                "queue snapshot failed",
            )
            .await?;
        let newest = snapshot
            .items
            .iter()
            .filter(|item| item.lane() == &lane)
            .max_by_key(|item| item.position());
        let turn = match newest {
            Some(item) if matches!(item.state(), ItemState::Interrupted { .. }) => {
                title_source(item.payload())
            }
            Some(_) => None,
            None if completed_turns(&self.session) == 1 => self
                .session
                .state()
                .tree()
                .turns()
                .find(|record| record.state == TurnState::Completed)
                .map(|record| record.turn_id),
            None => None,
        };
        match turn {
            Some(turn) => self.enqueue_title(turn).await,
            None => Ok(()),
        }
    }

    /// Enqueues `GenerateTitle{from_turn}` for an untitled session with an idle title lane.
    async fn enqueue_title(&mut self, turn: TurnId) -> Result<(), Error> {
        let lane = title_lane()?;
        if self.archived
            || self.session.state().title_origin() != TitleOrigin::None
            || !self.session.queue().lane_items(&lane).is_empty()
        {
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

fn completed_turns(session: &session::Session) -> usize {
    session
        .state()
        .tree()
        .turns()
        .filter(|record| record.state == TurnState::Completed)
        .count()
}

fn title_source(payload: &ItemPayload) -> Option<TurnId> {
    match payload {
        ItemPayload::Background(BackgroundPayload::GenerateTitle { from_turn }) => Some(*from_turn),
        _ => None,
    }
}
