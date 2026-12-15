//! Crash-safe session create (S3-3 §8.1): catalog tx1, session database in `tmp/`,
//! rename into `sessions/`, catalog tx2.
use crate::prelude::*;

use catalog::{
    Actor, CreateSessionBegin, IdempotencyCompletion, IdempotencyOutcome, SessionDefaults,
    SessionIndexEntry, SessionSummary, SessionTitle, TitleSource,
};
use id_base::{IdempotencyKey, SessionId};
use session::{Session, SessionKey, SessionSeed};

use crate::{
    CommandOutcome, CreateSession, convert,
    data_dir::{create_private_dir, remove_tree, rename_synced, session_db},
    defaults,
    digest::{CommandIdentity, reference},
    error::session_call,
    ids::{self, OsIds},
    shared::Shared,
    startup::now,
};

const KIND: &str = "create_session";

/// Where a test stops a create, as a crash would.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CreateFault {
    Begun,
    DatabaseBuilt,
    Renamed,
}

/// Runs a create, or replays the outcome of an earlier run with the same key.
pub(crate) async fn create_session(
    shared: &Shared,
    command: CreateSession,
    by: Actor,
    key: IdempotencyKey,
    #[cfg(test)] fault: Option<CreateFault>,
) -> Result<CommandOutcome<SessionIndexEntry>, Error> {
    let identity = identity(&command)?;
    let reference = reference(by, shared.master_id, key);
    if let Some(record) = shared
        .call(
            shared.store().idempotency_lookup(reference),
            "idempotency read failed",
        )
        .await?
    {
        let (kind, digest) = identity.finish();
        let outcome = record
            .replay(&kind, &digest)
            .map_err(|source| Error::catalog(source, "create replay refused"))?;
        let session_id = SessionId::try_from(outcome.as_bytes()).map_err(|source| {
            master_runtime_err!(Internal, "stored create outcome is invalid", source)
        })?;
        let entry = shared
            .call(
                shared.store().get_session(session_id),
                "session read failed",
            )
            .await?;
        return Ok(CommandOutcome {
            value: entry,
            replayed: true,
        });
    }
    let project = shared
        .call(
            shared.store().get_project(command.project_id),
            "project read failed",
        )
        .await?;
    project
        .ensure_open()
        .map_err(|source| Error::catalog(source, "project refuses sessions"))?;
    let defaults = shared
        .call(shared.store().load_master(), "master read failed")
        .await?
        .map_or_else(SessionDefaults::initial, |master| master.parts().defaults);
    let default_profile = command.default_profile.or(defaults.default_profile);
    let mode = command
        .mode
        .unwrap_or_else(|| convert::session_mode(defaults.mode));
    let policy = defaults::policy(&defaults)?;
    let session_id = ids::mint(SessionId::random)?;
    let at = now()?;
    let (title, title_source) = match &command.title {
        Some(title) => (convert::title(title)?, TitleSource::User),
        None => (empty_title()?, TitleSource::None),
    };
    let begin = CreateSessionBegin {
        session_id,
        project_id: command.project_id,
        summary: SessionSummary::initial(
            title,
            title_source,
            convert::mode(mode),
            default_profile,
            at,
        ),
        created_by: by,
        created_at: at,
        claim: identity.claim(reference, at),
    };
    shared
        .call(
            shared.store().create_session_begin(begin),
            "create not begun",
        )
        .await?;
    #[cfg(test)]
    if fault == Some(CreateFault::Begun) {
        return Err(crash());
    }
    let seed = SessionSeed {
        key: SessionKey {
            session_id,
            master_id: shared.master_id,
        },
        project_id: command.project_id,
        mode,
        default_profile_id: default_profile,
        policy,
        title: command.title,
        created_by: convert::actor(by),
        created_at: at,
        limits: shared.config.parts().actor.parts().queue_limits,
        max_tool_rounds: shared.config.parts().actor.parts().max_tool_rounds,
    };
    let built = build(shared, &seed).await;
    let summary = match built {
        Ok(summary) => summary,
        Err(error) => {
            roll_back(shared, session_id).await;
            return Err(error);
        }
    };
    #[cfg(test)]
    if fault == Some(CreateFault::DatabaseBuilt) {
        return Err(crash());
    }
    let from = shared.dir.create_dir(session_id);
    let to = shared.dir.session_dir(session_id);
    if let Err(error) = shared
        .blocking("publish-session-dir", move || rename_synced(&from, &to))
        .await
    {
        roll_back(shared, session_id).await;
        return Err(error);
    }
    #[cfg(test)]
    if fault == Some(CreateFault::Renamed) {
        return Err(crash());
    }
    let finish = catalog::CreateSessionFinish {
        session_id,
        summary: convert::summary(&summary)?,
        completion: IdempotencyCompletion {
            reference,
            outcome: created_outcome(session_id)?,
            completed_at: now()?,
        },
    };
    let entry = shared
        .call(
            shared.store().create_session_finish(finish),
            "create not finished",
        )
        .await?;
    shared.feeds.bump();
    Ok(CommandOutcome {
        value: entry,
        replayed: false,
    })
}

