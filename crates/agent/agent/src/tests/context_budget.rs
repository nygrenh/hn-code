use crate::prelude::*;

#[test]
fn candidate_page_boundary_does_not_discard_latest_complete_exchange() {
    let history = vec![
        crate::ChatTurn::try_new(crate::ChatRole::Assistant, "older partial turn").unwrap(),
        crate::ChatTurn::try_new(crate::ChatRole::User, "recent question").unwrap(),
        crate::ChatTurn::try_new(crate::ChatRole::Assistant, "recent answer").unwrap(),
    ];
    let request = crate::ChatRequest::try_new_bounded(
        id_base::TurnId::random().unwrap(),
        history,
        "next",
        crate::ContextBudget::try_new(1024, 24, 64).unwrap(),
        0,
    )
    .unwrap();
    assert_eq!(request.history().len(), 2);
    assert_eq!(
        request.history().first().unwrap().content(),
        "recent question"
    );
    assert_eq!(request.context_stats().omitted_history_turns, 1);
}

#[test]
fn provider_system_text_is_checked_before_the_request_is_sent() {
    let request = ChatRequest::try_new_bounded(
        TurnId::random().unwrap(),
        Vec::new(),
        "now",
        ContextBudget::try_new(8, 0, 0).unwrap(),
        0,
    )
    .unwrap();
    request.validate_provider_context(5).unwrap();
    assert!(request.validate_provider_context(6).is_err());
    assert!(request.validate_provider_context(usize::MAX).is_err());
}

proptest::proptest! {
    #[test]
    fn bounded_selection_respects_byte_limits_for_unicode(
        user in ".{1,64}", assistant in ".{1,128}", current in ".{1,64}",
        limit in 1usize..4096, reserved in 0usize..512,
    ) {
        let history = vec![
            ChatTurn::try_new(ChatRole::User, user).unwrap(),
            ChatTurn::try_new(ChatRole::Assistant, assistant).unwrap(),
        ];
        let result = ChatRequest::try_new_bounded(TurnId::random().unwrap(), history, current.clone(), ContextBudget::try_new(limit, 2, 0).unwrap(), reserved);
        match result {
            Ok(request) => {
                proptest::prop_assert_eq!(request.content(), current.as_str());
                proptest::prop_assert!(request.context_stats().total_input_bytes <= limit);
                proptest::prop_assert!(matches!(request.history().len(), 0 | 2));
                proptest::prop_assert!(request.history().is_empty() || request.history().first().unwrap().role() == ChatRole::User);
            }
            Err(_) => proptest::prop_assert!(current.len().saturating_add(reserved) > limit),
        }
    }
}

fn turn(role: ChatRole, text: &str) -> ChatTurn {
    ChatTurn::try_new(role, text).unwrap()
}

fn budget(input: usize, turns: usize, tool_text: usize) -> ContextBudget {
    ContextBudget::try_new(input, turns, tool_text).unwrap()
}

#[test]
fn bounded_request_keeps_newest_complete_pairs_and_reports_omissions() {
    let history = vec![
        turn(ChatRole::User, "u0"),
        turn(ChatRole::Assistant, "a0"),
        turn(ChatRole::User, "u1"),
        turn(ChatRole::Assistant, "a1"),
        turn(ChatRole::User, "u2"),
        turn(ChatRole::Assistant, "a2"),
    ];
    let request = ChatRequest::try_new_bounded(
        TurnId::random().unwrap(),
        history,
        "now",
        budget(15, 4, 4),
        4,
    )
    .unwrap();

    assert_eq!(request.history().len(), 4);
    let retained_content: Vec<_> = request.history().iter().map(ChatTurn::content).collect();
    assert_eq!(retained_content, vec!["u1", "a1", "u2", "a2"]);
    assert_eq!(request.content(), "now");
    assert_eq!(request.context_stats().omitted_history_turns, 2);
    assert_eq!(request.context_stats().total_input_bytes, 15);
}

#[test]
fn bounded_selection_counts_utf8_bytes_and_never_slices_assistant_text() {
    let history = vec![
        turn(ChatRole::User, "ok"),
        turn(ChatRole::Assistant, &"界🙂".repeat(1_000)),
    ];
    let request = ChatRequest::try_new_bounded(
        TurnId::random().unwrap(),
        history,
        "current",
        budget(16, 2, 0),
        0,
    )
    .unwrap();

    assert!(request.history().is_empty());
    assert_eq!(request.content(), "current");
    assert_eq!(request.context_stats().omitted_history_turns, 2);
}

#[test]
fn oversized_assistant_turn_can_be_truncated_on_utf8_boundary_with_report() {
    let (turn, truncated) =
        ChatTurn::try_new_truncated(ChatRole::Assistant, "🙂🙂more", 5).unwrap();
    assert!(truncated);
    assert_eq!(turn.content(), "🙂");
    assert_eq!(turn.content().len(), 4);
}

#[test]
fn workspace_context_replaces_its_reservation_in_usage_stats() {
    let history = vec![turn(ChatRole::User, "u"), turn(ChatRole::Assistant, "a")];
    let request = ChatRequest::try_new_bounded(
        TurnId::random().unwrap(),
        history,
        "now",
        budget(24, 2, 0),
        10,
    )
    .unwrap();
    assert_eq!(request.context_stats().total_input_bytes, 15);
    let request = request.with_workspace_context("workspace").unwrap();
    assert_eq!(request.workspace_context(), Some("workspace"));
    assert_eq!(request.context_stats().workspace_context_bytes, 9);
    assert_eq!(request.context_stats().reserved_context_bytes, 0);
    assert_eq!(request.context_stats().total_input_bytes, 14);
}

#[test]
fn bounded_constructor_rejects_current_message_that_cannot_fit() {
    let error = ChatRequest::try_new_bounded(
        TurnId::random().unwrap(),
        Vec::new(),
        "🙂🙂",
        budget(7, 0, 0),
        0,
    )
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidRequest);
}

#[test]
fn aggregate_tool_activity_is_rejected_before_request_can_reach_provider() {
    let activity = || {
        let call = ToolCall::try_new("id", "x", "{}").unwrap();
        let result = ToolResult::try_new("id", "z").unwrap();
        ToolActivity::try_new(vec![call], vec![result]).unwrap()
    };
    let request = ChatRequest::try_new_bounded(
        TurnId::random().unwrap(),
        Vec::new(),
        "x",
        budget(64, 0, 12),
        0,
    )
    .unwrap()
    .with_tool_activity(activity())
    .unwrap();
    assert!(request.context_stats().tool_text_bytes <= 12);
    let error = request.with_tool_activity(activity()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidRequest);
}

#[test]
fn tool_definitions_are_included_in_the_aggregate_input_budget() {
    let tool = ToolDefinition::try_new("tool", "description", "{}").unwrap();
    let request = ChatRequest::try_new_bounded(
        TurnId::random().unwrap(),
        Vec::new(),
        "x",
        budget(17, 0, 20),
        0,
    )
    .unwrap();
    let error = request.with_tools(vec![tool]).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidRequest);
}
