//! The `MasterStore` implementation; each method delegates to its owning module.
use crate::prelude::*;

use base::BoxFuture;
use catalog::{
    AbortProfileCredentialReplacement, AddProfile, AdoptSession, ArchiveProject, ArchiveSession,
    ArchivedFilter, AttentionEntry, BeginProfileCredentialReplacement, BootEpoch, CancelInvite,
    ClearEnvironment, CreateSessionBegin, CreateSessionFinish, CredentialRef, DeleteSessionBegin,
    DeleteSessionFinish, Device, Error, FeedChange, FeedCursor, FeedPosition, FeedRead,
    IdempotencyRecord, IdempotencyRef, IdempotentWrite, IndexUpdate, IndexUpdateOutcome, Invite,
    MasterMetadata, MasterProfileSelection, MasterStore, ModelProfile, ModelServer, NewInvite,
    NewMaster, Page, PageLimit, PendingIdempotency, PendingResolution, ProfileListing, Project,
    ProjectEnvironment, PublishProfileCredentialReplacement, RedeemInvite, RedeemOutcome,
    RegisterProject, RemoveProfile, RenameDevice, RepoPath, RetiredCredential, RevokeDevice,
    SaveEnvironment, SessionAvailability, SessionDefaults, SessionFilter, SessionIndexEntry,
    SessionPageCursor, SetModelServer, SetProfileCredential, TitleSearch, Tombstone,
    TombstoneFloor, TombstoneRetention, UnarchiveProject, UnarchiveSession, UpdateProfile,
    UpdateProject,
};
use id_base::{DeviceId, InviteId, ProfileId, ProjectId, ServerAddress, SessionId};

