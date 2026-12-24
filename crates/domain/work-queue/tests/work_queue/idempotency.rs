//! The idempotency digest: stable, and different per command.

use std::collections::HashMap;

use hn_code_work_queue::{
    AllowMatcher, AllowRuleSpec, AllowRuleTool, ApprovalTimeout, Argv, Attachment, AttachmentName,
    BackgroundPayload, CarryOutPlan, CommandDigest, CommandDigestBuilder, CommandKind,
    ContentPreview, Delivery, EditCommand, Effect, EnqueueCommand, ExecuteCommand, ExecuteTimeout,
    ItemPayload, ItemRevision, Lane, MessageContent, Mode, MoveTo, PlanNote, PlanStart,
    PolicyRuleChange, ProfileChoice, RetryCommand, RulePattern, SelectContextRoot, SetPolicy,
    StopScope, SummaryFocus, TimeoutChoice, Title, TurnMessage, TurnOverrides, TurnPayload,
    WorkCommand, WorkingDir,
    re_exports::{BlobDigest, ContextRootId, PlanId, ProfileId, RuleId},
};

use crate::fixtures::{background, command_payload, item, message, turn, turn_payload};

fn enqueue(lane: Lane, payload: ItemPayload) -> WorkCommand {
    WorkCommand::Enqueue(
        EnqueueCommand::new(lane, payload, TurnOverrides::default(), Delivery::NextTurn).unwrap(),
    )
}

fn turn_command(text: &str) -> WorkCommand {
    enqueue(Lane::Turn, turn_payload(text))
}

fn carry_out(plan: u8, leaf: u8, start: PlanStart, note: Option<&str>) -> WorkCommand {
    let work = CarryOutPlan {
        plan: PlanId::from_bytes([plan; 16]),
        leaf: turn(leaf),
        start,
        note: note.map(|it| PlanNote::new(it).unwrap()),
    };
    enqueue(
        Lane::Turn,
        ItemPayload::Turn(TurnPayload::CarryOutPlan(work)),
    )
}

fn summarise(focus: Option<&str>) -> WorkCommand {
    let focus = focus.map(|it| SummaryFocus::new(it).unwrap());
    enqueue(
        Lane::Turn,
        ItemPayload::Turn(TurnPayload::Summarise { focus }),
    )
}

fn select_root(leaf: u8, root: Option<u8>) -> WorkCommand {
    let select = SelectContextRoot {
        turn: turn(leaf),
        root: root.map(|root| ContextRootId::from_bytes([root; 16])),
    };
    enqueue(
        Lane::Turn,
        ItemPayload::Turn(TurnPayload::SelectContextRoot(select)),
    )
}

fn turn_message(body: TurnMessage) -> WorkCommand {
    enqueue(Lane::Turn, ItemPayload::Turn(TurnPayload::Turn(body)))
}

fn policy(body: SetPolicy) -> WorkCommand {
    enqueue(Lane::Turn, ItemPayload::Turn(TurnPayload::SetPolicy(body)))
}

fn blob_digest(n: u8) -> BlobDigest {
    BlobDigest::from_bytes([n; 32])
}

fn execute(args: &[&str], cwd: &str, timeout: u32) -> WorkCommand {
    let argv = args.iter().map(|arg| (*arg).to_owned()).collect();
    enqueue(
        Lane::Workspace,
        ItemPayload::Workspace(ExecuteCommand {
            argv: Argv::new(argv).unwrap(),
            cwd: WorkingDir::new(cwd).unwrap(),
            timeout: ExecuteTimeout::from_millis(timeout).unwrap(),
        }),
    )
}

fn edit_move(expected: u32, to: MoveTo) -> WorkCommand {
    WorkCommand::Edit(EditCommand::Move {
        item: item(1),
        expected: ItemRevision::new(expected).unwrap(),
        to,
    })
}

fn add_rule(tool: &str, effect: Effect, matcher: AllowMatcher) -> SetPolicy {
    SetPolicy::new(
        None,
        ProfileChoice::Keep,
        TimeoutChoice::Keep,
        vec![PolicyRuleChange::Add(AllowRuleSpec {
            tool: AllowRuleTool::new(tool).unwrap(),
            effect,
            matcher,
            environment: None,
        })],
    )
    .unwrap()
}

