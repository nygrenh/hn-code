//! Context roots through the store: write, read, select, reload and rebuild.
use event_records::{BlobRef, BoundedText, BoundedVec, Content, MediaType};
use session::{
    Anchor, AutoHold, CompletionPath, ContextStart, ErrorKind, KeptMessage, PlanText, ReadFrom,
    RootPlace, RootSeed, RootText, SessionDb, SessionEntity,
    re_exports::{BlobDigest, TurnId},
};
use sqlx::sqlite::SqliteConnection;
use work_queue::{ItemPayload, PlanStart, TurnPayload};

use crate::{
    plans::{PLAN_BODY, PLAN_TITLE},
    rebuild::{assert_rebuild_matches, comparable},
    roots::{KEEP, WHOLE, before, round, start},
    schema_log::begin_deferred,
    support::{Fixture, assert_corrupt, kind_of},
};

async fn starts(fixture: &Fixture, turn: TurnId) -> (ContextStart, ContextStart) {
    let snapshot = fixture.db.load().await.expect("load");
    let row = snapshot
        .turns
        .iter()
        .find(|row| row.turn_id == turn)
        .expect("the turn");
    (row.entry, row.exit)
}

/// Checks reloads, rebuilds and reads of everything written so far.
async fn assert_stored(fixture: &Fixture) {
    fixture.assert_reloads().await;
    fixture.assert_reads_match_a_full_walk().await;
    assert_rebuild_matches(fixture).await;
}

#[tokio::test]
async fn a_summary_is_read_instead_of_what_it_covers() {
    let mut fixture = Fixture::new().await;
    let first = fixture.turn_of(1).await;
    let second = fixture.turn_of(3).await;
    let message = fixture.branch(second).await[0].messages[0].clone();
    let mut event = fixture.summary(RootPlace::AfterTurn(second), round(second, 2));
    event.root.kept = BoundedVec::new(vec![KeptMessage {
        message: message.message_id,
        kept_bytes: std::num::NonZeroU32::new(3),
    }])
    .unwrap();
    let id = event.root.head.id;
    fixture.commit_summary(event).await;
    let after = start(Some(id), AutoHold::None);
    let none = ContextStart::default();
    assert_eq!(starts(&fixture, second).await, (none, after));

    let view = fixture.db.read_context(second, WHOLE, KEEP).await.unwrap();
    let root = view.root.expect("the root");
    assert_eq!((root.id, root.anchor), (id, round(second, 2)));
    let RootText::Summary { text, carried_plan } = root.text else {
        panic!("a summary");
    };
    assert_eq!(
        text,
        Content::Inline(BoundedText::new("a summary").unwrap())
    );
    assert_eq!(carried_plan, None);
    assert_eq!(root.kept.len(), 1);
    assert_eq!(root.kept[0].message, message);
    assert_eq!(root.kept[0].kept_bytes.map(|it| it.get()), Some(3));
    assert_eq!(view.turns.len(), 1);
    assert_eq!(view.turns[0].covered_rounds, 2);
    assert!(view.turns[0].messages.is_empty());
    assert_eq!(view.turns[0].rounds[0].round, 3);

    let earlier = fixture.db.read_context(first, WHOLE, KEEP).await.unwrap();
    assert_eq!(earlier.root, None);
    assert_stored(&fixture).await;
}

#[tokio::test]
async fn requests_measure_the_root_they_used() {
    let mut fixture = Fixture::new().await;
    let first = fixture.turn_of(1).await;
    let root = fixture
        .summarise(RootPlace::AfterTurn(first), Anchor::Turn(first))
        .await;
    let second = fixture.turn_of(1).await;
    let view = fixture.db.read_context(second, WHOLE, KEEP).await.unwrap();
    let measured = &view.turns[0].rounds[0].measured;
    assert_eq!(measured.root, Some(root));
    assert_eq!((measured.context_bytes, measured.usage.input), (10, 3));
    let before = fixture.db.read_turn(first).await.unwrap();
    assert_eq!(before.rounds[0].measured.root, None);
}

