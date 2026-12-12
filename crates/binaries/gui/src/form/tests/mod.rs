//! Draft and submission contracts exercised independently of their views.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::MasterId;
use client_state::view::{IntentId, Q};

use crate::app::{LayerId, LayerStack};

use super::{Binding, Draft, Failure, FieldIssue, PhaseState, Purpose, Submission, Validate};

#[derive(Debug, Eq, PartialEq)]
enum Field {
    Name,
}

#[derive(Debug, Eq, PartialEq)]
enum Issue {
    Blank,
}

struct Inputs {
    name: String,
    secret: String,
}

impl Validate for Inputs {
    type Field = Field;
    type Issue = Issue;

    fn validate(&self) -> Vec<FieldIssue<Field, Issue>> {
        if self.name.trim().is_empty() {
            vec![FieldIssue {
                field: Field::Name,
                issue: Issue::Blank,
            }]
        } else {
            Vec::new()
        }
    }
}

#[test]
fn draft_tracks_reverts_and_acknowledgements_without_copying_its_secret() {
    let mut draft = Draft::new(
        Inputs {
            name: "old name".into(),
            secret: String::new(),
        },
        "old name".to_owned(),
    );
    let dirty = |draft: &Draft<Inputs, String>| {
        draft.is_dirty_by(|input| input.name.clone()) || !draft.values().secret.is_empty()
    };
    assert!(!dirty(&draft));
    draft.values_mut().name.clear();
    assert!(dirty(&draft));
    assert_eq!(
        draft.values().validate(),
        vec![FieldIssue {
            field: Field::Name,
            issue: Issue::Blank,
        }]
    );
    draft.values_mut().name = draft.baseline().clone();
    assert!(!dirty(&draft));
    draft.values_mut().name = "new name".into();
    draft.values_mut().secret = "sensitive input".into();
    assert!(draft.values().validate().is_empty());
    draft.acknowledge("new name".to_owned());
    assert!(dirty(&draft), "the secret remains unacknowledged");
    let debug = format!("{draft:?}");
    assert!(debug.contains("Draft"));
    assert!(!debug.contains("sensitive input"));
    assert!(!debug.contains("new name"));
    draft.values_mut().secret.clear();
    assert!(!dirty(&draft));
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    Fields,
    Key,
}

fn mounted_owners() -> (LayerId, LayerId) {
    let mut stack = LayerStack::default();
    stack.set_sidebar(true);
    let first = stack.focus_key().unwrap();
    stack.set_sidebar(false);
    stack.set_sidebar(true);
    let next = stack.focus_key().unwrap();
    assert_ne!(first, next);
    (first, next)
}

fn binding(owner: LayerId, master: u8, intent: u64) -> Binding {
    Binding {
        owner,
        intent: Q::new(MasterId::from_bytes([master; 32]), IntentId::new(intent)),
    }
}

#[test]
fn acknowledgements_match_the_phase_owner_master_and_intent() {
    let (owner, replacement) = mounted_owners();
    let fields = binding(owner, 1, 21);
    let wrong_master = binding(owner, 2, 21);
    let wrong_intent = binding(owner, 1, 99);
    let wrong_owner = binding(replacement, 1, 21);
    let key = binding(owner, 1, 22);
    let mut submit = Submission::<_, Issue>::new(owner, [Phase::Fields, Phase::Key]);

    assert_eq!(submit.begin(&Phase::Key), None);
    assert_eq!(submit.begin(&Phase::Fields), Some(Purpose::Mutate));
    assert_eq!(submit.begin(&Phase::Fields), None);
    assert!(!submit.bind(&Phase::Fields, wrong_owner));
    assert!(submit.bind(&Phase::Fields, fields));
    assert!(!submit.bind(&Phase::Fields, wrong_intent));
    for wrong in [wrong_master, wrong_intent, wrong_owner] {
        assert!(!submit.committed(&Phase::Fields, wrong));
    }
    assert!(!submit.committed(&Phase::Key, fields));
    assert!(submit.committed(&Phase::Fields, fields));
    assert_eq!(submit.begin(&Phase::Key), Some(Purpose::Mutate));
    assert!(submit.bind(&Phase::Key, key));
    assert!(!submit.committed(&Phase::Fields, fields));
    assert!(!submit.committed(&Phase::Key, fields));
    assert!(submit.committed(&Phase::Key, key));
    assert_eq!(submit.current(), None);
    assert_eq!(
        submit.phases(),
        &[
            (Phase::Fields, PhaseState::Committed),
            (Phase::Key, PhaseState::Committed),
        ]
    );
}

