//! The `MasterStore` port.
use crate::prelude::*;

use base::BoxFuture;
use id_base::{InviteId, ServerAddress};

use crate::{
    ArchivedFilter, AttentionEntry, BootEpoch, CredentialRef, Device, FeedChange, FeedCursor,
    FeedPosition, FeedRead, IdempotencyRecord, IdempotencyRef, IdempotentWrite, IndexUpdate,
    IndexUpdateOutcome, Invite, MasterMetadata, ModelProfile, ModelServer, NewInvite, NewMaster,
    Page, PageLimit, PendingIdempotency, PendingResolution, ProfileListing, Project,
    ProjectEnvironment, RepoPath, SessionAvailability, SessionDefaults, SessionFilter,
    SessionIndexEntry, SessionPageCursor, Tombstone, TombstoneFloor, TombstoneRetention,
};

pub use commands::{
    AbortProfileCredentialReplacement, AddProfile, AdoptSession, ArchiveProject, ArchiveSession,
    BeginProfileCredentialReplacement, CancelInvite, ClearEnvironment, CreateSessionBegin,
    CreateSessionFinish, DeleteSessionBegin, DeleteSessionFinish, MasterProfileSelection,
    PublishProfileCredentialReplacement, RedeemInvite, RedeemOutcome, RegisterProject,
    RemoveProfile, RenameDevice, RetiredCredential, RevokeDevice, SaveEnvironment, SetModelServer,
    SetProfileCredential, TitleSearch, UnarchiveProject, UnarchiveSession, UpdateProfile,
    UpdateProject,
};

mod commands;

/// Durable storage of the master catalog (S3-3 §2, §10).
///
/// This is an open, object-safe port: `hn-code-master-sqlite` implements it, and tests
/// may provide their own implementation.
///
/// # Contract of every method
///
/// - **Deadlines:** the store sets none of its own beyond the SQLite busy timeout.
///   The caller owns `store_op_deadline` and wraps the returned future.
/// - **Cancellation:** dropping the future before commit rolls the transaction back,
///   leaving no partial state. Once commit has begun, a dropped future may still
///   have committed, so callers retry through the idempotency record.
/// - **Atomicity:** each method is one transaction. A change feed row, its
///   `next_change_seq` bump, its rule checks and any [`IdempotentWrite`] commit
///   together or not at all.
/// - **Multi-step commands:** create and delete span two transactions around file
///   system work. A crash between them leaves a `creating` or `deleting` row and a
///   `pending` record, which startup reconcile resolves.
/// - **Ordering:** the catalog actor is the single writer, so writes apply in the
///   order they are issued, and each feed-visible write takes a strictly larger
///   `change_seq`. Reads see only committed state.
/// - **Blocking:** implementations isolate SQLite work from executor workers.
/// - **Clock:** the store never reads a clock; times come from the command.
/// - **Post-error state:** an `Err` means nothing was written, unless a method says
///   otherwise. Dropped index updates and rejected invite attempts are `Ok` outcomes.
///
/// # Errors common to every method
///
/// Every method can return these [`ErrorKind`]s, which per-method sections omit:
/// - `Busy` when a lock wait exceeded the busy timeout; safe to retry.
/// - `Database` on an operational SQLite failure, with the source chain kept.
/// - `Corrupt` when a stored row fails validation, naming the entity.
///
/// `SchemaMismatch`, `Misconfigured` and `Io` come from store construction, which
/// belongs to the adapter rather than this port.
///
/// # Panics
///
/// Implementations do not panic on stored data or operational failures.
pub trait MasterStore: Send + Sync {
    /// Writes the metadata singleton at first start.
    ///
    /// # Errors
    ///
    /// `Conflict` on `master_id` when the singleton already exists.
    fn initialize_master(&self, new: NewMaster) -> BoxFuture<'_, Result<MasterMetadata, Error>>;

    /// Reads the metadata singleton; `None` before first start.
    ///
    /// # Errors
    ///
    /// Only the common errors, including `Corrupt` on a fingerprint mismatch.
    fn load_master(&self) -> BoxFuture<'_, Result<Option<MasterMetadata>, Error>>;

    /// Increments `boot_epoch` for this startup and returns it.
    ///
    /// # Errors
    ///
    /// `NotFound` on `Master` before the singleton exists.
    fn begin_boot(&self) -> BoxFuture<'_, Result<BootEpoch, Error>>;

