//! How a session asks for its turn at a model server.
use crate::prelude::*;

use base::BoxFuture;
use id_base::ServerAddress;
use session::re_exports::SessionId;

use crate::{Asker, ResourcePermit, WorkOrigin};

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

/// Who asks which model server, and why.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModelRequest {
    /// The server.
    pub server: ServerAddress,
    /// The session that asks.
    pub session: SessionId,
    /// Whose place in the queue it uses.
    pub asker: Asker,
    /// What the answer is for.
    pub purpose: ModelPurpose,
}

/// The place of one turn, summary or title in the queue of its model server.
///
/// An open, object-safe port. Dropping it means the work ended: the place is given up. A
/// permit that is still held stays valid.
///
/// The queue sees only work that waits in it. Whoever ends a turn and has the next one ready
/// lets that one ask before it drops this place, so the model does not go to others in between.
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

    /// A request that holds the slot is sent now. With [`Self::answer_began`] this measures what
    /// a change of conversations costs, so every request says it, also one that is not measured.
    fn request_sent(&self);

    /// Optional: the first piece of the answer to the last [`Self::request_sent`] arrived now.
    fn answer_began(&self);
}

impl ModelRequest {
    /// A request of `session` for itself.
    pub fn of_session(server: ServerAddress, session: SessionId, purpose: ModelPurpose) -> Self {
        Self {
            server,
            session,
            asker: Asker::of_session(session, purpose.origin()),
            purpose,
        }
    }
}

impl ModelPurpose {
    /// Every turn and summary of a session comes from a person; nobody waits for a title.
    const fn origin(self) -> WorkOrigin {
        match self {
            Self::Turn | Self::Summary => WorkOrigin::Person,
            Self::Title => WorkOrigin::Nobody,
        }
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<dyn ModelPlace>();
};