#[test]
fn first_failure_blocks_later_work_and_a_key_retry_keeps_committed_fields() {
    let (owner, _) = mounted_owners();
    let first = binding(owner, 1, 1);
    let key = binding(owner, 1, 2);
    let retry = binding(owner, 1, 3);
    let mut submit = Submission::new(owner, [Phase::Fields, Phase::Key]);

    assert_eq!(submit.begin(&Phase::Fields), Some(Purpose::Mutate));
    assert!(submit.dispatch_failed(&Phase::Fields, Issue::Blank));
    assert_eq!(submit.begin(&Phase::Key), None);
    assert_eq!(submit.begin(&Phase::Fields), Some(Purpose::Mutate));
    assert!(submit.bind(&Phase::Fields, first));
    assert!(submit.committed(&Phase::Fields, first));
    assert_eq!(submit.begin(&Phase::Key), Some(Purpose::Mutate));
    assert!(submit.bind(&Phase::Key, key));
    assert!(submit.failed(&Phase::Key, key, Failure::Retry(Issue::Blank)));
    assert_eq!(
        submit.phases(),
        &[
            (Phase::Fields, PhaseState::Committed),
            (Phase::Key, PhaseState::Failed(Failure::Retry(Issue::Blank))),
        ]
    );
    assert_eq!(submit.begin(&Phase::Fields), None);
    assert_eq!(submit.begin(&Phase::Key), Some(Purpose::Mutate));
    assert!(submit.bind(&Phase::Key, retry));
    assert!(!submit.committed(&Phase::Key, key));
    assert!(submit.committed(&Phase::Key, retry));
}

#[test]
fn uncertain_requests_accept_late_replies_and_keep_verification_gated() {
    let (owner, _) = mounted_owners();
    let original = binding(owner, 1, 1);
    let first_check = binding(owner, 1, 2);
    let last_check = binding(owner, 1, 3);
    let mut submit = Submission::<_, Issue>::new(owner, [Phase::Fields]);

    assert_eq!(submit.begin(&Phase::Fields), Some(Purpose::Mutate));
    assert!(submit.bind(&Phase::Fields, original));
    assert!(submit.mark_uncertain(&Phase::Fields, original));
    assert_eq!(submit.begin(&Phase::Fields), None);
    assert!(submit.committed(&Phase::Fields, original));

    let mut submit = Submission::<_, Issue>::new(owner, [Phase::Fields]);
    assert_eq!(submit.begin(&Phase::Fields), Some(Purpose::Mutate));
    assert!(submit.bind(&Phase::Fields, original));
    assert!(!submit.verified_for_retry(&Phase::Fields, original));
    assert!(submit.failed(&Phase::Fields, original, Failure::Verify(Issue::Blank)));
    assert_eq!(submit.begin(&Phase::Fields), Some(Purpose::Verify));
    assert!(submit.dispatch_failed(&Phase::Fields, Issue::Blank));
    assert_eq!(submit.begin(&Phase::Fields), Some(Purpose::Verify));
    assert!(submit.bind(&Phase::Fields, first_check));
    assert!(!submit.committed(&Phase::Fields, original));
    assert!(submit.failed(&Phase::Fields, first_check, Failure::Retry(Issue::Blank)));
    assert_eq!(submit.begin(&Phase::Fields), Some(Purpose::Verify));
    assert!(submit.bind(&Phase::Fields, last_check));
    assert!(submit.verified_for_retry(&Phase::Fields, last_check));
    assert_eq!(submit.begin(&Phase::Fields), Some(Purpose::Mutate));
}

#[test]
fn submission_keeps_its_committed_prefix_under_interleaved_and_repeated_events() {
    enum Event {
        Begin,
        Bind,
        Commit(Binding),
        Fail,
        Uncertain,
        VerifyAbsent,
    }

    let (owner, replacement) = mounted_owners();
    let exact = binding(owner, 1, 21);
    let wrong = binding(replacement, 1, 21);
    let alphabet = [
        Event::Begin,
        Event::Bind,
        Event::Commit(exact),
        Event::Commit(wrong),
        Event::Fail,
        Event::Uncertain,
        Event::VerifyAbsent,
    ];
    let phases = [Phase::Fields, Phase::Key];
    let choices = alphabet.len() * phases.len();
    for mut sequence in 0..choices.pow(4) {
        let mut submit = Submission::new(owner, phases);
        let mut committed = 0;
        for _ in 0..4 {
            let phase = *phases.get(sequence % phases.len()).unwrap();
            let event = alphabet
                .get((sequence / phases.len()) % alphabet.len())
                .unwrap();
            sequence /= choices;
            match event {
                Event::Begin => {
                    let _ = submit.begin(&phase);
                }
                Event::Bind => {
                    submit.bind(&phase, exact);
                }
                Event::Commit(candidate) => {
                    let matches = submit.current().is_some_and(|(current, state)| {
                        *current == phase
                            && matches!(state, PhaseState::Waiting { binding, .. } | PhaseState::Uncertain { binding, .. } if binding == candidate)
                    });
                    assert_eq!(submit.committed(&phase, *candidate), matches);
                    if matches {
                        committed += 1;
                    }
                }
                Event::Fail => {
                    submit.failed(&phase, exact, Failure::Verify(Issue::Blank));
                }
                Event::Uncertain => {
                    submit.mark_uncertain(&phase, exact);
                }
                Event::VerifyAbsent => {
                    submit.verified_for_retry(&phase, exact);
                }
            }
            for (index, (_, state)) in submit.phases().iter().enumerate() {
                assert_eq!(matches!(state, PhaseState::Committed), index < committed);
            }
        }
    }
}