/// One command per distinct field value, each of which must digest differently.
fn distinct_commands() -> Vec<WorkCommand> {
    let revision = ItemRevision::INITIAL;
    let plan = TurnOverrides {
        profile: None,
        mode: Some(Mode::Plan),
    };
    let profile = TurnOverrides {
        profile: Some(ProfileId::from_bytes([1; 16])),
        mode: None,
    };
    vec![
        summarise(None),
        summarise(Some("a")),
        summarise(Some("b")),
        select_root(1, None),
        select_root(1, Some(1)),
        select_root(1, Some(2)),
        select_root(2, Some(2)),
        turn_command("a"),
        turn_command("b"),
        WorkCommand::Enqueue(
            EnqueueCommand::new(
                Lane::Turn,
                turn_payload("a"),
                TurnOverrides::default(),
                Delivery::Steer,
            )
            .unwrap(),
        ),
        WorkCommand::Enqueue(
            EnqueueCommand::new(Lane::Turn, turn_payload("a"), plan, Delivery::NextTurn).unwrap(),
        ),
        WorkCommand::Enqueue(
            EnqueueCommand::new(Lane::Turn, turn_payload("a"), profile, Delivery::NextTurn)
                .unwrap(),
        ),
        turn_message(
            TurnMessage::new(
                MessageContent::blob(
                    blob_digest(1),
                    ContentPreview::new("a").unwrap(),
                    9,
                    hn_code_work_queue::UploadMediaType::new("text/plain").unwrap(),
                )
                .unwrap(),
                Vec::new(),
            )
            .unwrap(),
        ),
        turn_message(
            TurnMessage::new(
                MessageContent::blob(
                    blob_digest(2),
                    ContentPreview::new("a").unwrap(),
                    9,
                    hn_code_work_queue::UploadMediaType::new("text/plain").unwrap(),
                )
                .unwrap(),
                Vec::new(),
            )
            .unwrap(),
        ),
        turn_message(
            TurnMessage::new(
                MessageContent::inline("a").unwrap(),
                vec![Attachment {
                    digest: blob_digest(1),
                    name: AttachmentName::new("a.txt").unwrap(),
                    size: 9,
                    media_type: hn_code_work_queue::UploadMediaType::new("text/plain").unwrap(),
                }],
            )
            .unwrap(),
        ),
        enqueue(
            Lane::Turn,
            ItemPayload::Turn(TurnPayload::Regenerate { turn: turn(1) }),
        ),
        enqueue(
            Lane::Turn,
            ItemPayload::Turn(TurnPayload::Regenerate { turn: turn(2) }),
        ),
        enqueue(
            Lane::Turn,
            ItemPayload::Turn(TurnPayload::EditAndResend {
                turn: turn(1),
                message: message("a"),
            }),
        ),
        enqueue(
            Lane::Turn,
            ItemPayload::Turn(TurnPayload::SetActiveBranch { leaf: turn(1) }),
        ),
        carry_out(1, 1, PlanStart::Continue, None),
        carry_out(2, 1, PlanStart::Continue, None),
        carry_out(1, 2, PlanStart::Continue, None),
        carry_out(1, 1, PlanStart::Fresh, None),
        carry_out(1, 1, PlanStart::Continue, Some("a")),
        policy(
            SetPolicy::new(
                Some(Mode::Ask),
                ProfileChoice::Keep,
                TimeoutChoice::Keep,
                Vec::new(),
            )
            .unwrap(),
        ),
        policy(
            SetPolicy::new(None, ProfileChoice::Clear, TimeoutChoice::Keep, Vec::new()).unwrap(),
        ),
        policy(
            SetPolicy::new(
                None,
                ProfileChoice::Set(ProfileId::from_bytes([1; 16])),
                TimeoutChoice::Keep,
                Vec::new(),
            )
            .unwrap(),
        ),
        policy(
            SetPolicy::new(None, ProfileChoice::Keep, TimeoutChoice::Clear, Vec::new()).unwrap(),
        ),
        policy(
            SetPolicy::new(
                None,
                ProfileChoice::Keep,
                TimeoutChoice::Set(ApprovalTimeout::from_millis(30_000).unwrap()),
                Vec::new(),
            )
            .unwrap(),
        ),
        policy(add_rule("fetch", Effect::Network, AllowMatcher::Any)),
        policy(add_rule("plugin", Effect::External, AllowMatcher::Any)),
        policy(add_rule(
            "fetch",
            Effect::Network,
            AllowMatcher::PathGlob(RulePattern::new("a").unwrap()),
        )),
        policy(add_rule(
            "fetch",
            Effect::Network,
            AllowMatcher::ArgvPrefix(RulePattern::new("a").unwrap()),
        )),
        policy(
            SetPolicy::new(
                None,
                ProfileChoice::Keep,
                TimeoutChoice::Keep,
                vec![PolicyRuleChange::Remove(RuleId::from_bytes([1; 16]))],
            )
            .unwrap(),
        ),
        execute(&["ls"], "", 1000),
        execute(&["ls"], "src", 1000),
        execute(&["ls"], "", 2000),
        execute(&["ls", "a"], "", 1000),
        // Same bytes, different argument split.
        execute(&["ls", "ab"], "", 1000),
        execute(&["ls", "a", "b"], "", 1000),
        enqueue(Lane::Workspace, command_payload()),
        enqueue(
            background("title"),
            ItemPayload::Background(BackgroundPayload::GenerateTitle { from_turn: turn(1) }),
        ),
        enqueue(
            background("other"),
            ItemPayload::Background(BackgroundPayload::GenerateTitle { from_turn: turn(1) }),
        ),
        WorkCommand::Retry(RetryCommand {
            item: item(1),
            overrides: None,
        }),
        WorkCommand::Retry(RetryCommand {
            item: item(2),
            overrides: None,
        }),
        WorkCommand::Retry(RetryCommand {
            item: item(1),
            overrides: Some(TurnOverrides::default()),
        }),
        edit_move(1, MoveTo::Head),
        edit_move(2, MoveTo::Head),
        edit_move(1, MoveTo::Tail),
        edit_move(1, MoveTo::Before(item(2))),
        edit_move(1, MoveTo::After(item(2))),
        edit_move(1, MoveTo::After(item(3))),
        WorkCommand::Edit(EditCommand::Replace {
            item: item(1),
            expected: revision,
            payload: turn_payload("a"),
        }),
        WorkCommand::Edit(EditCommand::SetOptions {
            item: item(1),
            expected: revision,
            delivery: Some(Delivery::Steer),
            overrides: None,
        }),
        WorkCommand::Edit(EditCommand::SetOptions {
            item: item(1),
            expected: revision,
            delivery: Some(Delivery::NextTurn),
            overrides: None,
        }),
        WorkCommand::Edit(EditCommand::SetOptions {
            item: item(1),
            expected: revision,
            delivery: None,
            overrides: Some(TurnOverrides::default()),
        }),
        WorkCommand::Edit(EditCommand::Cancel {
            item: item(1),
            expected: None,
        }),
        WorkCommand::Edit(EditCommand::Cancel {
            item: item(1),
            expected: Some(revision),
        }),
        WorkCommand::Stop(StopScope::RunningTurn),
        WorkCommand::Stop(StopScope::Everything),
        WorkCommand::Stop(StopScope::Item(item(1))),
        WorkCommand::Stop(StopScope::Item(item(2))),
        WorkCommand::SetTitle(Title::new("a").unwrap()),
        WorkCommand::SetTitle(Title::new("b").unwrap()),
    ]
}

