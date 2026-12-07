//! Global flags around subcommands and the `--reset-db` guard.
use crate::prelude::*;

use crate::args::{self, Command};

#[test]
fn global_flags_work_before_and_after_every_subcommand() {
    let flags = ["--data-dir", "/d", "--listen", "127.0.0.1:1"];
    for sub in [
        vec!["background"],
        vec!["background", "--invite"],
        vec!["invite"],
        vec!["status"],
        vec!["stop"],
        vec!["devices", "list"],
        vec!["serve"],
    ] {
        let before = [&["hn-code-master"][..], &flags, &sub].concat();
        let after = [&["hn-code-master"][..], &sub, &flags].concat();
        for argv in [before, after] {
            let cli =
                args::parse(argv.clone()).unwrap_or_else(|error| panic!("{argv:?}: {error:?}"));
            let overrides = cli.overrides();
            assert_eq!(
                overrides.data_dir.as_deref(),
                Some(std::path::Path::new("/d")),
                "{argv:?}"
            );
            assert_eq!(overrides.listen.as_deref(), Some("127.0.0.1:1"), "{argv:?}");
            assert!(cli.command.is_some(), "{argv:?}");
        }
    }
}

#[test]
fn background_invite_is_opt_in() {
    let cli = args::parse(["hn-code-master", "background"]).unwrap();
    assert!(matches!(
        cli.command,
        Some(Command::Background { invite: false, .. })
    ));
}

#[test]
fn reset_db_is_refused_with_any_subcommand() {
    for argv in [
        vec!["hn-code-master", "--reset-db", "background"],
        vec!["hn-code-master", "--reset-db", "status"],
        vec!["hn-code-master", "--data-dir", "/d", "--reset-db", "invite"],
    ] {
        let error = args::parse(argv.clone()).unwrap_err();
        assert_eq!(
            error.kind(),
            clap::error::ErrorKind::ArgumentConflict,
            "{argv:?}"
        );
    }
    let cli = args::parse(["hn-code-master", "--data-dir", "/d", "--reset-db"]).unwrap();
    assert!(cli.reset_db);
}
