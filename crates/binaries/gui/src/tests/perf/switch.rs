//! The session-switch veil fades by itself, without a frame subscription.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::{Duration, Instant};

use super::work::SMALL;
use super::{Rig, WIDTH, context, cursor, frame};
use crate::app::Message;

#[test]
fn the_veil_fades_by_itself_and_asks_for_the_scroll_restore() {
    let mut rig = Rig::new(SMALL);
    let mut settings = rig.app.appearance.settings();
    settings.reduce_motion = false;
    rig.app.apply_settings(settings);
    let idle = rig.app.subscription().units();
    let shown = rig.app.active.take().expect("stress session");
    rig.update(Message::SelectSession(shown));
    assert_eq!(rig.app.subscription().units(), idle);

    let pal = context(iced::Size::new(1.0, 1.0), true, 1.0).pal;
    // Held at the start, so a slow machine cannot finish the fade first.
    rig.app.switch_start = Some(Instant::now() + Duration::from_secs(60));
    let (veiled, sent) = rig.show(WIDTH, |harness| {
        let sent = frame(harness, &[]);
        (harness.draw(pal, cursor()), sent)
    });
    assert!(
        sent.iter().any(|m| matches!(m, Message::SwitchShown)),
        "{sent:?}"
    );
    rig.update(Message::SwitchShown);
    assert!(!rig.app.restore);

    rig.app.switch_start = Instant::now().checked_sub(Duration::from_secs(60));
    let (clear, sent) = rig.show(WIDTH, |harness| {
        let sent = frame(harness, &[]);
        (harness.draw(pal, cursor()), sent)
    });
    assert!(
        !sent.iter().any(|m| matches!(m, Message::SwitchShown)),
        "{sent:?}"
    );
    assert!(veiled.data() != clear.data());
}