#[tokio::test]
async fn an_undo_reads_everything_again_and_survives_a_rebuild() {
    let mut fixture = Fixture::new().await;
    let first = fixture.turn_of(2).await;
    let place = RootPlace::AfterTurn(first);
    let one = fixture.summarise(place, round(first, 1)).await;
    let two = fixture.summarise(place, round(first, 2)).await;
    for (root, hold, left) in [
        (Some(one), AutoHold::UntilFull, 1),
        (None, AutoHold::UntilFull, 2),
        (Some(two), AutoHold::None, 0),
    ] {
        let chosen = start(root, hold);
        let plan = fixture.select(first, chosen).unwrap();
        fixture.commit(plan).await;
        assert_eq!(starts(&fixture, first).await.1, chosen);
        let view = fixture.db.read_context(first, WHOLE, KEEP).await.unwrap();
        let rounds: usize = view.turns.iter().map(|turn| turn.rounds.len()).sum();
        assert_eq!(rounds, left);
        assert_stored(&fixture).await;
    }
}

#[tokio::test]
async fn a_regenerate_starts_where_the_replaced_turn_did() {
    let mut fixture = Fixture::new().await;
    let first = fixture.turn_of(1).await;
    let (item, second) = fixture.start_turn().await;
    let opening = fixture
        .summarise(before(second, 1), Anchor::Turn(first))
        .await;
    fixture.run_rounds(second, 1).await;
    let middle = fixture.summarise(before(second, 2), round(second, 1)).await;
    fixture.assert_reloads().await;
    fixture.run_rounds(second, 1).await;
    fixture.complete(item, CompletionPath::Completed).await;
    let (opening, middle) = (
        start(Some(opening), AutoHold::None),
        start(Some(middle), AutoHold::None),
    );
    assert_eq!(starts(&fixture, second).await, (opening, middle));

    let again = ItemPayload::Turn(TurnPayload::Regenerate { turn: second });
    let item = fixture.enqueue(again).await;
    let again = fixture.claim(item).await;
    fixture.complete(item, CompletionPath::Completed).await;
    assert_eq!(starts(&fixture, again).await, (opening, opening));
    assert_stored(&fixture).await;
}

#[tokio::test]
async fn a_fresh_start_reads_its_plan_and_its_turns() {
    let mut fixture = Fixture::new().await;
    let (planning, id) = fixture.plan_turn().await;
    let talk = fixture.turn_of(1).await;
    fixture.switch_to(planning).await;
    let item = fixture.accept(id, PlanStart::Fresh).await;
    let turn = fixture.carry_out(item).await;
    let root = fixture.in_effect(turn).expect("a root");
    fixture.assert_reloads().await;
    fixture.run_rounds(turn, 2).await;
    fixture.complete(item, CompletionPath::Completed).await;
    let view = fixture.db.read_context(turn, WHOLE, KEEP).await.unwrap();
    let read = view.root.as_ref().expect("the root");
    assert_eq!((read.id, read.anchor), (root, Anchor::Turn(planning)));
    let plan = PlanText {
        plan_id: id,
        title: PLAN_TITLE.to_owned(),
        body: PLAN_BODY.to_owned(),
    };
    assert_eq!(read.text, RootText::Plan(plan.clone()));
    assert_eq!(view.turns.len(), 1);
    assert_eq!(view.turns[0].turn.plan_id, Some(id));

    // A summary of the plan's own turn carries the plan on.
    let mut event = fixture.summary(RootPlace::AfterTurn(turn), round(turn, 1));
    if let RootSeed::Summary { carried_plan, .. } = &mut event.root.seed {
        *carried_plan = Some(id);
    }
    fixture.commit_summary(event).await;
    let view = fixture.db.read_context(turn, WHOLE, KEEP).await.unwrap();
    let RootText::Summary { carried_plan, .. } = view.root.unwrap().text else {
        panic!("a summary");
    };
    assert_eq!(carried_plan, Some(plan));

    let aside = fixture.db.read_context(talk, WHOLE, KEEP).await.unwrap();
    assert_eq!((aside.root, aside.turns.len()), (None, 2));
    assert_stored(&fixture).await;
}

