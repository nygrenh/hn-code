//! How a session asks for its turn at a model server.
use crate::prelude::*;

use base::BoxFuture;
use id_base::ServerAddress;
use session::re_exports::SessionId;

use crate::ResourcePermit;

/// Sessions that share one place in the queue of a model server; a session is its own family.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ModelFamily(SessionId);

/// What a model request is for.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ModelPurpose {
    /// The next step of a turn.
    Turn,
    /// A summary of the conversation.
    Summary,
    /// The title of a session.
    Title,
}

/// Who waits for the answer to a model request.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum WaitedForBy {
    /// Someone waits for the answer.
    Person,
    /// Nobody waits; others go first, but not forever.
    Nobody,
}

/// Who asks which model server, and why.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModelRequest {
    /// The server.
    pub server: ServerAddress,
    /// The session that asks.
    pub session: SessionId,
    /// Whose place in the queue it uses.
    pub family: ModelFamily,
    /// What the answer is for.
    pub purpose: ModelPurpose,
    /// Who waits for the answer.
    pub waited_for_by: WaitedForBy,
}

/// The place of one turn, summary or title in the queue of its model server.
///
/// An open, object-safe port. Dropping it means the work ended: the place is given up. A
/// permit that is still held stays valid.
pub trait ModelPlace: Send + Sync {
    /// Waits until the server takes one more request; the permit is held for that request.
    ///
    /// `ahead` hears how many requests must end first: once when it has to wait, then on every
    /// change. It must return quickly and not call back into the queue.
    ///
    /// # Deadlines and cancellation
    ///
    /// There is no deadline, however long the queue. Dropping the future leaves the queue at
    /// once and gives back a slot that was granted meanwhile.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Port`] when the server takes no more requests, as in a master shutdown.
    fn acquire<'a>(
        &'a self,
        ahead: &'a (dyn Fn(u32) + Send + Sync),
    ) -> BoxFuture<'a, Result<ResourcePermit, Error>>;

    /// Gives the place up at once, because the work now waits for something else. The next
    /// [`Self::acquire`] joins the end of the queue.
    fn give_up(&self);
}

impl ModelRequest {
    /// A request of `session` for itself. Nobody waits for a title.
    pub fn of_session(server: ServerAddress, session: SessionId, purpose: ModelPurpose) -> Self {
        Self {
            server,
            session,
            family: ModelFamily::from(session),
            purpose,
            waited_for_by: match purpose {
                ModelPurpose::Turn | ModelPurpose::Summary => WaitedForBy::Person,
                ModelPurpose::Title => WaitedForBy::Nobody,
            },
        }
    }
}

impl From<SessionId> for ModelFamily {
    fn from(session: SessionId) -> Self {
        Self(session)
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<dyn ModelPlace>();
};
