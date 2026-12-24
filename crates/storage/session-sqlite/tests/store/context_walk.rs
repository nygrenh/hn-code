//! The context tables with real parents: which turns a branch reads, and what follows its rows.
use sqlx::SqliteConnection;

use crate::{
    schema_log::{CONSTRAINT_FOREIGN_KEY, assert_code, begin_deferred},
    support::empty_database,
};

fn id(name: &str) -> Vec<u8> {
    let mut bytes = name.as_bytes().to_vec();
    bytes.resize(16, 0);
    bytes
}

fn name(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec())
        .expect("test ids are text")
        .trim_end_matches('\0')
        .to_owned()
}

/// Writes rows in one deferred transaction, as every commit does.
struct Line<'c> {
    conn: &'c mut SqliteConnection,
    events: i64,
    items: i64,
}

impl<'c> Line<'c> {
    fn new(conn: &'c mut SqliteConnection) -> Self {
        Self {
            conn,
            events: 0,
            items: 0,
        }
    }

    async fn event(&mut self) -> i64 {
        self.events += 1;
        let (event, hash) = (
            id(&format!("e{}", self.events)),
            format!("{:032}", self.events).into_bytes(),
        );
        sqlx::query!(
            "INSERT INTO events (seq, event_id, kind, flags, occurred_at, actor_kind, record, hash)
             VALUES (?1, ?2, 1, 0, 0, 'master', x'00', ?3)",
            self.events,
            event,
            hash
        )
        .execute(&mut *self.conn)
        .await
        .expect("event");
        self.events
    }