impl MasterStore for SqliteMasterStore {
    fn initialize_master(&self, new: NewMaster) -> BoxFuture<'_, Result<MasterMetadata, Error>> {
        Box::pin(self.initialize_master(new))
    }

    fn load_master(&self) -> BoxFuture<'_, Result<Option<MasterMetadata>, Error>> {
        Box::pin(self.load_master())
    }

    fn begin_boot(&self) -> BoxFuture<'_, Result<BootEpoch, Error>> {
        Box::pin(self.begin_boot())
    }

    fn set_master_profiles(
        &self,
        selection: MasterProfileSelection,
    ) -> BoxFuture<'_, Result<MasterMetadata, Error>> {
        Box::pin(self.set_master_profiles(selection))
    }

    fn set_session_defaults(
        &self,
        defaults: SessionDefaults,
    ) -> BoxFuture<'_, Result<MasterMetadata, Error>> {
        Box::pin(self.set_session_defaults(defaults))
    }

    fn register_project(
        &self,
        command: RegisterProject,
        write: IdempotentWrite,
    ) -> BoxFuture<'_, Result<Project, Error>> {
        Box::pin(self.register_project(command, write))
    }

    fn update_project(
        &self,
        command: UpdateProject,
        write: IdempotentWrite,
    ) -> BoxFuture<'_, Result<Project, Error>> {
        Box::pin(self.update_project(command, write))
    }

    fn archive_project(
        &self,
        command: ArchiveProject,
        write: IdempotentWrite,
    ) -> BoxFuture<'_, Result<Project, Error>> {
        Box::pin(self.archive_project(command, write))
    }

    fn unarchive_project(
        &self,
        command: UnarchiveProject,
        write: IdempotentWrite,
    ) -> BoxFuture<'_, Result<Project, Error>> {
        Box::pin(self.unarchive_project(command, write))
    }

    fn save_environment(
        &self,
        command: SaveEnvironment,
    ) -> BoxFuture<'_, Result<ProjectEnvironment, Error>> {
        Box::pin(self.save_environment(command))
    }

    fn clear_environment(&self, command: ClearEnvironment) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(self.clear_environment(command))
    }

    fn list_environments(&self) -> BoxFuture<'_, Result<Vec<ProjectEnvironment>, Error>> {
        Box::pin(self.list_environments())
    }

    fn get_project(&self, project_id: ProjectId) -> BoxFuture<'_, Result<Project, Error>> {
        Box::pin(self.get_project(project_id))
    }

    fn find_project_by_repo_path(
        &self,
        repo_path: RepoPath,
    ) -> BoxFuture<'_, Result<Option<Project>, Error>> {
        Box::pin(self.find_project_by_repo_path(repo_path))
    }

    fn list_projects(
        &self,
        archived: ArchivedFilter,
        limit: PageLimit,
    ) -> BoxFuture<'_, Result<Vec<Project>, Error>> {
        Box::pin(self.list_projects(archived, limit))
    }

    fn create_session_begin(
        &self,
        command: CreateSessionBegin,
    ) -> BoxFuture<'_, Result<SessionIndexEntry, Error>> {
        Box::pin(self.create_session_begin(command))
    }

    fn create_session_finish(
        &self,
        command: CreateSessionFinish,
    ) -> BoxFuture<'_, Result<SessionIndexEntry, Error>> {
        Box::pin(self.create_session_finish(command))
    }

    fn abandon_session_create(&self, session_id: SessionId) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(self.abandon_session_create(session_id))
    }

    fn adopt_session(
        &self,
        command: AdoptSession,
    ) -> BoxFuture<'_, Result<SessionIndexEntry, Error>> {
        Box::pin(self.adopt_session(command))
    }

    fn get_session(
        &self,
        session_id: SessionId,
    ) -> BoxFuture<'_, Result<SessionIndexEntry, Error>> {
        Box::pin(self.get_session(session_id))
    }

    fn list_sessions(
        &self,
        filter: SessionFilter,
        after: Option<SessionPageCursor>,
        limit: PageLimit,
    ) -> BoxFuture<'_, Result<Page<SessionIndexEntry, SessionPageCursor>, Error>> {
        Box::pin(self.list_sessions(filter, after, limit))
    }

    fn search_sessions(
        &self,
        search: TitleSearch,
    ) -> BoxFuture<'_, Result<Vec<SessionIndexEntry>, Error>> {
        Box::pin(self.search_sessions(search))
    }

    fn scan_sessions(
        &self,
        after: Option<SessionId>,
        limit: PageLimit,
    ) -> BoxFuture<'_, Result<Page<SessionIndexEntry, SessionId>, Error>> {
        Box::pin(self.scan_sessions(after, limit))
    }

    fn archive_session(
        &self,
        command: ArchiveSession,
        write: IdempotentWrite,
    ) -> BoxFuture<'_, Result<SessionIndexEntry, Error>> {
        Box::pin(self.archive_session(command, write))
    }

    fn unarchive_session(
        &self,
        command: UnarchiveSession,
        write: IdempotentWrite,
    ) -> BoxFuture<'_, Result<SessionIndexEntry, Error>> {
        Box::pin(self.unarchive_session(command, write))
    }

    fn delete_session_begin(
        &self,
        command: DeleteSessionBegin,
    ) -> BoxFuture<'_, Result<SessionIndexEntry, Error>> {
        Box::pin(self.delete_session_begin(command))
    }

    fn delete_session_finish(
        &self,
        command: DeleteSessionFinish,
    ) -> BoxFuture<'_, Result<Tombstone, Error>> {
        Box::pin(self.delete_session_finish(command))
    }

    fn apply_index_update(
        &self,
        update: IndexUpdate,
    ) -> BoxFuture<'_, Result<IndexUpdateOutcome, Error>> {
        Box::pin(self.apply_index_update(update))
    }

    fn set_session_open_epoch(
        &self,
        session_id: SessionId,
        epoch: Option<BootEpoch>,
    ) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(self.set_session_open_epoch(session_id, epoch))
    }

    fn set_session_availability(
        &self,
        session_id: SessionId,
        availability: SessionAvailability,
    ) -> BoxFuture<'_, Result<SessionIndexEntry, Error>> {
        Box::pin(self.set_session_availability(session_id, availability))
    }

    fn feed_position(&self) -> BoxFuture<'_, Result<FeedPosition, Error>> {
        Box::pin(self.feed_position())
    }

    fn session_list_feed_since(
        &self,
        cursor: FeedCursor,
        limit: PageLimit,
    ) -> BoxFuture<'_, Result<FeedRead<FeedChange>, Error>> {
        Box::pin(self.session_list_feed_since(cursor, limit))
    }

    fn attention_feed_since(
        &self,
        cursor: FeedCursor,
        limit: PageLimit,
    ) -> BoxFuture<'_, Result<FeedRead<AttentionEntry>, Error>> {
        Box::pin(self.attention_feed_since(cursor, limit))
    }

    fn list_attention(
        &self,
        after: Option<ChangeSeq>,
        limit: PageLimit,
    ) -> BoxFuture<'_, Result<Page<AttentionEntry, ChangeSeq>, Error>> {
        Box::pin(self.list_attention(after, limit))
    }

    fn prune_tombstones(
        &self,
        retention: TombstoneRetention,
    ) -> BoxFuture<'_, Result<TombstoneFloor, Error>> {
        Box::pin(self.prune_tombstones(retention))
    }

    fn get_device(&self, device_id: DeviceId) -> BoxFuture<'_, Result<Device, Error>> {
        Box::pin(self.get_device(device_id))
    }

    fn list_devices(&self, limit: PageLimit) -> BoxFuture<'_, Result<Vec<Device>, Error>> {
        Box::pin(self.list_devices(limit))
    }

    fn rename_device(
        &self,
        command: RenameDevice,
        write: IdempotentWrite,
    ) -> BoxFuture<'_, Result<Device, Error>> {
        Box::pin(self.rename_device(command, write))
    }

    fn revoke_device(
        &self,
        command: RevokeDevice,
        write: Option<IdempotentWrite>,
    ) -> BoxFuture<'_, Result<Device, Error>> {
        Box::pin(self.revoke_device(command, write))
    }

    fn touch_device_last_seen(
        &self,
        device_id: DeviceId,
        at: Timestamp,
    ) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(self.touch_device_last_seen(device_id, at))
    }

    fn create_invite(
        &self,
        new: NewInvite,
        write: Option<IdempotentWrite>,
    ) -> BoxFuture<'_, Result<Invite, Error>> {
        Box::pin(self.create_invite(new, write))
    }

    fn get_invite(&self, invite_id: InviteId) -> BoxFuture<'_, Result<Invite, Error>> {
        Box::pin(self.get_invite(invite_id))
    }

    fn list_invites(&self, limit: PageLimit) -> BoxFuture<'_, Result<Vec<Invite>, Error>> {
        Box::pin(self.list_invites(limit))
    }

    fn redeem_invite(&self, command: RedeemInvite) -> BoxFuture<'_, Result<RedeemOutcome, Error>> {
        Box::pin(self.redeem_invite(command))
    }

    fn cancel_invite(
        &self,
        command: CancelInvite,
        write: IdempotentWrite,
    ) -> BoxFuture<'_, Result<Invite, Error>> {
        Box::pin(self.cancel_invite(command, write))
    }

    fn prune_invites(&self, expired_before: Timestamp) -> BoxFuture<'_, Result<u64, Error>> {
        Box::pin(self.prune_invites(expired_before))
    }

    fn add_profile(
        &self,
        command: AddProfile,
        write: IdempotentWrite,
    ) -> BoxFuture<'_, Result<ModelProfile, Error>> {
        Box::pin(self.add_profile(command, write))
    }

    fn update_profile(
        &self,
        command: UpdateProfile,
        write: IdempotentWrite,
    ) -> BoxFuture<'_, Result<ModelProfile, Error>> {
        Box::pin(self.update_profile(command, write))
    }

    fn set_profile_credential(
        &self,
        command: SetProfileCredential,
        write: IdempotentWrite,
    ) -> BoxFuture<'_, Result<ModelProfile, Error>> {
        Box::pin(self.set_profile_credential(command, write))
    }

    fn begin_profile_credential_replacement(
        &self,
        command: BeginProfileCredentialReplacement,
    ) -> BoxFuture<'_, Result<CredentialRef, Error>> {
        Box::pin(self.begin_profile_credential_replacement(command))
    }

    fn publish_profile_credential_replacement(
        &self,
        command: PublishProfileCredentialReplacement,
    ) -> BoxFuture<'_, Result<ModelProfile, Error>> {
        Box::pin(self.publish_profile_credential_replacement(command))
    }

    fn abort_profile_credential_replacement(
        &self,
        command: AbortProfileCredentialReplacement,
    ) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(self.abort_profile_credential_replacement(command))
    }

    fn list_pending_profile_replacements(
        &self,
        limit: PageLimit,
    ) -> BoxFuture<'_, Result<Vec<BeginProfileCredentialReplacement>, Error>> {
        Box::pin(self.list_pending_profile_replacements(limit))
    }

    fn list_retired_credentials(
        &self,
        limit: PageLimit,
    ) -> BoxFuture<'_, Result<Vec<RetiredCredential>, Error>> {
        Box::pin(self.list_retired_credentials(limit))
    }

    fn acknowledge_retired_credential(
        &self,
        credential: CredentialRef,
    ) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(self.acknowledge_retired_credential(credential))
    }

    fn remove_profile(
        &self,
        command: RemoveProfile,
        write: IdempotentWrite,
    ) -> BoxFuture<'_, Result<Tombstone, Error>> {
        Box::pin(self.remove_profile(command, write))
    }

    fn get_profile(&self, profile_id: ProfileId) -> BoxFuture<'_, Result<ModelProfile, Error>> {
        Box::pin(self.get_profile(profile_id))
    }

    fn get_model_server(
        &self,
        address: ServerAddress,
    ) -> BoxFuture<'_, Result<ModelServer, Error>> {
        Box::pin(self.get_model_server(address))
    }

    fn list_model_servers(&self) -> BoxFuture<'_, Result<Vec<ModelServer>, Error>> {
        Box::pin(self.list_model_servers())
    }

    fn set_model_server(
        &self,
        command: SetModelServer,
    ) -> BoxFuture<'_, Result<ModelServer, Error>> {
        Box::pin(self.set_model_server(command))
    }

    fn list_profiles(&self, limit: PageLimit) -> BoxFuture<'_, Result<Vec<ProfileListing>, Error>> {
        Box::pin(self.list_profiles(limit))
    }

    fn list_credential_refs(&self) -> BoxFuture<'_, Result<Vec<CredentialRef>, Error>> {
        Box::pin(self.list_credential_refs())
    }

    fn idempotency_lookup(
        &self,
        reference: IdempotencyRef,
    ) -> BoxFuture<'_, Result<Option<IdempotencyRecord>, Error>> {
        Box::pin(self.idempotency_lookup(reference))
    }

    fn list_pending_idempotency(
        &self,
        limit: PageLimit,
    ) -> BoxFuture<'_, Result<Vec<PendingIdempotency>, Error>> {
        Box::pin(self.list_pending_idempotency(limit))
    }

    fn resolve_pending_idempotency(
        &self,
        reference: IdempotencyRef,
        resolution: PendingResolution,
    ) -> BoxFuture<'_, Result<(), Error>> {
        Box::pin(self.resolve_pending_idempotency(reference, resolution))
    }

    fn prune_idempotency(&self, created_before: Timestamp) -> BoxFuture<'_, Result<u64, Error>> {
        Box::pin(self.prune_idempotency(created_before))
    }
}