#[test]
fn digest_differs_for_every_distinct_command() {
    let mut seen: HashMap<CommandDigest, WorkCommand> = HashMap::new();
    for command in distinct_commands() {
        if let Some(previous) = seen.insert(command.digest(), command.clone()) {
            panic!("{previous:?} and {command:?} share a digest");
        }
    }
}

#[test]
fn digest_is_the_same_for_an_equal_command() {
    for (left, right) in distinct_commands().into_iter().zip(distinct_commands()) {
        assert_eq!(left, right);
        assert_eq!(left.digest(), right.digest());
    }
}

#[test]
fn digest_bytes_are_frozen() {
    let frozen = [
        (
            WorkCommand::Stop(StopScope::Everything),
            "2aad7e7cb475599219a3626a920a84883e59a4c40a998ed21e86c1a626eca68a",
        ),
        (
            turn_command("fix the test"),
            "dfea3b38468031fc96c0941942f8256d67bb7b72174bb5472db7c69951c29f58",
        ),
        (
            WorkCommand::Retry(RetryCommand {
                item: item(1),
                overrides: None,
            }),
            "1c890b9339dc9f318253092666ec1fc10dda7f80151a8963d94e10b7cfdc5432",
        ),
    ];
    for (command, expected) in frozen {
        assert_eq!(command.digest().to_string(), expected, "{command:?}");
    }
}

#[test]
fn field_framing_keeps_adjacent_fields_apart() {
    let digest = |fields: &[&str]| {
        let mut builder = CommandDigestBuilder::new("test");
        for field in fields {
            builder.text(field);
        }
        builder.finish()
    };
    assert_ne!(digest(&["ab", "c"]), digest(&["a", "bc"]));
    let mut absent = CommandDigestBuilder::new("test");
    absent.absent();
    let mut empty = CommandDigestBuilder::new("test");
    empty.text("");
    assert_ne!(absent.finish(), empty.finish());
    let mut uint = CommandDigestBuilder::new("test");
    uint.uint(1);
    let mut bytes = CommandDigestBuilder::new("test");
    bytes.bytes(&1_u64.to_be_bytes());
    assert_ne!(uint.finish(), bytes.finish());
}

#[test]
fn builder_kind_separates_commands_of_other_crates() {
    let one = CommandDigestBuilder::new("respond_approval").finish();
    let two = CommandDigestBuilder::new("stop").finish();
    assert_ne!(one, two);
}

#[test]
fn command_kind_text_fits_the_stored_column_and_names_each_edit() {
    let kinds = [
        (turn_command("a"), CommandKind::Enqueue),
        (edit_move(1, MoveTo::Head), CommandKind::MoveItem),
        (WorkCommand::Stop(StopScope::Everything), CommandKind::Stop),
    ];
    for (command, kind) in kinds {
        assert_eq!(command.kind(), kind);
    }
    for kind in CommandKind::ALL {
        assert!(kind.as_str().len() <= 48);
    }
}
