//! Projects, profiles, pairing, devices and feed reads.
use crate::prelude::*;

use catalog::{
    Actor, ArchivedFilter, AttentionEntry, ChangeSeq, Device, DeviceStaticPub, FeedChange,
    FeedCursor, FeedPage, FeedPosition, FeedRead, MasterProfileSelection, ModelProfile, Page,
    PageLimit, ProfileListing, Project, Revision,
};
use id_base::{IdempotencyKey, ProfileId, ProjectId};
use key_store::WriteOnlySecret;

use super::MasterRuntime;
use observe_base::tracing::warn;

use crate::{
    AddProfile, AttentionItem, CommandOutcome, CreateInvite, FeedWatch, InviteCreated, PairOutcome,
    PairRequest, RegisterProject, UpdateProject, pairing, profiles, projects,
};

impl MasterRuntime {
    /// Registers a local git repository as a project. The path is canonicalized on the
    /// blocking pool; its slug comes from the name, made unique when taken.
    ///
    /// # Errors
    ///
    /// `Invalid{repo_path}` for a relative or non-UTF-8 path, `NotRepository` for a
    /// missing path or one without `.git`, `Catalog` with `Conflict{repo_path}` when it
    /// is already registered, `Conflict{name}` when another project (archived or not)
    /// has the name, `IdempotencyConflict`, `Timeout`.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn register_project(
        &self,
        command: RegisterProject,
        by: Actor,
        key: IdempotencyKey,
    ) -> Result<CommandOutcome<Project>, Error> {
        projects::register_project(&self.shared, command, by, key).await
    }

    /// Renames a project or changes its default branch. Nothing changes unless
    /// `expected_revision` is current; a success bumps the revision and the session-list
    /// feed.
    ///
    /// # Errors
    ///
    /// `Catalog` with `Invalid{update}` when it changes nothing, `NotFound{Project}`,
    /// `PreconditionFailed{ProjectArchived}` for an archived project, `Conflict{name}`
    /// when another project has the name, or `IdempotencyConflict`; `StaleRevision` with
    /// the current revision, `Timeout`. A failed update changes nothing.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn update_project(
        &self,
        command: UpdateProject,
        by: Actor,
        key: IdempotencyKey,
    ) -> Result<CommandOutcome<Project>, Error> {
        projects::update_project(&self.shared, command, by, key).await
    }

    /// Archives a project whose sessions are all archived or deleted. Archiving an
    /// archived project keeps its first attribution.
    ///
    /// # Errors
    ///
    /// `Catalog` with `NotFound{Project}`, `PreconditionFailed{ActiveSessions}` while a
    /// session is not archived, or `IdempotencyConflict`; `Timeout`. A failed archive
    /// changes nothing.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn archive_project(
        &self,
        project_id: ProjectId,
        by: Actor,
        key: IdempotencyKey,
    ) -> Result<CommandOutcome<Project>, Error> {
        projects::archive_project(&self.shared, project_id, by, key).await
    }

    /// Unarchives an archived project. Nothing changes unless `expected_revision` is
    /// current; a success bumps the revision and the session-list feed. A replayed key
    /// returns the current project.
    ///
    /// # Errors
    ///
    /// `Catalog` with `NotFound{Project}`, `PreconditionFailed{ProjectOpen}` with the
    /// current revision when it is not archived, or `IdempotencyConflict`;
    /// `StaleRevision` with the current revision; `Timeout`. A failed unarchive changes
    /// nothing.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn unarchive_project(
        &self,
        project_id: ProjectId,
        expected_revision: Revision,
        by: Actor,
        key: IdempotencyKey,
    ) -> Result<CommandOutcome<Project>, Error> {
        projects::unarchive_project(&self.shared, project_id, expected_revision, by, key).await
    }

    /// Lists projects in registration order.
    ///
    /// # Errors
    ///
    /// `Catalog`, `Timeout`.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn list_projects(
        &self,
        archived: ArchivedFilter,
        limit: PageLimit,
    ) -> Result<Vec<Project>, Error> {
        self.shared
            .call(
                self.shared.store().list_projects(archived, limit),
                "projects not listed",
            )
            .await
    }

    /// Adds a model profile; its secret goes to the key store and is never returned.
    ///
    /// # Errors
    ///
    /// `Catalog` with `Conflict{name}` or `IdempotencyConflict`, `KeyStore` when the
    /// secret cannot be stored, `Timeout`. A secret written before a failed insert is
    /// deleted, or removed at the next start.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn add_profile(
        &self,
        command: AddProfile,
        by: Actor,
        key: IdempotencyKey,
    ) -> Result<CommandOutcome<ModelProfile>, Error> {
        profiles::add_profile(&self.shared, command, by, key).await
    }

    /// Replaces a profile's secret.
    ///
    /// # Errors
    ///
    /// `Catalog` with `NotFound{Profile}`, `KeyStore`, `Timeout`.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn set_profile_secret(
        &self,
        profile_id: ProfileId,
        secret: WriteOnlySecret,
        by: Actor,
        key: IdempotencyKey,
    ) -> Result<CommandOutcome<ModelProfile>, Error> {
        let outcome = profiles::set_profile_secret(&self.shared, profile_id, secret, by, key).await;
        self.models.invalidate(profile_id);
        outcome
    }

    /// Removes a profile nothing references, then its secret.
    ///
    /// # Errors
    ///
    /// `Catalog` with `PreconditionFailed{ProfileInUse}` while a session default or the
    /// master selection references it, `NotFound{Profile}`, `Timeout`.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn remove_profile(
        &self,
        profile_id: ProfileId,
        by: Actor,
        key: IdempotencyKey,
    ) -> Result<CommandOutcome<()>, Error> {
        let outcome = profiles::remove_profile(&self.shared, profile_id, by, key).await;
        self.models.invalidate(profile_id);
        outcome
    }

    /// Lists profiles with their usage counts; secrets are not read.
    ///
    /// # Errors
    ///
    /// `Catalog`, `Timeout`.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn list_profiles(&self, limit: PageLimit) -> Result<Vec<ProfileListing>, Error> {
        profiles::list_profiles(&self.shared, limit).await
    }

    /// Sets the profile new sessions and default-less turns use.
    ///
    /// # Errors
    ///
    /// `Catalog` with `NotFound{Profile}`, `Timeout`.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn set_default_profile(&self, profile: Option<ProfileId>) -> Result<(), Error> {
        let store = self.shared.store();
        let current = self
            .shared
            .call(store.load_master(), "master read failed")
            .await?
            .map(|master| master.parts().title_profile);
        let selection = MasterProfileSelection {
            default_profile: profile,
            title_profile: current.flatten(),
        };
        self.shared
            .call(
                store.set_master_profiles(selection),
                "default profile not set",
            )
            .await
            .map(drop)
    }

    /// Creates a single-use invite. `key` is `None` for the local `tau-master invite`.
    /// The code is returned once and never stored; a replay returns no code.
    ///
    /// # Errors
    ///
    /// `Catalog` with `LimitExceeded{Invites}` or `IdempotencyConflict`, `Entropy`,
    /// `Timeout`.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn create_invite(
        &self,
        command: CreateInvite,
        by: Actor,
        key: Option<IdempotencyKey>,
    ) -> Result<CommandOutcome<InviteCreated>, Error> {
        let static_pub = *self.identity.public_key().as_bytes();
        pairing::create_invite(&self.shared, static_pub, command, by, key).await
    }

    /// Redeems an invite for the connection's device key. A wrong code burns an attempt
    /// and is a `Rejected` outcome, not an error.
    ///
    /// # Errors
    ///
    /// `Catalog` with `NotFound{Invite}`, or `Conflict{static_pub}` for a key already
    /// recorded, which burns nothing; `Timeout`.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn redeem_invite(&self, request: PairRequest) -> Result<PairOutcome, Error> {
        pairing::redeem_invite(&self.shared, request, crate::startup::now()?).await
    }

    /// Checks that a connection's static key belongs to a paired, unrevoked device.
    ///
    /// # Errors
    ///
    /// `Catalog` with `NotFound{Device}` for an unknown key or `DeviceRevoked`, `Timeout`.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn authorize_device(&self, static_pub: DeviceStaticPub) -> Result<Device, Error> {
        pairing::authorize_device(&self.shared, static_pub).await
    }

    /// Lists devices, revoked ones included.
    ///
    /// # Errors
    ///
    /// `Catalog`, `Timeout`.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn list_devices(&self, limit: PageLimit) -> Result<Vec<Device>, Error> {
        self.shared
            .call(
                self.shared.store().list_devices(limit),
                "devices not listed",
            )
            .await
    }

    /// Wakes after catalog commits that may move the session-list or attention feed.
    pub fn feed_watch(&self) -> FeedWatch {
        self.shared.feeds.watch()
    }

    /// The feed floor and head; read before a snapshot.
    ///
    /// # Errors
    ///
    /// `Catalog`, `Timeout`.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn feed_position(&self) -> Result<FeedPosition, Error> {
        self.shared
            .call(
                self.shared.store().feed_position(),
                "feed position not read",
            )
            .await
    }

    /// Reads the session-list feed after `cursor` (projects, sessions, removals).
    ///
    /// # Errors
    ///
    /// `Catalog`, `Timeout`.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn session_list_since(
        &self,
        cursor: FeedCursor,
        limit: PageLimit,
    ) -> Result<FeedRead<FeedChange>, Error> {
        self.shared
            .call(
                self.shared.store().session_list_feed_since(cursor, limit),
                "session feed not read",
            )
            .await
    }

    /// Reads the attention feed after `cursor`.
    ///
    /// # Errors
    ///
    /// `Catalog`, `Timeout`.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn attention_since(
        &self,
        cursor: FeedCursor,
        limit: PageLimit,
    ) -> Result<FeedRead<AttentionItem>, Error> {
        let read = self
            .shared
            .call(
                self.shared.store().attention_feed_since(cursor, limit),
                "attention feed not read",
            )
            .await?;
        Ok(match read {
            FeedRead::Changes(page) => FeedRead::Changes(FeedPage {
                items: decode_attention(page.items),
                next: page.next,
                more: page.more,
            }),
            FeedRead::SnapshotRequired => FeedRead::SnapshotRequired,
        })
    }

    /// Pages sessions that need attention, for an attention snapshot.
    ///
    /// # Errors
    ///
    /// `Catalog`, `Timeout`.
    ///
    /// # Panics
    ///
    /// Never panics.
    pub async fn list_attention(
        &self,
        after: Option<ChangeSeq>,
        limit: PageLimit,
    ) -> Result<Page<AttentionItem, ChangeSeq>, Error> {
        let page = self
            .shared
            .call(
                self.shared.store().list_attention(after, limit),
                "attention not listed",
            )
            .await?;
        Ok(Page {
            items: decode_attention(page.items),
            next: page.next,
        })
    }
}

/// Decodes stored entries; one this runtime cannot read is logged and left out.
fn decode_attention(entries: Vec<AttentionEntry>) -> Vec<AttentionItem> {
    entries
        .into_iter()
        .filter_map(|entry| {
            let session = entry.session_id;
            let item = AttentionItem::from_entry(entry);
            if item.is_none() {
                warn!(session = %session, "attention detail not readable");
            }
            item
        })
        .collect()
}