    async fn item(&mut self, item: &str, kind: &str, state: &str) {
        self.items += 1;
        let (item, finished) = (id(item), (state != "queued").then_some(1));
        sqlx::query!(
            "INSERT INTO work_items (item_id, lane_kind, lane_key, kind, state, position, item_revision,
               payload_bytes, submitted_by_kind, submitted_at, change_seq, finished_at)
             VALUES (?1, 'turn', '', ?2, ?3, ?4, 1, 0, 'master', 0, ?4, ?5)",
            item,
            kind,
            state,
            self.items,
            finished
        )
        .execute(&mut *self.conn)
        .await
        .expect("item");
    }

    async fn turn(&mut self, turn: &str, parent: Option<&str>, entry: Option<&str>) {
        let item = format!("i{turn}");
        self.item(&item, "turn", "succeeded").await;
        let (turn, item, parent, entry) = (id(turn), id(&item), parent.map(id), entry.map(id));
        let (started, finished) = (self.event().await, self.event().await);
        sqlx::query!(
            "INSERT INTO turns (turn_id, item_id, parent_turn_id, origin, depth, state, provider_kind, model,
               mode, entry_root_id, exit_root_id, started_seq, finished_seq, started_at, finished_at)
             VALUES (?1, ?2, ?3, 'new', coalesce((SELECT depth + 1 FROM turns WHERE turn_id = ?3), 0),
               'completed', 'x', 'm', 'agent', ?4, ?4, ?5, ?6, 0, 0)",
            turn,
            item,
            parent,
            entry,
            started,
            finished
        )
        .execute(&mut *self.conn)
        .await
        .expect("turn");
    }

    async fn plan(&mut self, plan: &str, turn: &str) {
        let (call, requested) = (id(&format!("c{plan}")), self.event().await);
        let (started, completed) = (self.event().await, self.event().await);
        let (plan, turn, proposed) = (id(plan), id(turn), self.event().await);
        sqlx::query!(
            "INSERT INTO tool_calls (tool_call_id, turn_id, round, origin, ordinal, provider_call_id, tool_name,
               effects, subject, args_digest, args_size, args_inline, decision, state, status, child_digest,
               requested_seq, started_seq, completed_seq, deadline_class, deadline_ms)
             VALUES (?1, ?2, 1, 'model', 0, 'x', 'run_script', 32, x'', zeroblob(32), 0, '', 'delegated',
               'completed', 'ok', x'', ?3, ?4, ?5, x'', 1)",
            call,
            turn,
            requested,
            started,
            completed
        )
        .execute(&mut *self.conn)
        .await
        .expect("call");
        sqlx::query!(
            "INSERT INTO plans (plan_id, turn_id, tool_call_id, title, body, proposed_seq)
             VALUES (?1, ?2, ?3, 't', 'b', ?4)",
            plan,
            turn,
            call,
            proposed
        )
        .execute(&mut *self.conn)
        .await
        .expect("plan");
    }

    /// Adds the run and its root, and moves the turn's exit to it.
    async fn summary(
        &mut self,
        root: &str,
        place: (&str, Option<i64>),
        anchor: (&str, Option<i64>),
    ) {
        let (run, root) = (id(&format!("S{root}")), id(root));
        let (turn, before) = (id(place.0), place.1);
        let (item, cause) = (
            id("iT1"),
            if before.is_some() {
                "automatic"
            } else {
                "command"
            },
        );
        let (started, ended, created) =
            (self.event().await, self.event().await, self.event().await);
        sqlx::query!(
            "INSERT INTO context_summaries (summary_id, item_id, at_turn_id, before_round, cause,
               prompt_version, profile_id, provider_kind, model, tokens_before, state, method, requests,
               usage_input, usage_output, usage_reasoning, usage_cache_read, usage_cache_write, latency_ms,
               started_seq, ended_seq)
             VALUES (?1, ?2, ?3, ?4, ?5, 1, zeroblob(16), 'x', 'm', 9, 'completed', 'whole', 1, 1, 1, 0, 0, 0,
               1, ?6, ?7)",
            run,
            item,
            turn,
            before,
            cause,
            started,
            ended
        )
        .execute(&mut *self.conn)
        .await
        .expect("run");
        let (anchor, after) = (id(anchor.0), anchor.1);
        sqlx::query!(
            "INSERT INTO context_roots (root_id, at_turn_id, before_round, anchor_turn_id, anchor_round, seed,
               summary_id, content_inline, content_len, created_seq, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 'summary', ?6, 's', 1, ?7, 0)",
            root,
            turn,
            before,
            anchor,
            after,
            run,
            created
        )
        .execute(&mut *self.conn)
        .await
        .expect("root");
        self.exit(&name(&turn), Some(&name(&root))).await;
    }

    /// A turn that carries out plan `P` from a root of its own.
    async fn fresh(&mut self, turn: &str, parent: &str, root: &str) {
        self.turn(turn, Some(parent), Some(root)).await;
        let (root, turn, parent, plan) = (id(root), id(turn), id(parent), id("P"));
        let created = self.event().await;
        sqlx::query!(
            "INSERT INTO context_roots (root_id, at_turn_id, before_round, anchor_turn_id, seed, plan_id,
               created_seq, created_at) VALUES (?1, ?2, 1, ?3, 'plan', ?4, ?5, 0)",
            root,
            turn,
            parent,
            plan,
            created
        )
        .execute(&mut *self.conn)
        .await
        .expect("plan root");
    }

    async fn exit(&mut self, turn: &str, root: Option<&str>) {
        let (turn, root) = (id(turn), root.map(id));
        sqlx::query!(
            "UPDATE turns SET exit_root_id = ?1 WHERE turn_id = ?2",
            root,
            turn
        )
        .execute(&mut *self.conn)
        .await
        .expect("exit");
    }

    /// Three summaries, a plan carried out fresh, and side branches at every step.
    async fn history(&mut self) {
        self.turn("T1", None, None).await;
        self.turn("T2", Some("T1"), None).await;
        self.turn("T3", Some("T2"), None).await;
        self.turn("T3b", Some("T2"), None).await;
        self.summary("R1", ("T3", None), ("T2", None)).await;
        self.turn("T4", Some("T3"), Some("R1")).await;
        self.turn("T4c", Some("T3"), Some("R1")).await;
        self.turn("T5", Some("T4"), Some("R1")).await;
        self.summary("R2", ("T5", Some(4)), ("T5", Some(2))).await;
        self.turn("T6", Some("T5"), Some("R2")).await;
        self.turn("T7", Some("T6"), Some("R2")).await;
        self.summary("R3", ("T7", Some(1)), ("T5", Some(5))).await;
        self.plan("P", "T7").await;
        self.fresh("T8", "T7", "RP").await;
        self.turn("T8b", Some("T7"), Some("R3")).await;
        self.turn("T9", Some("T8"), Some("RP")).await;
    }

    /// The turns a request after `leaf` reads: id, parent, and the round it reads after.
    async fn walk(&mut self, leaf: &str) -> Vec<(String, Option<String>, Option<i64>)> {
        let leaf = id(leaf);
        sqlx::query!(
            r#"WITH RECURSIVE
            root AS (
              SELECT r.anchor_turn_id, r.anchor_round FROM turns t
              JOIN context_roots r ON r.root_id = t.exit_root_id WHERE t.turn_id = ?1),
            walk(turn_id, parent_turn_id, depth) AS (
              SELECT turn_id, parent_turn_id, depth FROM turns
              WHERE turn_id = ?1 AND NOT EXISTS
                (SELECT 1 FROM root WHERE anchor_turn_id = turns.turn_id AND anchor_round IS NULL)
              UNION ALL
              SELECT p.turn_id, p.parent_turn_id, p.depth
              FROM walk w JOIN turns p ON p.turn_id = w.parent_turn_id
              WHERE NOT EXISTS (SELECT 1 FROM root WHERE anchor_turn_id = w.turn_id)
                AND NOT EXISTS (SELECT 1 FROM root
                                WHERE anchor_turn_id = p.turn_id AND anchor_round IS NULL))
            SELECT w.turn_id AS "turn!: Vec<u8>", w.parent_turn_id AS "parent?: Vec<u8>",
                   (SELECT anchor_round FROM root WHERE anchor_turn_id = w.turn_id) AS "after?: i64"
            FROM walk w ORDER BY w.depth"#,
            leaf
        )
        .fetch_all(&mut *self.conn)
        .await
        .expect("walk")
        .into_iter()
        .map(|row| (name(&row.turn), row.parent.as_deref().map(name), row.after))
        .collect()
    }

    async fn reads(&mut self, leaf: &str) -> Vec<(String, Option<i64>)> {
        let rows = self.walk(leaf).await;
        rows.into_iter()
            .map(|(turn, _, after)| (turn, after))
            .collect()
    }
}

