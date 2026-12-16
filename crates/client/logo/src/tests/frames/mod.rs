//! The resting frame over the whole state space.
use crate::prelude::*;

use crate::{
    Action, Activity, Cells, CursorShape, Failure, Link, Mode, Motion, Object, Phrasing, Question,
    Scene, State, Tone, Trust, frame, resting,
};

use super::support::{pending, show, states};

#[test]
fn every_state_fits_every_width_and_never_varies() {
    for state in states() {
        for phrasing in 0..3 {
            let scene = Scene::new(&state, Phrasing(phrasing));
            for cells in (3..=22).map(Cells::new) {
                let drawn = frame(&scene, cells);
                assert!(drawn.width() <= cells, "{} at {cells:?}", show(&drawn));
                assert_eq!(drawn, frame(&scene, cells));
            }
        }
    }
}

#[test]
fn precedence_hides_what_must_not_show() {
    for state in states() {
        let drawn = frame(&Scene::new(&state, Phrasing(0)), Cells::SIDEBAR);
        let text = drawn.plain();
        let shape = drawn.cursor.map(|c| c.shape);
        if state.link == Link::Down {
            assert!(drawn.spans.iter().all(|s| s.tone == Tone::Muted), "{text}");
            assert_eq!(shape, Some(CursorShape::Hollow));
        } else if state.pending.is_some() {
            assert!(text.ends_with(" [y/N]"), "{text}");
            assert!(!text.contains("hn-code") && !text.contains("[1]"));
            assert_eq!(shape, Some(CursorShape::Block));
        } else {
            assert!(text.contains("hn-code"), "{text}");
            assert_eq!(text.starts_with('#'), state.trust == Trust::Root);
            assert_eq!(text.ends_with("[1]"), state.failure == Failure::Unseen);
            let working = state.activity == Activity::Working;
            assert_eq!(shape == Some(CursorShape::Blinking), working);
        }
    }
}

#[test]
fn flags_shrink_and_the_name_never_does() {
    let state = State {
        trust: Trust::Root,
        mode: Mode::ReadOnly,
        failure: Failure::Unseen,
        ..State::default()
    };
    let at = |cells| show(&frame(&Scene::new(&state, Phrasing(0)), Cells::new(cells)));
    assert_eq!(at(26), "# hn-code --read-only [1]█");
    assert_eq!(at(22), "# hn-code --ro [1]█");
    assert_eq!(at(16), "# hn-code [1]█");
    assert_eq!(at(14), "# hn-code [1]█");
    assert_eq!(at(13), "#1");
    assert_eq!(at(3), "#1");
}

#[test]
fn a_question_too_wide_collapses_to_its_hint() {
    let state = State {
        pending: Some(pending(1, Action::Other)),
        ..State::default()
    };
    let at = |cells| show(&frame(&Scene::new(&state, Phrasing(0)), Cells::new(cells)));
    assert_eq!(at(16), "continue? [y/N]█");
    assert_eq!(at(10), "ok? [y/N]█");
    assert_eq!(at(9), "y/N");
}

#[test]
fn reduced_motion_stills_the_working_cursor() {
    let state = State {
        activity: Activity::Working,
        ..State::default()
    };
    let scene = Scene::new(&state, Phrasing(0));
    assert_eq!(
        show(&resting(&scene, Cells::SIDEBAR, Motion::Full)),
        "› hn-code▒"
    );
    assert_eq!(
        show(&resting(&scene, Cells::SIDEBAR, Motion::Reduced)),
        "› hn-code_"
    );
}

#[test]
fn questions_shrink_down_the_ladder() {
    let ask = |action, phrasing, cells| {
        Question {
            action,
            phrasing: Phrasing(phrasing),
        }
        .text(Cells::new(cells))
    };
    let long = || Action::Edit(Object::file("a/settings.rs"));
    assert_eq!(ask(long(), 0, 30), "overwrite settings.rs?");
    assert_eq!(ask(long(), 0, 25), "overwrite sett…rs?");
    assert_eq!(ask(long(), 0, 22), "overwrite file?");
    assert_eq!(ask(long(), 0, 20), "edit sett…rs?");
    assert_eq!(ask(long(), 0, 13), "edit?");
    let run = Action::Run(Object::program("/usr/bin/cargo build --token=x"));
    assert_eq!(ask(run.clone(), 2, 22), "cargo: run?");
    assert_eq!(ask(run, 0, 16), "run?");
}

#[test]
fn objects_carry_no_arguments_paths_or_secrets() {
    for refused in [
        "",
        "TOKEN=abc cargo",
        "\"quoted\"",
        "-rf",
        "$(reboot)",
        "a-very-long-program",
        "cafe\u{301}",
        "?",
    ] {
        assert_eq!(Object::program(refused), None, "{refused}");
    }
    for refused in ["dir/", "x/[y]", "a/#b", "a/b c", "..", "k=v/x"] {
        assert_eq!(Object::file(refused), None, "{refused}");
    }
    let program = Object::program("./scripts/run.sh --password hunter2").unwrap();
    assert_eq!(program.as_str(), "run.sh");
    assert!(pending(1, Action::Other).action == Action::Other);
}