    /// Sets the master-level default and title profiles.
    ///
    /// # Errors
    ///
    /// `NotFound` on `Profile` when a selected profile does not exist.
    fn set_master_profiles(
        &self,
        selection: MasterProfileSelection,
    ) -> BoxFuture<'_, Result<MasterMetadata, Error>>;

    /// Sets the saved defaults of new sessions, including their default profile, in one write.
    ///
    /// # Errors
    ///
    /// `NotFound` on `Profile` when the selected profile does not exist; nothing changes.
    fn set_session_defaults(
        &self,
        defaults: SessionDefaults,
    ) -> BoxFuture<'_, Result<MasterMetadata, Error>>;

    /// Inserts a project.
    ///
    /// # Errors
    ///
    /// `Conflict` on `repo_path` or `name`; `IdempotencyConflict` when the key
    /// exists.
    fn register_project(
        &self,
        command: RegisterProject,
        write: IdempotentWrite,
    ) -> BoxFuture<'_, Result<Project, Error>>;

    /// Updates a project under its expected revision.
    ///
    /// # Errors
    ///
    /// `Invalid` on `update` when it changes nothing; `NotFound` on `Project`;
    /// `PreconditionFailed{ProjectArchived}`; `Conflict` on `revision` or `name`;
    /// `IdempotencyConflict`.
    fn update_project(
        &self,
        command: UpdateProject,
        write: IdempotentWrite,
    ) -> BoxFuture<'_, Result<Project, Error>>;

    /// Archives a project after [`Project::ensure_archivable`]; repeating keeps the
    /// first attribution.
    ///
    /// # Errors
    ///
    /// `NotFound` on `Project`; `PreconditionFailed` with `ActiveSessions`;
    /// `IdempotencyConflict`.
    fn archive_project(
        &self,
        command: ArchiveProject,
        write: IdempotentWrite,
    ) -> BoxFuture<'_, Result<Project, Error>>;

    /// Unarchives a project through [`Project::apply_unarchive`] under its expected
    /// revision.
    ///
    /// # Errors
    ///
    /// `NotFound` on `Project`; `PreconditionFailed{ProjectOpen}`; `Conflict` on
    /// `revision` or `name`; `IdempotencyConflict`.
    fn unarchive_project(
        &self,
        command: UnarchiveProject,
        write: IdempotentWrite,
    ) -> BoxFuture<'_, Result<Project, Error>>;

    /// Writes a project's environment and gives the project a new feed position.
    ///
    /// # Errors
    ///
    /// `NotFound` on `Project`; `Conflict` on `revision` of `Environment` when the
    /// stored row is not the expected one. Archived projects are not refused, so that a
    /// running capture can always end.
    fn save_environment(
        &self,
        command: SaveEnvironment,
    ) -> BoxFuture<'_, Result<ProjectEnvironment, Error>>;

    /// Deletes a project's environment and gives the project a new feed position.
    ///
    /// # Errors
    ///
    /// `NotFound` on `Project`; `Conflict` on `revision` of `Environment` when the
    /// stored row is not the expected one.
    fn clear_environment(&self, command: ClearEnvironment) -> BoxFuture<'_, Result<(), Error>>;

    /// Lists the environment of every project that has one.
    ///
    /// # Errors
    ///
    /// Only the common errors.
    fn list_environments(&self) -> BoxFuture<'_, Result<Vec<ProjectEnvironment>, Error>>;

    /// Reads a project.
    ///
    /// # Errors
    ///
    /// `NotFound` on `Project`.
    fn get_project(&self, project_id: ProjectId) -> BoxFuture<'_, Result<Project, Error>>;

    /// Finds the project registered at `repo_path`, to report `already_registered`.
    ///
    /// # Errors
    ///
    /// Only the common errors.
    fn find_project_by_repo_path(
        &self,
        repo_path: RepoPath,
    ) -> BoxFuture<'_, Result<Option<Project>, Error>>;

    /// Lists up to `limit` projects in registration order.
    ///
    /// # Errors
    ///
    /// Only the common errors.
    fn list_projects(
        &self,
        archived: ArchivedFilter,
        limit: PageLimit,
    ) -> BoxFuture<'_, Result<Vec<Project>, Error>>;

    /// Create tx1: inserts a hidden `creating` row and a `pending` record linked to it,
    /// after [`Project::ensure_open`].
    ///
    /// # Errors
    ///
    /// `NotFound` on `Project`; `PreconditionFailed` with `ProjectArchived`;
    /// `Conflict` on `session_id`; `IdempotencyConflict`.
    fn create_session_begin(
        &self,
        command: CreateSessionBegin,
    ) -> BoxFuture<'_, Result<SessionIndexEntry, Error>>;