#[tokio::test]
async fn a_long_summary_is_a_blob_held_by_its_event() {
    let mut fixture = Fixture::new().await;
    let first = fixture.turn_of(1).await;
    let blob = BlobRef {
        digest: BlobDigest::from_bytes([9; 32]),
        size: 100,
        media_type: MediaType::new("text/plain").unwrap(),
    };
    let mut event = fixture.summary(RootPlace::AfterTurn(first), Anchor::Turn(first));
    let content = Content::Blob {
        blob: blob.clone(),
        preview: BoundedText::new("pre").unwrap(),
    };
    if let RootSeed::Summary { text, .. } = &mut event.root.seed {
        *text = content.clone();
    }
    fixture.commit_summary(event).await;
    assert!(fixture.db.blob_authorised(blob.digest).await.unwrap());
    let view = fixture.db.read_context(first, WHOLE, KEEP).await.unwrap();
    assert!(
        matches!(view.root.unwrap().text, RootText::Summary { text, .. } if text == content),
        "the blob comes back"
    );
    assert_stored(&fixture).await;
}

#[tokio::test]
async fn a_read_from_a_chosen_root_passes_over_the_one_in_effect() {
    let mut fixture = Fixture::new().await;
    let first = fixture.turn_of(2).await;
    let old = fixture
        .summarise(RootPlace::AfterTurn(first), round(first, 1))
        .await;
    let leaf = fixture.turn_of(1).await;
    let new = fixture
        .summarise(RootPlace::AfterTurn(leaf), Anchor::Turn(leaf))
        .await;
    let cases = [
        (ReadFrom::Exit, Some(new), vec![]),
        (ReadFrom::Root(Some(old)), Some(old), vec![first, leaf]),
        (ReadFrom::Root(None), None, vec![first, leaf]),
    ];
    for (from, root, turns) in cases {
        let view = fixture.db.read_context(leaf, from, KEEP).await.unwrap();
        assert_eq!(view.root.map(|it| it.id), root, "{from:?}");
        let read: Vec<_> = view.turns.iter().map(|it| it.turn.turn_id).collect();
        assert_eq!(read, turns, "{from:?}");
    }
}

#[tokio::test]
async fn an_unknown_turn_has_no_context() {
    let fixture = Fixture::new().await;
    let unknown = TurnId::from_bytes([200; 16]);
    let expected = ErrorKind::NotFound {
        entity: SessionEntity::Turn,
    };
    let read = fixture.db.read_context(unknown, WHOLE, KEEP).await;
    assert_eq!(kind_of(read), expected);
    assert_eq!(kind_of(fixture.db.read_turn(unknown).await), expected);
}

/// Runs one tampering statement without the checks a commit would meet.
async fn tamper(conn: &mut SqliteConnection, statement: Tamper) {
    let result = match statement {
        Tamper::Anchor => {
            sqlx::query!(
                "UPDATE context_roots SET anchor_turn_id =
                   (SELECT turn_id FROM turns ORDER BY started_seq DESC LIMIT 1)"
            )
            .execute(conn)
            .await
        }
        Tamper::Start => {
            sqlx::query!(
                "UPDATE turns SET exit_root_id = (SELECT root_id FROM context_roots)
                 WHERE exit_root_id IS NULL"
            )
            .execute(conn)
            .await
        }
    };
    result.expect("tamper");
}

#[derive(Clone, Copy)]
enum Tamper {
    Anchor,
    Start,
}

