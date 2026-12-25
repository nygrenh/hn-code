//! Turns that fill a small window again and again.

use agent::{
    ChatMessage, ChatRequest, FinishReason, ModelEvent, ModelProvider, ProviderCaps,
    re_exports::{BoxStream, CancellationToken},
};
use hn_code_turn_engine::{
    ContextBudget, Outcome, TurnConfig, TurnFact, TurnPorts, WindowSource, run_turn,
};
use proptest::prelude::*;
use session::re_exports::{FailureClass, Mode};

use crate::{fixtures::*, stubs::Ports, summary::GOOD};

const SUMMARY_NOTE: &str = "[Note from the system: the earlier conversation was summarised";

/// Works round after round and writes a summary when asked for one.
struct Worker {
    work: FakeProvider,
    summaries: FakeProvider,
}

impl ModelProvider for Worker {
    fn stream<'a>(
        &'a self,
        request: ChatRequest,
        cancel: CancellationToken,
    ) -> BoxStream<'a, Result<ModelEvent, agent::Error>> {
        let asked = matches!(request.messages().last(), Some(ChatMessage::User { text })
            if text.starts_with("Do not continue the task."));
        match asked {
            true => self.summaries.stream(request, cancel),
            false => self.work.stream(request, cancel),
        }
    }

    fn capabilities(&self) -> ProviderCaps {
        self.work.capabilities()
    }
}

/// A round that writes `bytes` and calls a tool that does not exist.
fn round(bytes: usize) -> Vec<Step> {
    let mut steps = vec![start(0), delta(0, &"x".repeat(bytes))];
    steps.extend(script_steps("c1", &[("ghost", "{}")]));
    steps.push(finish(FinishReason::ToolUse));
    steps
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn a_long_turn_only_shortens_what_it_sends_with_a_new_root(
        window in 8_192_u64..32_768,
        sizes in proptest::collection::vec(100_usize..9_000, 1..40),
    ) {
        let input_limit = window - window / 8;
        let mut rounds: Vec<_> = sizes.iter().map(|size| round(*size)).collect();
        rounds.push(text_round("done"));
        let worker = Worker {
            work: FakeProvider::new(rounds),
            summaries: FakeProvider::new(vec![text_round(GOOD)]),
        };
        let port = FakePort::new("do it");
        let mut spec = spec(Mode::Agent, TurnConfig::default());
        spec.budget = ContextBudget::of_window(window, WindowSource::User, input_limit);
        let registry = composition(Vec::new());
        let tool_ports = Ports::new();
        let ports = TurnPorts {
            provider: &worker,
            tools: &registry,
            tool_ports: tool_ports.tool_ports(),
            port: &port,
            opening: None,
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .start_paused(true)
            .build()
            .expect("runtime");
        let report = runtime.block_on(run_turn(spec, ports, CancellationToken::new()));

        let sent = worker.work.requests();
        let mut roots = Vec::new();
        for (index, request) in sent.iter().enumerate() {
            prop_assert!((request.input_bytes() as u64) < input_limit * 3, "it fits");
            let ChatMessage::User { text } = &request.messages()[0] else {
                panic!("a request starts with a user message");
            };
            let root = text.starts_with(SUMMARY_NOTE).then(|| text.clone());
            if let Some(before) = index.checked_sub(1).map(|index| &sent[index])
                && roots.last() == Some(&root)
            {
                prop_assert!(request.messages().starts_with(before.messages()));
            }
            roots.push(root);
        }
        // Every change of what is sent is a stored summary, at most one per round.
        roots.dedup();
        let facts = port.facts();
        let started = facts.iter().filter(|fact| matches!(fact, TurnFact::SummaryStarted(_)));
        prop_assert!(started.count() <= sent.len() + 1);
        let written = facts.iter().filter(|fact| {
            matches!(fact, TurnFact::SummaryEnded { result, .. } if result.is_ok())
        });
        let written = written.count();
        prop_assert!(roots.len() == written + 1 || roots.len() == written, "{written}");
        match report.outcome {
            Outcome::Completed { .. } => prop_assert_eq!(sent.len(), sizes.len() + 1),
            Outcome::Failed { failure, .. } => {
                prop_assert_eq!(failure.class, FailureClass::ContextTooLarge);
            }
            other => panic!("{other:?}"),
        }
    }
}
