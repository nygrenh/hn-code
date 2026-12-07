//! Acquisition order and all-or-nothing acquisition.

use hn_code_work_queue::{
    ApplyStrategy, ApplyTarget, ErrorKind, ItemPayload, Resource, ResourceKind, ResourceMode,
    ResourceRequest, ResourceSet, WorkspacePayload, admission_resources, re_exports::ProfileId,
};

use crate::fixtures::{
    commit_payload, expect_err, project, table, table_with, title_payload, turn_payload,
};

fn profile() -> ProfileId {
    ProfileId::from_bytes([3; 16])
}

fn kinds_of(set: &ResourceSet) -> Vec<ResourceKind> {
    set.iter()
        .map(|request| request.resource().kind())
        .collect()
}

#[test]
fn resource_set_iterates_in_the_fixed_global_order_whatever_the_input_order() {
    let set = ResourceSet::new([
        ResourceRequest::session_active(),
        ResourceRequest::model(profile()),
        ResourceRequest::process(),
        ResourceRequest::repo(project()),
        ResourceRequest::worktree_shared(),
    ]);
    assert_eq!(
        kinds_of(&set),
        [
            ResourceKind::Worktree,
            ResourceKind::Repo,
            ResourceKind::Process,
            ResourceKind::Model,
            ResourceKind::SessionActive,
        ]
    );
}

#[test]
fn duplicate_worktree_requests_keep_the_stronger_mode() {
    let set = ResourceSet::new([
        ResourceRequest::worktree_shared(),
        ResourceRequest::worktree_exclusive(),
    ]);
    assert_eq!(set.iter().count(), 1);
    assert!(set.contains(&ResourceRequest::worktree_exclusive()));
}

#[test]
fn stored_resource_mode_pairs_are_validated() {
    assert!(ResourceRequest::new(Resource::Worktree, ResourceMode::Shared).is_ok());
    assert!(ResourceRequest::new(Resource::Worktree, ResourceMode::Counted).is_err());
    assert!(ResourceRequest::new(Resource::Repo(project()), ResourceMode::Shared).is_err());
    assert!(ResourceRequest::new(Resource::Process, ResourceMode::Exclusive).is_err());
    assert!(ResourceRequest::new(Resource::SessionActive, ResourceMode::Counted).is_ok());
}

#[test]
fn admission_gives_turns_only_session_active_and_workspace_items_the_exclusive_worktree() {
    let session_only = ResourceSet::new([ResourceRequest::session_active()]);
    assert_eq!(
        admission_resources(&turn_payload("x"), project()),
        session_only
    );
    assert_eq!(
        admission_resources(&title_payload(), project()),
        session_only
    );
    let commit = admission_resources(&commit_payload(), project());
    assert_eq!(
        kinds_of(&commit),
        [ResourceKind::Worktree, ResourceKind::SessionActive]
    );
    assert!(commit.contains(&ResourceRequest::worktree_exclusive()));
}

#[test]
fn apply_admits_with_the_project_repo_lock() {
    let apply = ItemPayload::Workspace(WorkspacePayload::Apply {
        target: ApplyTarget::DefaultBranch,
        strategy: ApplyStrategy::FastForward,
    });
    let set = admission_resources(&apply, project());
    assert!(set.contains(&ResourceRequest::repo(project())));
}

#[test]
fn failed_acquire_all_leaves_the_table_unchanged_so_nothing_is_held_while_waiting() {
    let mut table = table_with(1, 4, 16);
    let _holding = table
        .acquire_all(&ResourceSet::new([ResourceRequest::process()]))
        .unwrap();
    let before = table.clone();
    // Worktree and repo are free, but process is not: neither may stay held.
    let wanted = ResourceSet::new([
        ResourceRequest::worktree_exclusive(),
        ResourceRequest::repo(project()),
        ResourceRequest::process(),
        ResourceRequest::session_active(),
    ]);
    assert_eq!(
        expect_err(table.acquire_all(&wanted)),
        ErrorKind::ResourceBusy {
            resource: Resource::Process
        }
    );
    assert_eq!(table, before);
}

#[test]
fn busy_error_names_the_first_blocked_resource_in_acquisition_order() {
    let mut table = table();
    let _worktree = table
        .acquire_all(&ResourceSet::new([ResourceRequest::worktree_exclusive()]))
        .unwrap();
    let _repo = table
        .acquire_all(&ResourceSet::new([ResourceRequest::repo(project())]))
        .unwrap();
    let wanted = ResourceSet::new([
        ResourceRequest::repo(project()),
        ResourceRequest::worktree_shared(),
    ]);
    assert_eq!(table.first_unavailable(&wanted), Some(Resource::Worktree));
}

#[test]
fn worktree_is_shared_by_readers_and_exclusive_against_everyone() {
    let shared = ResourceSet::new([ResourceRequest::worktree_shared()]);
    let exclusive = ResourceSet::new([ResourceRequest::worktree_exclusive()]);
    let mut table = table();
    let first = table.acquire_all(&shared).unwrap();
    let second = table.acquire_all(&shared).unwrap();
    assert!(table.acquire_all(&exclusive).is_err());
    table.release(first);
    assert!(table.acquire_all(&exclusive).is_err());
    table.release(second);
    let writer = table.acquire_all(&exclusive).unwrap();
    assert!(table.acquire_all(&shared).is_err());
    table.release(writer);
    assert!(table.acquire_all(&shared).is_ok());
}

#[test]
fn counted_resources_stop_at_capacity_per_key_and_free_on_release() {
    let other = ProfileId::from_bytes([4; 16]);
    let model = ResourceSet::new([ResourceRequest::model(profile())]);
    let mut table = table_with(8, 1, 16);
    let held = table.acquire_all(&model).unwrap();
    assert!(table.acquire_all(&model).is_err());
    let _other = table
        .acquire_all(&ResourceSet::new([ResourceRequest::model(other)]))
        .unwrap();
    table.release(held);
    assert!(table.acquire_all(&model).is_ok());
}

#[test]
fn repo_lock_is_exclusive_per_project() {
    let repo = ResourceSet::new([ResourceRequest::repo(project())]);
    let mut table = table();
    let held = table.acquire_all(&repo).unwrap();
    assert!(table.acquire_all(&repo).is_err());
    table.release(held);
    assert!(table.acquire_all(&repo).is_ok());
}

#[test]
fn session_active_slot_is_shared_by_a_sessions_items_and_needs_no_second_slot() {
    let session = ResourceSet::new([ResourceRequest::session_active()]);
    let mut table = table_with(8, 4, 1);
    let first = table.acquire_all(&session).unwrap();
    let second = table.acquire_all(&session).unwrap();
    table.release(first);
    table.release(second);
    let mut none = table_with(8, 4, 0);
    assert!(none.acquire_all(&session).is_err());
}