/// Builds the database in `tmp/create-<id>`, checkpoints it through a clean lease
/// close, and returns its summary.
async fn build(shared: &Shared, seed: &SessionSeed) -> Result<session::SessionSummary, Error> {
    let session_id = seed.key.session_id;
    let dir = shared.dir.create_dir(session_id);
    let staged = dir.clone();
    shared
        .blocking("stage-session-dir", move || {
            remove_tree(&staged)?;
            create_private_dir(&staged)
        })
        .await?;
    let (genesis, _) = Session::create(seed, &mut OsIds)
        .map_err(|source| Error::session_store(source, "genesis not planned"))?
        .into_parts();
    let deadline = shared.deadline();
    let path = session_db(&dir);
    let db = session_call(
        deadline,
        shared
            .ports
            .session_store
            .create(&path, seed.meta(), genesis),
        "session database not created",
    )
    .await?;
    let snapshot = session_call(deadline, db.load(), "session database not read").await?;
    // A clean close checkpoints the WAL and closes the pools before the rename.
    let lease = session_call(
        deadline,
        db.acquire(ids::instance()?, now()?),
        "lease not taken",
    )
    .await?;
    session_call(
        deadline,
        db.close_clean(&lease),
        "session database not closed",
    )
    .await?;
    Ok(snapshot.summary)
}

/// Undoes a create that failed before tx2 without a crash; reconcile covers the rest.
async fn roll_back(shared: &Shared, session_id: SessionId) {
    let dir = shared.dir.create_dir(session_id);
    let removed = shared
        .blocking("remove-create-dir", move || remove_tree(&dir))
        .await;
    let abandoned = shared
        .call(
            shared.store().abandon_session_create(session_id),
            "create not abandoned",
        )
        .await;
    if let Err(error) = removed.and(abandoned) {
        observe_base::tracing::warn!(session = %session_id, error = %error, "create not rolled back");
    }
}

fn identity(command: &CreateSession) -> Result<CommandIdentity, Error> {
    Ok(CommandIdentity::new(KIND)?
        .field(command.project_id.as_bytes())
        .optional(
            command
                .title
                .as_ref()
                .map(|title| title.as_str().as_bytes()),
        )
        .optional(command.mode.map(|mode| mode.as_str().as_bytes()))
        .optional(
            command
                .default_profile
                .as_ref()
                .map(|profile| profile.as_bytes().as_slice()),
        ))
}

/// The idempotency outcome of a create: the session id.
pub(crate) fn created_outcome(session_id: SessionId) -> Result<IdempotencyOutcome, Error> {
    IdempotencyOutcome::try_from(session_id.as_bytes().to_vec())
        .map_err(|source| Error::catalog(source, "invalid create outcome"))
}

fn empty_title() -> Result<SessionTitle, Error> {
    SessionTitle::try_from("").map_err(|source| Error::catalog(source, "invalid title"))
}

#[cfg(test)]
fn crash() -> Error {
    master_runtime_err!(Internal, "simulated crash")
}
