//! The per-session rate limit and replace ids.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::{Duration, Instant};

use client_state::re_exports::{MasterId, SessionId};
use client_state::view::Q;

use super::{Alert, Desk, GAP};

fn session(n: u8) -> Q<SessionId> {
    Q::new(
        MasterId::from_static_pub(&[1; 32]),
        SessionId::from_bytes([n; 16]),
    )
}

fn alert(n: u8, limited: bool) -> Alert {
    Alert {
        session: session(n),
        text: "x".into(),
        limited,
    }
}

#[test]
fn a_session_gets_one_limited_alert_per_gap_but_every_approval() {
    let mut desk = Desk::default();
    let t0 = Instant::now();
    desk.push(alert(1, true), t0);
    desk.push(alert(1, true), t0 + Duration::from_secs(5));
    desk.push(alert(2, true), t0 + Duration::from_secs(5));
    desk.push(alert(1, false), t0 + Duration::from_secs(6));
    desk.push(alert(1, false), t0 + Duration::from_secs(7));
    assert_eq!(desk.take().len(), 4);
    desk.push(alert(1, true), t0 + GAP);
    assert_eq!(desk.take().len(), 1, "allowed again after the gap");
}

#[test]
fn a_shown_notification_is_replaced_by_the_next_one_of_its_session() {
    let mut desk = Desk::default();
    let now = Instant::now();
    desk.push(alert(1, false), now);
    let ids: Vec<_> = desk.take().into_iter().map(|(_, id)| id).collect();
    assert_eq!(ids, [None]);
    desk.remember(session(1), Some(9));
    desk.push(alert(1, false), now);
    desk.push(alert(2, false), now);
    let ids: Vec<_> = desk.take().into_iter().map(|(_, id)| id).collect();
    assert_eq!(ids, [Some(9), None]);
    desk.remember(session(1), None);
    desk.push(alert(1, false), now);
    let ids: Vec<_> = desk.take().into_iter().map(|(_, id)| id).collect();
    assert_eq!(ids, [None], "no printed id, plain send");
}
