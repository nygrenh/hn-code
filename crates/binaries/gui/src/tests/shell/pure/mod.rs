//! Follow rule, session view state and arguments.
use crate::prelude::*;

use crate::args::{Content, Parsed, parse};
use crate::conversation::window::ScrollState;
use crate::session_ui::{NEAR, SessionUi, follow_after};

#[test]
fn clear_runs_the_live_app_and_excludes_other_modes() {
    let args = |values: &[&str]| parse(values.iter().map(|value| (*value).to_owned()));
    let Ok(Parsed::Run(options)) = args(&["--clear"]) else {
        panic!("--clear should run");
    };
    assert!(options.clear);
    for other in ["--demo", "--gallery", "--reset-db"] {
        args(&["--clear", other]).unwrap_err();
    }
}

#[test]
fn reset_arguments_select_maintenance_and_reject_demo() {
    let args = |values: &[&str]| parse(values.iter().map(|value| (*value).to_owned()));
    assert_eq!(args(&["--reset-db"]).unwrap(), Parsed::ResetDb(None));
    assert_eq!(
        args(&["--config-dir", "/x", "--reset-db"]).unwrap(),
        Parsed::ResetDb(Some("/x".into()))
    );
    for values in [["--reset-db", "--demo"], ["--demo", "--reset-db"]] {
        assert_eq!(args(&values).unwrap_err().kind(), ErrorKind::Usage);
    }
}

#[test]
fn growing_content_keeps_following() {
    assert!(follow_after(true, 500.0, 500.0, 620.0));
}

#[test]
fn scrolling_up_unfollows() {
    assert!(!follow_after(true, 500.0, 420.0, 520.0));
}

#[test]
fn stays_unfollowed_while_content_grows() {
    assert!(!follow_after(false, 300.0, 300.0, 900.0));
}

#[test]
fn reaching_the_end_refollows() {
    assert!(follow_after(false, 300.0, 596.0, 600.0));
    assert!(follow_after(false, 300.0, 600.0 - NEAR, 600.0));
    assert!(!follow_after(false, 300.0, 600.0 - NEAR - 1.0, 600.0));
}

#[test]
fn sub_pixel_jitter_does_not_unfollow() {
    assert!(follow_after(true, 500.0, 499.6, 900.0));
}

#[test]
fn session_state_roundtrips_independently() {
    let (mut a, mut b) = (SessionUi::default(), SessionUi::default());
    let mut away = ScrollState::default();
    away.place(120.0);
    a.save("draft a".into(), away);
    b.save(String::new(), ScrollState::default());
    assert_eq!(a.draft, "draft a");
    assert_eq!(a.scroll.offset(), 120.0);
    assert!(!a.scroll.follow() && b.scroll.follow());
    assert_ne!(a, b);
}

#[test]
fn arguments_parse_and_reject_unknown_flags() {
    let args = |v: &[&str]| parse(v.iter().map(|s| (*s).to_owned()));
    let Ok(Parsed::Run(o)) = args(&["--demo", "--config-dir", "/x"]) else {
        panic!()
    };
    assert_eq!(o.content, Content::Demo);
    assert_eq!(o.config_dir.as_deref(), Some(std::path::Path::new("/x")));
    assert_eq!(args(&["-h"]).unwrap(), Parsed::Help);
    assert_eq!(args(&["--bogus"]).unwrap_err().kind(), ErrorKind::Usage);
    assert_eq!(
        args(&["--config-dir"]).unwrap_err().kind(),
        ErrorKind::Usage
    );
}

#[test]
fn explicit_config_dir_wins() {
    let dir = std::path::Path::new("/tmp/explicit");
    assert_eq!(crate::config::config_dir(Some(dir)).as_deref(), Some(dir));
    assert_eq!(crate::config::state_path(dir), dir.join("gui-state.json"));
}
