//! Object safety, auto traits and redacting Debug of the public surface.

use std::sync::Arc;

use agent::re_exports::CancellationToken;
use hn_code_turn_engine::{
    ApprovalVerdict, Outcome, PartialBlock, TurnConfig, TurnDelta, TurnFact, TurnPort, TurnPorts,
    TurnReport, TurnSpec, run_turn,
};
use session::re_exports::{BlockId, ToolCallId};

use crate::fixtures::*;

fn assert_send_sync<T: Send + Sync + ?Sized>() {}
fn assert_send<T: Send>(_: &T) {}

#[test]
fn port_is_object_safe_send_and_sync() {
    let port: Arc<dyn TurnPort> = Arc::new(FakePort::new("hi"));
    assert_send_sync::<dyn TurnPort>();
    port.delta(TurnDelta::Block {
        block: BlockId::from_bytes([1; 16]),
        text: "x".to_owned(),
    });
    assert_send_sync::<TurnFact>();
    assert_send_sync::<TurnSpec>();
    assert_send_sync::<TurnPorts<'static>>();
    assert_send_sync::<TurnReport>();
    assert_send_sync::<Outcome>();
}

#[test]
fn run_turn_future_is_send_so_an_actor_can_spawn_it() {
    let provider = FakeProvider::new(vec![text_round("x")]);
    let port = FakePort::new("hi");
    let registry = composition(Vec::new());
    let tool_ports = crate::stubs::Ports::new();
    let ports = TurnPorts {
        provider: &provider,
        tools: &registry,
        tool_ports: tool_ports.tool_ports(),
        port: &port,
        opening: None,
    };
    let future = run_turn(
        spec(session::re_exports::Mode::Agent, TurnConfig::default()),
        ports,
        CancellationToken::new(),
    );
    assert_send(&future);
}

#[test]
fn debug_output_redacts_text() {
    let secret = "secret-text";
    let rendered = [
        format!(
            "{:?}",
            TurnFact::BlockCompleted {
                block: BlockId::from_bytes([1; 16]),
                text: secret.to_owned()
            }
        ),
        format!(
            "{:?}",
            TurnDelta::ToolOutput {
                tool_call: ToolCallId::from_bytes([2; 16]),
                stream: agent::re_exports::OutputStream::Stdout,
                offset: 0,
                data: secret.as_bytes().to_vec(),
            }
        ),
        format!(
            "{:?}",
            PartialBlock {
                block: BlockId::from_bytes([1; 16]),
                text: secret.to_owned()
            }
        ),
        format!(
            "{:?}",
            ApprovalVerdict::Denied {
                reason: Some(secret.to_owned())
            }
        ),
        format!(
            "{:?}",
            spec(session::re_exports::Mode::Agent, TurnConfig::default())
        ),
    ];
    for text in rendered {
        assert!(!text.contains(secret), "{text}");
        assert!(!text.contains("be brief"), "{text}");
        assert!(!text.is_empty());
    }
}