/// A turn, and the round it is read after.
type Step<'a> = (&'a str, Option<i64>);

fn turns(expected: &[Step<'_>]) -> Vec<(String, Option<i64>)> {
    expected
        .iter()
        .map(|(turn, after)| ((*turn).to_owned(), *after))
        .collect()
}

#[tokio::test]
async fn a_branch_reads_back_to_its_roots_anchor() {
    let (db, _dir) = empty_database().await;
    let mut tx = begin_deferred(&db).await;
    let mut line = Line::new(&mut tx);
    line.history().await;
    let cases: [(&str, &[Step<'_>]); 10] = [
        ("T3", &[("T3", None)]),
        ("T3b", &[("T1", None), ("T2", None), ("T3b", None)]),
        ("T4", &[("T3", None), ("T4", None)]),
        ("T4c", &[("T3", None), ("T4c", None)]),
        ("T5", &[("T5", Some(2))]),
        ("T6", &[("T5", Some(2)), ("T6", None)]),
        ("T7", &[("T5", Some(5)), ("T6", None), ("T7", None)]),
        ("T8", &[("T8", None)]),
        (
            "T8b",
            &[("T5", Some(5)), ("T6", None), ("T7", None), ("T8b", None)],
        ),
        ("T9", &[("T8", None), ("T9", None)]),
    ];
    for (leaf, expected) in cases {
        assert_eq!(line.reads(leaf).await, turns(expected), "{leaf}");
    }
    tx.commit().await.expect("every reference is met");
}

#[tokio::test]
async fn an_undo_changes_only_the_turn_it_names() {
    let (db, _dir) = empty_database().await;
    let mut tx = begin_deferred(&db).await;
    let mut line = Line::new(&mut tx);
    line.history().await;
    line.exit("T3", None).await;
    assert_eq!(
        line.reads("T3").await,
        turns(&[("T1", None), ("T2", None), ("T3", None)])
    );
    assert_eq!(
        line.reads("T4").await,
        turns(&[("T3", None), ("T4", None)]),
        "the child keeps the summary"
    );
}

#[tokio::test]
async fn a_root_of_another_branch_is_visible_in_the_walk() {
    let (db, _dir) = empty_database().await;
    let mut tx = begin_deferred(&db).await;
    let mut line = Line::new(&mut tx);
    line.history().await;
    line.exit("T3b", Some("R2")).await;
    let walk = line.walk("T3b").await;
    let (oldest, parent, _) = walk.first().expect("a branch");
    assert_ne!(oldest, "T5", "the walk never met the anchor");
    assert_ne!(parent.as_deref(), Some("T5"));
}

#[tokio::test]
async fn a_turn_cannot_name_a_root_that_is_never_made() {
    let (db, _dir) = empty_database().await;
    let mut tx = begin_deferred(&db).await;
    let mut line = Line::new(&mut tx);
    line.turn("T1", None, Some("none")).await;
    assert_code(tx.commit().await, CONSTRAINT_FOREIGN_KEY, "missing root");
}

#[tokio::test]
async fn the_payloads_go_with_their_items() {
    let (db, _dir) = empty_database().await;
    let mut tx = begin_deferred(&db).await;
    let mut line = Line::new(&mut tx);
    line.turn("T1", None, None).await;
    line.plan("P", "T1").await;
    for (item, kind) in [
        ("iS", "summarise"),
        ("iU", "select_context_root"),
        ("iC", "carry_out_plan"),
    ] {
        line.item(item, kind, "queued").await;
    }
    let (summarise, select, carry, turn, plan) = (id("iS"), id("iU"), id("iC"), id("T1"), id("P"));
    sqlx::query!(
        "INSERT INTO payload_summarise (item_id, focus) VALUES (?1, 'the parser')",
        summarise
    )
    .execute(&mut *tx)
    .await
    .expect("summarise");
    sqlx::query!(
        "INSERT INTO payload_select_context_root (item_id, turn_id) VALUES (?1, ?2)",
        select,
        turn
    )
    .execute(&mut *tx)
    .await
    .expect("select");
    sqlx::query!(
        "INSERT INTO payload_carry_out_plan (item_id, plan_id, leaf_turn_id, start) VALUES (?1, ?2, ?3, 'fresh')",
        carry,
        plan,
        turn
    )
    .execute(&mut *tx)
    .await
    .expect("carry out");
    tx.commit().await.expect("commit");

    let mut tx = begin_deferred(&db).await;
    sqlx::query!("DELETE FROM work_items WHERE state = 'queued'")
        .execute(&mut *tx)
        .await
        .expect("delete");
    tx.commit().await.expect("commit");
    let left = sqlx::query_scalar!(
        r#"SELECT (SELECT count(*) FROM payload_summarise) + (SELECT count(*) FROM payload_select_context_root)
           + (SELECT count(*) FROM payload_carry_out_plan) AS "left!: i64""#
    )
    .fetch_one(db.pool())
    .await
    .expect("count");
    assert_eq!(left, 0);
}

#[tokio::test]
async fn an_undo_to_a_missing_root_is_refused() {
    let (db, _dir) = empty_database().await;
    let mut tx = begin_deferred(&db).await;
    let mut line = Line::new(&mut tx);
    line.turn("T1", None, None).await;
    line.item("iU", "select_context_root", "queued").await;
    let (item, turn, root) = (id("iU"), id("T1"), id("none"));
    sqlx::query!(
        "INSERT INTO payload_select_context_root (item_id, turn_id, root_id) VALUES (?1, ?2, ?3)",
        item,
        turn,
        root
    )
    .execute(&mut *tx)
    .await
    .expect("deferred");
    assert_code(tx.commit().await, CONSTRAINT_FOREIGN_KEY, "missing root");
}