    /// Create tx2: makes the row `active`, stores the summary and completes the record.
    ///
    /// # Errors
    ///
    /// `NotFound` on `Session` when no `creating` row exists, or on `Idempotency`
    /// when no `pending` record exists.
    fn create_session_finish(
        &self,
        command: CreateSessionFinish,
    ) -> BoxFuture<'_, Result<SessionIndexEntry, Error>>;

    /// Rolls back a `creating` row and its linked `pending` record during recovery.
    /// The row was never visible, so this writes no tombstone.
    ///
    /// # Errors
    ///
    /// `NotFound` on `Session` when no `creating` row exists.
    fn abandon_session_create(&self, session_id: SessionId) -> BoxFuture<'_, Result<(), Error>>;

    /// Inserts an `active` row for an orphan directory. Catalog attribution and archive
    /// state are lost, as S3-3 §8.4 accepts.
    ///
    /// # Errors
    ///
    /// `NotFound` on `Project`; `Conflict` on `session_id`.
    fn adopt_session(
        &self,
        command: AdoptSession,
    ) -> BoxFuture<'_, Result<SessionIndexEntry, Error>>;

    /// Reads an index row in any lifecycle; callers apply visibility rules.
    ///
    /// # Errors
    ///
    /// `NotFound` on `Session`.
    fn get_session(&self, session_id: SessionId)
    -> BoxFuture<'_, Result<SessionIndexEntry, Error>>;

    /// Pages `active` and `archived` rows by `(last_activity_at DESC, session_id)`.
    ///
    /// # Errors
    ///
    /// Only the common errors.
    fn list_sessions(
        &self,
        filter: SessionFilter,
        after: Option<SessionPageCursor>,
        limit: PageLimit,
    ) -> BoxFuture<'_, Result<Page<SessionIndexEntry, SessionPageCursor>, Error>>;

    /// Searches `title_fold` over `active` and `archived` rows.
    ///
    /// # Errors
    ///
    /// Only the common errors.
    fn search_sessions(
        &self,
        search: TitleSearch,
    ) -> BoxFuture<'_, Result<Vec<SessionIndexEntry>, Error>>;

    /// Pages every row in any lifecycle by `session_id`, for startup reconcile.
    ///
    /// # Errors
    ///
    /// Only the common errors.
    fn scan_sessions(
        &self,
        after: Option<SessionId>,
        limit: PageLimit,
    ) -> BoxFuture<'_, Result<Page<SessionIndexEntry, SessionId>, Error>>;

    /// Commits an archive. The session actor already checked
    /// [`SessionActivity::ensure_archivable`](crate::SessionActivity::ensure_archivable)
    /// and closed its gate; the possibly lagging index is not re-checked (S3-3 §8.2).
    ///
    /// # Errors
    ///
    /// `NotFound` on `Session`, including `creating` and `deleting` rows;
    /// `IdempotencyConflict`.
    fn archive_session(
        &self,
        command: ArchiveSession,
        write: IdempotentWrite,
    ) -> BoxFuture<'_, Result<SessionIndexEntry, Error>>;

    /// Unarchives a session in one catalog transaction.
    ///
    /// # Errors
    ///
    /// `NotFound` on `Session`, including `creating` and `deleting` rows;
    /// `IdempotencyConflict`.
    fn unarchive_session(
        &self,
        command: UnarchiveSession,
        write: IdempotentWrite,
    ) -> BoxFuture<'_, Result<SessionIndexEntry, Error>>;

    /// Delete tx1: checks
    /// [`SessionActivity::ensure_deletable`](crate::SessionActivity::ensure_deletable)
    /// against the index, marks the row `deleting` and inserts a `pending` record linked
    /// to it. The feed then reads the session as removed.
    ///
    /// # Errors
    ///
    /// `NotFound` on `Session`, including `creating` rows; `PreconditionFailed` with
    /// `SessionBusy`; `IdempotencyConflict`.
    fn delete_session_begin(
        &self,
        command: DeleteSessionBegin,
    ) -> BoxFuture<'_, Result<SessionIndexEntry, Error>>;

    /// Delete tx2: removes the row, writes the tombstone and completes every `pending`
    /// record linked to the session.
    ///
    /// # Errors
    ///
    /// `NotFound` on `Session` when no `deleting` row exists.
    fn delete_session_finish(
        &self,
        command: DeleteSessionFinish,
    ) -> BoxFuture<'_, Result<Tombstone, Error>>;

