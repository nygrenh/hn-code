//! Turn tree navigation, active-path projection, and history intents.

use event_records::{ActiveBranchSet, BranchCause, ExtList};
use hn_code_client_state::view::{
    BranchPosition, Mode, Mutation, ProfileChange, SessionChange, SessionView, TurnOverrides,
};
use id_base::{ItemId, ProfileId, TurnId};
use proptest::prelude::*;
use protocol::{ClientBody, ServerBody, SessionEvents};

use crate::common::{Chain, Harness, SESSION, master, qsession, session_changes, turn_started};
use crate::fixtures::{item_id, request};

const ROOT: TurnId = TurnId::from_bytes([50; 16]);
const REGEN: TurnId = TurnId::from_bytes([51; 16]);
const CHILD: TurnId = TurnId::from_bytes([52; 16]);

pub(crate) fn set_leaf(chain: &mut Chain, leaf: TurnId) -> protocol::WireEvent {
    chain.event(
        ActiveBranchSet {
            leaf_turn_id: leaf,
            item_id: Some(ItemId::from_bytes([1; 16])),
            cause: BranchCause::BranchStarted,
            ext: ExtList::empty(),
        }
        .into(),
    )
}

/// Root, a regenerated sibling made active, and a child under the sibling.
fn tree() -> (Harness, protocol::SubId, Chain) {
    let mut harness = Harness::ready();
    let sub = harness.open_session();
    let mut chain = Chain::new(SESSION);
    let events = vec![
        chain.genesis(master()),
        chain.event(turn_started(ROOT, None, None)),
        chain.event(turn_started(REGEN, None, Some(ROOT))),
        set_leaf(&mut chain, REGEN),
        chain.event(turn_started(CHILD, Some(REGEN), None)),
    ];
    harness.push(sub, ServerBody::SessionEvents(SessionEvents { events }));
    (harness, sub, chain)
}

#[test]
fn regenerate_branches_and_the_active_path_follows_the_leaf() {
    let (harness, ..) = tree();
    let view = harness.session_view();
    assert_eq!(view.active_leaf, Some(CHILD));
    assert_eq!(view.active_path, [REGEN, CHILD]);
    let siblings: Vec<TurnId> = view.siblings(ROOT).iter().map(|turn| turn.id).collect();
    assert_eq!(siblings, [ROOT, REGEN]);
    assert_eq!(
        view.branch_position(REGEN),
        Some(BranchPosition { index: 1, count: 2 })
    );
    assert_eq!(view.children(Some(REGEN)).count(), 1);
    assert!(view.is_on_active_path(REGEN) && !view.is_on_active_path(ROOT));
    let leaves: Vec<TurnId> = view.leaves().map(|turn| turn.id).collect();
    assert_eq!(leaves, [ROOT, CHILD]);
}

#[test]
fn positions_of_all_turns_match_the_position_of_each() {
    let (harness, ..) = tree();
    let view = harness.session_view();
    let positions = view.branch_positions();
    assert_eq!(positions.len(), view.turns.len());
    for turn in &view.turns {
        assert_eq!(
            positions.get(&turn.id).copied(),
            view.branch_position(turn.id)
        );
    }
}

#[test]
fn other_branches_are_browsable_locally() {
    let (harness, ..) = tree();
    let view = harness.session_view();
    assert_eq!(view.path_to(ROOT), [ROOT]);
    assert_eq!(view.path_to(CHILD), [REGEN, CHILD]);
    assert!(view.path_to(TurnId::from_bytes([99; 16])).is_empty());
    assert_eq!(view.newest_leaf_from(REGEN), Some(CHILD));
    assert_eq!(view.newest_leaf_from(ROOT), Some(ROOT));
    assert_eq!(
        view.active_leaf,
        Some(CHILD),
        "browsing changes nothing shared"
    );
}

#[test]
fn active_turns_follow_the_path_whatever_order_the_turns_are_in() {
    let (harness, ..) = tree();
    let mut view = harness.session_view();
    let ids = |view: &SessionView| -> Vec<TurnId> { view.active_turns().map(|t| t.id).collect() };
    assert_eq!(ids(&view), [REGEN, CHILD]);
    view.turns.reverse();
    assert_eq!(ids(&view), [REGEN, CHILD]);
    // An unknown id is skipped without losing the ones after it.
    view.active_path.insert(1, TurnId::from_bytes([99; 16]));
    assert_eq!(ids(&view), [REGEN, CHILD]);
}

#[test]
fn switching_back_moves_the_shared_path_and_announces_it() {
    let (mut harness, sub, mut chain) = tree();
    let effects = harness.push(
        sub,
        ServerBody::SessionEvents(SessionEvents {
            events: vec![set_leaf(&mut chain, ROOT)],
        }),
    );
    assert!(session_changes(&effects).contains(&&SessionChange::ActiveBranch(Some(ROOT))));
    assert_eq!(harness.session_view().active_path, [ROOT]);
}

