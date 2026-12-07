//! Shared ordering and readiness for multi-master views.

use std::sync::Arc;

use event_records::re_exports::Timestamp;
use hn_code_client_state::view::{
    AttentionEntry, AttentionState, AttentionSummary, AttentionView, ConnectionView, Effects,
    FailureClass, MasterListPart, MasterPhase, MergedMasters, Q, SessionListView, ViewSource,
};
use id_base::{ItemId, MasterId, TurnId};
use proptest::prelude::*;

use crate::common::{PROJECT, SESSION};

fn part(id: u8, at: i64, loaded: bool, state: AttentionState) -> MasterListPart {
    let master = MasterId::from_static_pub(&[id; 32]);
    MasterListPart {
        label: Some(" ".into()),
        connection: ConnectionView {
            master,
            label: format!("Master {id}"),
            master_name: None,
            phase: MasterPhase::Ready,
            device: None,
            capabilities: Vec::new(),
            max_blob_chunk: None,
        },
        list: Arc::new(SessionListView {
            loaded,
            source: ViewSource::Cache,
            ..SessionListView::default()
        }),
        attention: Arc::new(AttentionView {
            entries: vec![AttentionEntry {
                session: Q::new(master, SESSION),
                project: PROJECT,
                seq: 1,
                at: at.try_into().unwrap(),
                state,
                resolved: None,
            }],
            loaded,
            followed: true,
        }),
    }
}

#[test]
fn no_masters_does_not_count_as_loaded() {
    let merged = MergedMasters::merge([]);
    assert!(!merged.list.loaded);
    assert!(!merged.attention.loaded);
    assert!(!merged.attention.followed);
}

proptest! {
    #[test]
    fn merge_preserves_failures_and_is_independent_of_registration_order(
        a in 0_i64..10,
        b in 0_i64..10,
        a_loaded in any::<bool>(),
        b_loaded in any::<bool>(),
    ) {
        let a = part(8, a, a_loaded, AttentionState::TurnFailed {
            turn: TurnId::from_bytes([7; 16]), class: FailureClass::ProviderBilling,
        });
        let b = part(9, b, b_loaded, AttentionState::Interrupted {
            item: ItemId::from_bytes([6; 16]), effects: Effects::Possible,
        });
        let forward = MergedMasters::merge([a.clone(), b.clone()]);
        let reverse = MergedMasters::merge([b, a]);
        prop_assert_eq!(&forward, &reverse);
        prop_assert_eq!(forward.list.loaded, a_loaded && b_loaded);
        prop_assert_eq!(forward.attention.loaded, a_loaded && b_loaded);
        let entries = &forward.attention.entries;
        prop_assert_eq!(entries.len(), 2);
        prop_assert!(entries.windows(2).all(|pair| pair[0].at >= pair[1].at));
        prop_assert!(entries.iter().all(|entry| entry.at >= Timestamp::UNIX_EPOCH));
        prop_assert_ne!(entries[0].session, entries[1].session);
        prop_assert_eq!(AttentionSummary::of(&forward.attention), AttentionSummary {
            failed: 1,
            interrupted: 1,
            ..AttentionSummary::default()
        });
    }
}