    /// Applies an actor's summary under the `summary_version` guard, following
    /// [`SessionIndexEntry::apply_update`]. A drop writes nothing.
    ///
    /// # Errors
    ///
    /// `NotFound` on `Session`.
    fn apply_index_update(
        &self,
        update: IndexUpdate,
    ) -> BoxFuture<'_, Result<IndexUpdateOutcome, Error>>;

    /// Sets or clears `open_epoch`; `Some` is awaited before the actor's first session
    /// write. This is internal bookkeeping and takes no `change_seq`.
    ///
    /// # Errors
    ///
    /// `NotFound` on `Session`.
    fn set_session_open_epoch(
        &self,
        session_id: SessionId,
        epoch: Option<BootEpoch>,
    ) -> BoxFuture<'_, Result<(), Error>>;

    /// Sets a session's availability and takes a `change_seq`.
    ///
    /// # Errors
    ///
    /// `NotFound` on `Session`.
    fn set_session_availability(
        &self,
        session_id: SessionId,
        availability: SessionAvailability,
    ) -> BoxFuture<'_, Result<SessionIndexEntry, Error>>;

    /// Reads the floor and head. Read this before paging a snapshot.
    ///
    /// # Errors
    ///
    /// `NotFound` on `Master` before the singleton exists.
    fn feed_position(&self) -> BoxFuture<'_, Result<FeedPosition, Error>>;

    /// Reads the master-wide session-list feed: project and session rows plus session
    /// tombstones with `change_seq > cursor`, merged by seq and coalesced. Views apply
    /// [`SessionFilter::apply`] on top. See [`FeedPosition::resume`] for the snapshot
    /// decision.
    ///
    /// # Errors
    ///
    /// Only the common errors.
    fn session_list_feed_since(
        &self,
        cursor: FeedCursor,
        limit: PageLimit,
    ) -> BoxFuture<'_, Result<FeedRead<FeedChange>, Error>>;

    /// Reads rows with `attention_seq > cursor` in seq order. See
    /// [`FeedPosition::resume`] for the snapshot decision.
    ///
    /// # Errors
    ///
    /// Only the common errors.
    fn attention_feed_since(
        &self,
        cursor: FeedCursor,
        limit: PageLimit,
    ) -> BoxFuture<'_, Result<FeedRead<AttentionEntry>, Error>>;

    /// Pages sessions whose attention state is not [`AttentionState::None`](crate::AttentionState::None) by
    /// `attention_seq`, serving attention snapshots and `ListApprovals` across sessions.
    ///
    /// # Errors
    ///
    /// Only the common errors.
    fn list_attention(
        &self,
        after: Option<ChangeSeq>,
        limit: PageLimit,
    ) -> BoxFuture<'_, Result<Page<AttentionEntry, ChangeSeq>, Error>>;

    /// Prunes tombstones per [`TombstoneRetention::is_prunable`] and advances the floor
    /// to the highest pruned seq, returning the floor.
    ///
    /// # Errors
    ///
    /// `NotFound` on `Master` before the singleton exists.
    fn prune_tombstones(
        &self,
        retention: TombstoneRetention,
    ) -> BoxFuture<'_, Result<TombstoneFloor, Error>>;

    /// Reads a device. Implementations validate through [`Device::from_parts`].
    ///
    /// # Errors
    ///
    /// `NotFound` on `Device`; `Corrupt` on a fingerprint mismatch.
    fn get_device(&self, device_id: DeviceId) -> BoxFuture<'_, Result<Device, Error>>;

    /// Lists up to `limit` devices, revoked ones included, by pairing time.
    ///
    /// # Errors
    ///
    /// Only the common errors.
    fn list_devices(&self, limit: PageLimit) -> BoxFuture<'_, Result<Vec<Device>, Error>>;

    /// Renames a device.
    ///
    /// # Errors
    ///
    /// `NotFound` on `Device`; `IdempotencyConflict`.
    fn rename_device(
        &self,
        command: RenameDevice,
        write: IdempotentWrite,
    ) -> BoxFuture<'_, Result<Device, Error>>;

    /// Revokes a device after [`Device::ensure_revocable`]. Repeating keeps the first
    /// attribution. `write` is `None` for the local master CLI, which has no key.
    ///
    /// # Errors
    ///
    /// `NotFound` on `Device`; `PreconditionFailed` with `LastDevice`;
    /// `IdempotencyConflict`.
    fn revoke_device(
        &self,
        command: RevokeDevice,
        write: Option<IdempotentWrite>,
    ) -> BoxFuture<'_, Result<Device, Error>>;

