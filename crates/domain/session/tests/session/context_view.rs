//! How far a context read walks up a branch, and what it leaves out.

use std::num::NonZeroU32;

use event_records::{BlockKind, BoundedText, Content, ReplayBody, ReplayContent, Usage};
use hn_code_session::{
    Anchor, BlockRecord, BlockState, BranchTurn, ContextReader, ContextView, ErrorKind,
    MessageOrigin, MessageRecord, PlanText, ReadStep, RootText, RootView, RoundRecord, RoundUsage,
    SessionEntity, ThinkingRead, TurnRecord,
    re_exports::{BlockId, ContextRootId, EventSeq, MessageId, PlanId, TurnId},
};

use crate::{
    fixtures::{Harness, profile},
    roots::round as anchor_round,
};

const PLAN_BODY: &str = "the plan";

fn message(turn: &TurnRecord, before_round: u32, text: &str) -> MessageRecord {
    MessageRecord {
        message_id: MessageId::from_bytes([1; 16]),
        turn_id: turn.turn_id,
        item_id: turn.item_id,
        origin: MessageOrigin::User,
        before_round,
        content: Content::Inline(BoundedText::new(text).unwrap()),
        attachments: Vec::new(),
        seq: EventSeq::FIRST,
    }
}

fn block(turn: &TurnRecord, round: u32, kind: BlockKind, state: BlockState) -> BlockRecord {
    BlockRecord {
        block_id: BlockId::from_bytes([1; 16]),
        turn_id: turn.turn_id,
        round,
        ordinal: 0,
        kind,
        state,
        partial: false,
        content: Some(Content::Inline(BoundedText::new("text").unwrap())),
        started_seq: EventSeq::FIRST,
        ended_seq: None,
    }
}

fn round(number: u32, replay: Option<ReplayBody>) -> RoundRecord {
    RoundRecord {
        finish_reason: None,
        error_class: None,
        round: number,
        intent_count: 0,
        admission: None,
        replay: replay.map(|body| ReplayContent {
            format: BoundedText::new("openrouter.reasoning_details.v1").unwrap(),
            body,
        }),
        measured: RoundUsage {
            root: None,
            profile_id: profile(),
            model: BoundedText::new("gpt").unwrap(),
            context_bytes: 1,
            usage: Usage::default(),
        },
    }
}

fn branch_turn(turn: &TurnRecord, text: &str) -> BranchTurn {
    BranchTurn {
        turn: turn.clone(),
        covered_rounds: 0,
        messages: vec![message(turn, 0, text)],
        blocks: Vec::new(),
        tool_calls: Vec::new(),
        rounds: Vec::new(),
        plan: None,
    }
}

/// Three turns in a line, oldest first.
fn line() -> [TurnRecord; 3] {
    let mut harness = Harness::new();
    let turns = [(); 3].map(|()| harness.turn_of(2));
    turns.map(|turn| harness.rows.turns[&turn].clone())
}

fn root(anchor: Anchor) -> RootView {
    RootView {
        id: ContextRootId::from_bytes([1; 16]),
        anchor,
        text: RootText::Plan(PlanText {
            plan_id: PlanId::from_bytes([1; 16]),
            title: "title".to_owned(),
            body: PLAN_BODY.to_owned(),
        }),
        kept: Vec::new(),
    }
}

/// Plays the store over `turns`, whose last one is the leaf.
fn read(
    turns: &[BranchTurn],
    thinking: ThinkingRead,
    root: Option<RootView>,
) -> Result<ContextView, hn_code_session::Error> {
    let mut reader = ContextReader::new(thinking, root);
    let mut step = reader.start(turns.last().unwrap().turn.turn_id);
    while let ReadStep::Turn(id) = step {
        let turn = turns.iter().find(|turn| turn.turn.turn_id == id).unwrap();
        step = reader.push(turn.clone())?;
    }
    Ok(reader.finish(None))
}