#[tokio::test]
async fn a_root_off_its_branch_is_corrupt() {
    for statement in [Tamper::Anchor, Tamper::Start] {
        let mut fixture = Fixture::new().await;
        let first = fixture.turn_of(1).await;
        let second = fixture.turn_of(1).await;
        fixture
            .summarise(RootPlace::AfterTurn(second), Anchor::Turn(second))
            .await;
        let again = ItemPayload::Turn(TurnPayload::Regenerate { turn: second });
        let item = fixture.enqueue(again).await;
        let other = fixture.claim(item).await;
        fixture.complete(item, CompletionPath::Completed).await;
        let raw = fixture.raw().await;
        let mut tx = begin_deferred(&raw).await;
        tamper(&mut tx, statement).await;
        tx.commit().await.expect("commit");
        let leaf = match statement {
            Tamper::Anchor => second,
            Tamper::Start => other,
        };
        assert_ne!(leaf, first);
        assert_corrupt(
            fixture.db.read_context(leaf, WHOLE, KEEP).await,
            SessionEntity::ContextRoot,
        );
        let snapshot = fixture.db.load().await.expect("load");
        assert_corrupt(
            session::Session::restore(snapshot, work_queue::QueueLimits::default()),
            SessionEntity::ContextRoot,
        );
    }
}

#[tokio::test]
async fn a_rebuild_drops_context_rows_no_event_made() {
    let mut fixture = Fixture::new().await;
    fixture.turn_of(1).await;
    let raw = fixture.raw().await;
    let mut tx = begin_deferred(&raw).await;
    sqlx::query!(
        "INSERT INTO context_summaries (summary_id, item_id, at_turn_id, cause, prompt_version,
           profile_id, provider_kind, model, tokens_before, state, started_seq)
         SELECT zeroblob(16), item_id, turn_id, 'command', 1, zeroblob(16), 'x', 'm', 9, 'running', 1
         FROM turns"
    )
    .execute(&mut *tx)
    .await
    .expect("summary");
    sqlx::query!(
        "INSERT INTO context_roots (root_id, at_turn_id, anchor_turn_id, seed, summary_id,
           content_inline, content_len, created_seq, created_at)
         SELECT zeroblob(16), turn_id, turn_id, 'summary', zeroblob(16), 's', 1, 1, 0 FROM turns"
    )
    .execute(&mut *tx)
    .await
    .expect("root");
    sqlx::query!(
        "INSERT INTO context_root_messages (root_id, ordinal, message_id)
         SELECT zeroblob(16), 0, message_id FROM messages"
    )
    .execute(&mut *tx)
    .await
    .expect("kept message");
    sqlx::query!("UPDATE turns SET exit_root_id = zeroblob(16), exit_hold = 1")
        .execute(&mut *tx)
        .await
        .expect("turn");
    sqlx::query!(
        "INSERT INTO summary_choices (choice_id, item_id, leaf_turn_id, old_profile_id, old_provider_kind,
           old_model, new_profile_id, new_provider_kind, new_model, conversation_tokens, limit_tokens, evidence,
           state, asked_seq)
         SELECT zeroblob(16), item_id, turn_id, zeroblob(16), 'x', 'a', zeroblob(16), 'x', 'b', 2, 1,
           'estimated', 'pending', 1 FROM turns LIMIT 1"
    )
    .execute(&mut *tx)
    .await
    .expect("choice");
    tx.commit().await.expect("commit");
    fixture
        .db
        .rebuild_projections(&fixture.lease)
        .await
        .expect("rebuild");
    let left = sqlx::query_scalar!(
        r#"SELECT (SELECT count(*) FROM context_roots) + (SELECT count(*) FROM context_summaries)
           + (SELECT count(*) FROM context_root_messages) + (SELECT count(*) FROM summary_choices)
           AS "left!: i64""#
    )
    .fetch_one(raw.pool())
    .await
    .expect("count");
    assert_eq!(left, 0);
    let rebuilt = fixture.db.load().await.expect("load");
    for turn in &rebuilt.turns {
        assert_eq!((turn.entry, turn.exit), Default::default());
    }
    assert_rebuild_matches(&fixture).await;
    let again = fixture.db.load().await.expect("load");
    assert_eq!(comparable(again), comparable(rebuilt));
}