    /// Writes `last_seen_at`; callers throttle with [`Device::last_seen_due`].
    ///
    /// # Errors
    ///
    /// `NotFound` on `Device`.
    fn touch_device_last_seen(
        &self,
        device_id: DeviceId,
        at: Timestamp,
    ) -> BoxFuture<'_, Result<(), Error>>;

    /// Inserts an invite after [`ensure_invite_capacity`](crate::ensure_invite_capacity),
    /// counting open invites at `new.created_at`. `write` is `None` for the local CLI.
    ///
    /// # Errors
    ///
    /// `Invalid` on `ttl`; `LimitExceeded` with `Invites`; `Conflict` on `invite_id`;
    /// `IdempotencyConflict`.
    fn create_invite(
        &self,
        new: NewInvite,
        write: Option<IdempotentWrite>,
    ) -> BoxFuture<'_, Result<Invite, Error>>;

    /// Reads an invite, whose salt the caller needs to hash a presented code.
    ///
    /// # Errors
    ///
    /// `NotFound` on `Invite`.
    fn get_invite(&self, invite_id: InviteId) -> BoxFuture<'_, Result<Invite, Error>>;

    /// Lists up to `limit` invites, newest first.
    ///
    /// # Errors
    ///
    /// Only the common errors.
    fn list_invites(&self, limit: PageLimit) -> BoxFuture<'_, Result<Vec<Invite>, Error>>;

    /// Runs [`Invite::redeem`] in one transaction. On success, inserts the device and
    /// marks the invite used; on a wrong code, commits the burned attempt and returns
    /// `Rejected`. Of concurrent redeems, exactly one is `Paired`.
    ///
    /// # Errors
    ///
    /// `NotFound` on `Invite`; `Conflict` on `static_pub` when the key is already
    /// recorded, which rolls back and burns nothing.
    fn redeem_invite(&self, command: RedeemInvite) -> BoxFuture<'_, Result<RedeemOutcome, Error>>;

    /// Runs [`Invite::cancel`]; a dead invite is returned unchanged.
    ///
    /// # Errors
    ///
    /// `NotFound` on `Invite`; `IdempotencyConflict`.
    fn cancel_invite(
        &self,
        command: CancelInvite,
        write: IdempotentWrite,
    ) -> BoxFuture<'_, Result<Invite, Error>>;

    /// Deletes dead, unused invites whose `expires_at` is before `expired_before`, and
    /// returns how many.
    ///
    /// # Errors
    ///
    /// Only the common errors.
    fn prune_invites(&self, expired_before: Timestamp) -> BoxFuture<'_, Result<u64, Error>>;

    /// Inserts profile metadata; any secret was already written to the key store.
    ///
    /// # Errors
    ///
    /// `Conflict` on `name` or `profile_id`; `IdempotencyConflict`.
    fn add_profile(
        &self,
        command: AddProfile,
        write: IdempotentWrite,
    ) -> BoxFuture<'_, Result<ModelProfile, Error>>;

    /// Updates a profile under its expected revision.
    ///
    /// # Errors
    ///
    /// `NotFound` on `Profile`; `Conflict` on `revision` or `name`;
    /// `IdempotencyConflict`.
    fn update_profile(
        &self,
        command: UpdateProfile,
        write: IdempotentWrite,
    ) -> BoxFuture<'_, Result<ModelProfile, Error>>;

    /// Records that the key store holds a secret for a profile.
    ///
    /// # Errors
    ///
    /// `NotFound` on `Profile`; `Invalid` on `credential_ref` when it names another
    /// profile; `IdempotencyConflict`.
    fn set_profile_credential(
        &self,
        command: SetProfileCredential,
        write: IdempotentWrite,
    ) -> BoxFuture<'_, Result<ModelProfile, Error>>;

    /// Records a durable pending replacement intent and reserves its version.
    fn begin_profile_credential_replacement(
        &self,
        command: BeginProfileCredentialReplacement,
    ) -> BoxFuture<'_, Result<CredentialRef, Error>>;

    /// Publishes a pending replacement atomically with catalog metadata and idempotency.
    fn publish_profile_credential_replacement(
        &self,
        command: PublishProfileCredentialReplacement,
    ) -> BoxFuture<'_, Result<ModelProfile, Error>>;