fn ids(view: &ContextView) -> Vec<TurnId> {
    view.turns.iter().map(|turn| turn.turn.turn_id).collect()
}

#[test]
fn a_read_without_a_root_holds_the_whole_branch() {
    let turns = line().map(|turn| branch_turn(&turn, "12345"));
    let order: Vec<_> = turns.iter().map(|turn| turn.turn.turn_id).collect();
    let view = read(&turns, ThinkingRead::Skip, None).unwrap();
    assert_eq!(ids(&view), order, "oldest first");
}

#[test]
fn a_read_goes_no_further_than_the_anchor() {
    let records = line();
    let turns = records.clone().map(|turn| branch_turn(&turn, "hi"));
    let [first, second, third] = records.map(|turn| turn.turn_id);
    let cases: [(Anchor, &[TurnId]); 4] = [
        (Anchor::Turn(first), &[second, third]),
        (anchor_round(second, 1), &[second, third]),
        (Anchor::Turn(second), &[third]),
        (Anchor::Turn(third), &[]),
    ];
    for (anchor, expected) in cases {
        let view = read(&turns, ThinkingRead::Skip, Some(root(anchor))).unwrap();
        assert_eq!(ids(&view), expected, "{anchor:?}");
    }
}

#[test]
fn a_branch_that_misses_the_anchor_is_corrupt() {
    let turns = line().map(|turn| branch_turn(&turn, "hi"));
    let nowhere = root(Anchor::Turn(TurnId::from_bytes([9; 16])));
    let error = read(&turns, ThinkingRead::Skip, Some(nowhere)).unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::Corrupt {
            entity: SessionEntity::ContextRoot,
            detail: "anchor"
        }
    );
}

#[test]
fn covered_rounds_and_the_messages_before_them_are_left_out() {
    let [_, _, leaf] = line();
    let mut turn = branch_turn(&leaf, "covered");
    turn.messages.push(message(&leaf, 1, "covered steer"));
    turn.messages.push(message(&leaf, 2, "new steer"));
    turn.rounds = vec![round(1, None), round(2, None)];
    turn.blocks = [1, 2]
        .map(|it| block(&leaf, it, BlockKind::Text, BlockState::Completed))
        .to_vec();
    let anchor = Anchor::Round {
        turn: leaf.turn_id,
        round: NonZeroU32::MIN,
    };
    let view = read(&[turn], ThinkingRead::Skip, Some(root(anchor))).unwrap();
    let [turn] = view.turns.as_slice() else {
        panic!("one turn is read");
    };
    assert_eq!(turn.covered_rounds, 1);
    assert_eq!(turn.messages.len(), 1);
    assert_eq!(turn.messages[0].before_round, 2);
    assert_eq!((turn.rounds.len(), turn.rounds[0].round), (1, 2));
    assert_eq!((turn.blocks.len(), turn.blocks[0].round), (1, 2));
}

#[test]
fn a_read_keeps_completed_blocks_and_thinking_only_on_request() {
    let [turn, _, _] = line();
    let mut leaf = branch_turn(&turn, "hi");
    leaf.blocks = vec![
        block(&turn, 1, BlockKind::Text, BlockState::Completed),
        block(&turn, 1, BlockKind::Thinking, BlockState::Completed),
        block(&turn, 1, BlockKind::Text, BlockState::Aborted),
    ];
    let blocks = |thinking| {
        read(&[leaf.clone()], thinking, None).unwrap().turns[0]
            .blocks
            .len()
    };
    assert_eq!(blocks(ThinkingRead::Skip), 1);
    assert_eq!(blocks(ThinkingRead::Keep), 2);
}

#[test]
fn debug_output_of_a_view_holds_no_plan_text() {
    let shown = format!("{:?}", root(Anchor::Turn(TurnId::from_bytes([1; 16]))));
    assert!(!shown.contains(PLAN_BODY), "{shown}");
}