#[test]
fn branch_and_retry_intents_send_their_items() {
    let mut harness = Harness::ready();
    let profile = ProfileId::from_bytes([4; 16]);
    let overrides = TurnOverrides {
        profile: Some(profile),
        mode: Some(Mode::Plan),
    };
    let (_, effects) = harness.mutate(Mutation::Regenerate {
        session: qsession(),
        turn: ROOT,
        overrides,
    });
    let (_, body) = request(&effects, |body| {
        matches!(body, ClientBody::EnqueueRegenerate(_))
    });
    let ClientBody::EnqueueRegenerate(regen) = body else {
        panic!("matched above");
    };
    assert_eq!(regen.item.turn_id, ROOT);
    assert_eq!(regen.item.overrides.profile, Some(profile));
    assert_eq!(regen.item.overrides.mode.map(|mode| mode.get()), Some(2));

    let (_, effects) = harness.mutate(Mutation::EditAndResend {
        session: qsession(),
        turn: ROOT,
        markdown: String::from("better question"),
        overrides: TurnOverrides::default(),
    });
    let (_, body) = request(&effects, |body| {
        matches!(body, ClientBody::EnqueueEditAndResend(_))
    });
    assert!(matches!(body, ClientBody::EnqueueEditAndResend(edit)
        if matches!(&edit.item.content, protocol::MessageContent::Inline { markdown } if markdown == "better question")));

    let (_, effects) = harness.mutate(Mutation::Retry {
        session: qsession(),
        item: item_id(5),
        overrides: None,
    });
    let (_, body) = request(&effects, |body| matches!(body, ClientBody::EnqueueRetry(_)));
    assert!(
        matches!(body, ClientBody::EnqueueRetry(retry) if retry.item_id == item_id(5) && retry.overrides.is_none())
    );

    let (_, effects) = harness.mutate(Mutation::SetActiveBranch {
        session: qsession(),
        leaf: REGEN,
    });
    let (_, body) = request(&effects, |body| {
        matches!(body, ClientBody::EnqueueSetActiveBranch(_))
    });
    assert!(
        matches!(body, ClientBody::EnqueueSetActiveBranch(set) if set.item.leaf_turn_id == REGEN)
    );
}

#[test]
fn policy_and_title_intents_send_their_items() {
    let mut harness = Harness::ready();
    let (_, effects) = harness.mutate(Mutation::SetPolicy {
        session: qsession(),
        mode: Some(Mode::Ask),
        default_profile: ProfileChange::Clear,
        add_rules: Vec::new(),
        remove_rules: vec![id_base::RuleId::from_bytes([3; 16])],
        approval_timeout: hn_code_client_state::view::ApprovalTimeoutChange::Seconds(60),
    });
    let (_, body) = request(&effects, |body| {
        matches!(body, ClientBody::EnqueueSetPolicy(_))
    });
    let ClientBody::EnqueueSetPolicy(policy) = body else {
        panic!("matched above");
    };
    assert_eq!(policy.item.default_profile, protocol::ProfileChoice::Clear);
    assert_eq!(
        policy.item.approval_timeout,
        protocol::TimeoutChoice::Set(60)
    );
    assert_eq!(policy.item.remove_rules.len(), 1);

    let (_, effects) = harness.mutate(Mutation::GenerateTitle {
        session: qsession(),
    });
    request(&effects, |body| {
        matches!(body, ClientBody::EnqueueGenerateTitle(_))
    });
}

#[test]
fn approval_timeout_out_of_range_is_refused_locally() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.mutate(Mutation::SetPolicy {
        session: qsession(),
        mode: None,
        default_profile: ProfileChange::Keep,
        add_rules: Vec::new(),
        remove_rules: Vec::new(),
        approval_timeout: hn_code_client_state::view::ApprovalTimeoutChange::Seconds(5),
    });
    assert!(matches!(
        crate::common::statuses(&effects, id).as_slice(),
        [hn_code_client_state::view::IntentStatus::Failed(
            hn_code_client_state::view::IntentFailure::InvalidRequest { .. }
        )]
    ));
}

proptest! {
    /// For any tree built in start order, the active path walks parents from
    /// the leaf, and every turn's path ends at itself.
    #[test]
    fn active_path_is_the_parent_walk_from_the_leaf(
        parents in prop::collection::vec(any::<prop::sample::Index>(), 1..24),
        pick in any::<prop::sample::Index>(),
    ) {
        let mut harness = Harness::ready();
        let sub = harness.open_session();
        let mut chain = Chain::new(SESSION);
        let ids: Vec<TurnId> = (0..=parents.len())
            .map(|index| TurnId::from_bytes([u8::try_from(index + 100).unwrap(); 16]))
            .collect();
        let mut events = vec![chain.genesis(master()), chain.event(turn_started(ids[0], None, None))];
        let mut parent_of = vec![None];
        for (index, choice) in parents.iter().enumerate() {
            let parent = ids[choice.index(index + 1)];
            parent_of.push(Some(parent));
            events.push(chain.event(turn_started(ids[index + 1], Some(parent), None)));
        }
        let leaf = ids[pick.index(ids.len())];
        events.push(set_leaf(&mut chain, leaf));
        harness.push(sub, ServerBody::SessionEvents(SessionEvents { events }));
        let view = harness.session_view();
        let mut expected = Vec::new();
        let mut current = Some(leaf);
        while let Some(turn) = current {
            expected.push(turn);
            current = parent_of[ids.iter().position(|id| *id == turn).unwrap()];
        }
        expected.reverse();
        prop_assert_eq!(&view.active_path, &expected);
        for id in &ids {
            let path = view.path_to(*id);
            prop_assert_eq!(path.last(), Some(id));
        }
    }
}