    /// Aborts one pending replacement, retaining the active credential and queueing
    /// the candidate for deletion. Repeating an already published replacement is safe.
    fn abort_profile_credential_replacement(
        &self,
        command: AbortProfileCredentialReplacement,
    ) -> BoxFuture<'_, Result<(), Error>>;

    /// Lists pending replacement intents in writer order.
    fn list_pending_profile_replacements(
        &self,
        limit: PageLimit,
    ) -> BoxFuture<'_, Result<Vec<BeginProfileCredentialReplacement>, Error>>;

    /// Lists durable retired credentials awaiting deletion.
    fn list_retired_credentials(
        &self,
        limit: PageLimit,
    ) -> BoxFuture<'_, Result<Vec<RetiredCredential>, Error>>;

    /// Acknowledges one retired credential after deletion.
    fn acknowledge_retired_credential(
        &self,
        credential: CredentialRef,
    ) -> BoxFuture<'_, Result<(), Error>>;

    /// Removes metadata after [`ProfileUsage::ensure_removable`](crate::ProfileUsage::ensure_removable)
    /// and writes a tombstone. The caller then deletes the key-store entry; startup
    /// reconcile removes it if the caller crashes first.
    ///
    /// # Errors
    ///
    /// `NotFound` on `Profile`; `PreconditionFailed` with `ProfileInUse`;
    /// `IdempotencyConflict`.
    fn remove_profile(
        &self,
        command: RemoveProfile,
        write: IdempotentWrite,
    ) -> BoxFuture<'_, Result<Tombstone, Error>>;

    /// Reads a profile. Its metadata never contains a secret.
    ///
    /// # Errors
    ///
    /// `NotFound` on `Profile`.
    fn get_profile(&self, profile_id: ProfileId) -> BoxFuture<'_, Result<ModelProfile, Error>>;

    /// Lists up to `limit` profiles by name, with usage counts.
    ///
    /// # Errors
    ///
    /// Only the common errors.
    fn list_profiles(&self, limit: PageLimit) -> BoxFuture<'_, Result<Vec<ProfileListing>, Error>>;

    /// Reads a model server.
    ///
    /// # Errors
    ///
    /// `NotFound` on `ModelServer` when no profile ever used the address.
    fn get_model_server(&self, address: ServerAddress)
    -> BoxFuture<'_, Result<ModelServer, Error>>;

    /// Lists the servers that profiles use, by address.
    ///
    /// # Errors
    ///
    /// Only the common errors.
    fn list_model_servers(&self) -> BoxFuture<'_, Result<Vec<ModelServer>, Error>>;

    /// Replaces the settings of a server and counts its revision up. Equal settings change nothing.
    ///
    /// # Errors
    ///
    /// `NotFound` on `ModelServer` when no profile ever used the address.
    fn set_model_server(
        &self,
        command: SetModelServer,
    ) -> BoxFuture<'_, Result<ModelServer, Error>>;

    /// Returns every referenced credential, so reconcile can delete orphan secrets.
    /// This read is deliberately unpaged: a truncated list would delete live secrets.
    ///
    /// # Errors
    ///
    /// Only the common errors.
    fn list_credential_refs(&self) -> BoxFuture<'_, Result<Vec<CredentialRef>, Error>>;

    /// Looks up a key; callers classify a hit with [`IdempotencyRecord::replay`].
    ///
    /// # Errors
    ///
    /// Only the common errors.
    fn idempotency_lookup(
        &self,
        reference: IdempotencyRef,
    ) -> BoxFuture<'_, Result<Option<IdempotencyRecord>, Error>>;

    /// Lists up to `limit` `pending` records for startup reconcile.
    ///
    /// # Errors
    ///
    /// Only the common errors.
    fn list_pending_idempotency(
        &self,
        limit: PageLimit,
    ) -> BoxFuture<'_, Result<Vec<PendingIdempotency>, Error>>;

    /// Resolves a `pending` record during startup reconcile.
    ///
    /// # Errors
    ///
    /// `NotFound` on `Idempotency` when no `pending` record exists.
    fn resolve_pending_idempotency(
        &self,
        reference: IdempotencyRef,
        resolution: PendingResolution,
    ) -> BoxFuture<'_, Result<(), Error>>;

    /// Deletes finished records created before `created_before`, and returns how many.
    /// `pending` rows belong to reconcile and stay.
    ///
    /// # Errors
    ///
    /// Only the common errors.
    fn prune_idempotency(&self, created_before: Timestamp) -> BoxFuture<'_, Result<u64, Error>>;
}
