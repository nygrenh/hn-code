//! The argument table: what parses, into what, and what is refused.
use crate::prelude::*;

use std::time::Duration;

use clap::error::ErrorKind as ClapKind;

use crate::args::{
    Cli, Command, MastersCommand, ModeArg, ProfilesCommand, ProjectsCommand, SessionsCommand, parse,
};

const UUID: &str = "00000000-0000-4000-8000-000000000001";
const KEY: &str = "0101010101010101010101010101010101010101010101010101010101010101";

enum Expect {
    Parses(fn(&Cli) -> bool),
    Fails(ClapKind),
    FailsAny,
}

fn table() -> Vec<(Vec<&'static str>, Expect)> {
    use Expect::{Fails, FailsAny, Parses};
    vec![
        (
            vec![],
            Parses(|cli| {
                cli.command.is_none() && !cli.json && cli.timeout == Duration::from_secs(30)
            }),
        ),
        (
            vec!["--session", UUID, "--plain", "--reflow"],
            Parses(|cli| cli.session.is_some() && cli.plain && cli.reflow),
        ),
        (
            vec!["--json", "masters", "ls"],
            Parses(|cli| {
                cli.json && matches!(cli.command, Some(Command::Masters(MastersCommand::Ls)))
            }),
        ),
        (vec!["masters", "ls", "--json"], Parses(|cli| cli.json)),
        (
            vec!["--master", "lab", "-vv", "sessions", "ls"],
            Parses(|cli| cli.master.as_deref() == Some("lab") && cli.verbose == 2),
        ),
        (
            vec!["--timeout", "5", "masters", "ls"],
            Parses(|cli| cli.timeout == Duration::from_secs(5)),
        ),
        (vec!["--timeout", "0", "masters", "ls"], FailsAny),
        (
            vec!["masters", "add"],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Masters(MastersCommand::Add(add))) if add.master_key.is_none()),
            ),
        ),
        (
            vec![
                "masters",
                "add",
                "--label",
                "home",
                "--device-name",
                "laptop",
            ],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Masters(MastersCommand::Add(add))) if add.label.as_deref() == Some("home")),
            ),
        ),
        (
            vec![
                "masters",
                "add",
                "--master-key",
                KEY,
                "--endpoint",
                "ws://127.0.0.1:1",
                "--invite-id",
                UUID,
            ],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Masters(MastersCommand::Add(add))) if add.endpoint.len() == 1),
            ),
        ),
        (
            vec!["masters", "add", "--master-key", KEY],
            Fails(ClapKind::MissingRequiredArgument),
        ),
        (
            vec!["masters", "add", "--endpoint", "ws://127.0.0.1:1"],
            Fails(ClapKind::MissingRequiredArgument),
        ),
        // Invites and codes are never accepted as arguments.
        (
            vec!["masters", "add", "tau://pair?code=00"],
            Fails(ClapKind::UnknownArgument),
        ),
        (
            vec!["masters", "add", "--code", "00"],
            Fails(ClapKind::UnknownArgument),
        ),
        (
            vec![
                "sessions",
                "ls",
                "--limit",
                "200",
                "--archived",
                "--project",
                UUID,
            ],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Sessions(SessionsCommand::Ls(ls))) if ls.limit == 200 && ls.archived),
            ),
        ),
        (
            vec!["sessions", "ls"],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Sessions(SessionsCommand::Ls(ls))) if ls.limit == 50),
            ),
        ),
        (
            vec!["sessions", "ls", "--limit", "0"],
            Fails(ClapKind::ValueValidation),
        ),
        (
            vec!["sessions", "ls", "--limit", "201"],
            Fails(ClapKind::ValueValidation),
        ),
        (
            vec![
                "sessions",
                "new",
                "--project",
                UUID,
                "--mode",
                "plan",
                "--title",
                "t",
            ],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Sessions(SessionsCommand::New(new))) if new.mode == Some(ModeArg::Plan)),
            ),
        ),
        (
            vec!["sessions", "new", "--profile", UUID],
            Fails(ClapKind::MissingRequiredArgument),
        ),
        (
            vec!["sessions", "new", "--mode", "chaos"],
            Fails(ClapKind::InvalidValue),
        ),
        (
            vec!["projects", "add", "tau", "/srv/tau", "--branch", "main"],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Projects(ProjectsCommand::Add(add))) if add.path == "/srv/tau"),
            ),
        ),
        (
            vec!["projects", "add", "tau"],
            Fails(ClapKind::MissingRequiredArgument),
        ),
        (
            vec!["projects", "ls", "--archived"],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Projects(ProjectsCommand::Ls(ls))) if ls.archived),
            ),
        ),
        (
            vec![
                "profiles",
                "add",
                "p",
                "--provider",
                "openai",
                "--model",
                "gpt",
                "--reasoning",
                "high",
            ],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Profiles(ProfilesCommand::Add(add))) if !add.no_secret),
            ),
        ),
        (
            vec![
                "profiles",
                "add",
                "p",
                "--provider",
                "openai",
                "--model",
                "gpt",
                "--no-secret",
            ],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Profiles(ProfilesCommand::Add(add))) if add.no_secret),
            ),
        ),
        // API keys are never accepted as arguments.
        (
            vec![
                "profiles",
                "add",
                "p",
                "--provider",
                "openai",
                "--model",
                "gpt",
                "--api-key",
                "sk-1",
            ],
            Fails(ClapKind::UnknownArgument),
        ),
        (
            vec![
                "profiles",
                "add",
                "p",
                "--provider",
                "openai",
                "--model",
                "gpt",
                "--secret",
                "sk-1",
            ],
            Fails(ClapKind::UnknownArgument),
        ),
        (
            vec![
                "profiles",
                "add",
                "p",
                "--provider",
                "openai",
                "--model",
                "gpt",
                "sk-1",
            ],
            Fails(ClapKind::UnknownArgument),
        ),
        (
            vec!["profiles", "ls"],
            Parses(|cli| matches!(cli.command, Some(Command::Profiles(ProfilesCommand::Ls)))),
        ),
        (
            vec!["send", "--session", UUID, "hello"],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Send(send)) if send.text.as_deref() == Some("hello") && !send.wait),
            ),
        ),
        (
            vec![
                "send",
                "--session",
                UUID,
                "--steer",
                "--wait",
                "--mode",
                "ask",
                "-",
            ],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Send(send)) if send.steer && send.wait && send.mode == Some(ModeArg::Ask)),
            ),
        ),
        (
            vec!["send", "--session", "not-a-uuid", "hello"],
            Fails(ClapKind::ValueValidation),
        ),
        (
            vec!["stop", "--session", UUID, "--all"],
            Parses(|cli| matches!(&cli.command, Some(Command::Stop(stop)) if stop.all)),
        ),
        (
            vec!["follow", "--session", UUID, "--replay-only"],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Follow(follow)) if follow.replay_only),
            ),
        ),
        (
            vec!["approvals", "--session", UUID, "--recent", "--limit", "5"],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Approvals(list)) if list.recent && list.limit == 5 && list.session.is_some()),
            ),
        ),
        (vec!["approvals", "--recent"], FailsAny),
        (vec!["approvals", "--limit", "65"], FailsAny),
        (
            vec![
                "approve",
                UUID,
                UUID,
                "--remember",
                "run_command:run_process",
            ],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Approve(approve)) if approve.remember.as_deref() == Some("run_command:run_process")),
            ),
        ),
        (
            vec!["approve", UUID],
            Fails(ClapKind::MissingRequiredArgument),
        ),
        (
            vec!["approve", UUID, "nope"],
            Fails(ClapKind::ValueValidation),
        ),
        (
            vec!["deny", UUID, UUID, "--reason", "no"],
            Parses(|cli| matches!(&cli.command, Some(Command::Deny(deny)) if deny.reason == "no")),
        ),
        (
            vec!["deny", UUID, UUID],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Deny(deny)) if deny.reason.is_empty()),
            ),
        ),
        (
            vec![
                "exec",
                UUID,
                "--cwd",
                "src",
                "--timeout-s",
                "9",
                "--wait",
                "--",
                "ls",
                "-la",
            ],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Exec(exec)) if exec.argv == ["ls", "-la"] && exec.cwd == "src" && exec.timeout_s == 9 && exec.wait),
            ),
        ),
        (
            vec!["exec", UUID, "--", "ls"],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Exec(exec)) if exec.cwd.is_empty() && exec.timeout_s == 600 && !exec.wait),
            ),
        ),
        (vec!["exec", UUID], Fails(ClapKind::MissingRequiredArgument)),
        (vec!["exec", UUID, "--timeout-s", "0", "--", "ls"], FailsAny),
        (
            vec!["exec", UUID, "--timeout-s", "1801", "--", "ls"],
            FailsAny,
        ),
        (
            vec!["commit", UUID, "-m", "msg"],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Commit(commit)) if commit.message == "msg"),
            ),
        ),
        (
            vec!["commit", UUID],
            Fails(ClapKind::MissingRequiredArgument),
        ),
        (
            vec!["apply", UUID],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Apply(apply)) if apply.target.is_none()),
            ),
        ),
        (
            vec!["--no-bell", "apply", UUID, "--target", "main", "--wait"],
            Parses(|cli| {
                cli.no_bell
                    && matches!(&cli.command, Some(Command::Apply(apply)) if apply.target.as_deref() == Some("main") && apply.wait)
            }),
        ),
        (vec!["bogus"], Fails(ClapKind::InvalidSubcommand)),
        (vec!["--help"], Fails(ClapKind::DisplayHelp)),
        (vec!["--version"], Fails(ClapKind::DisplayVersion)),
    ]
}

#[test]
fn argument_table_parses_or_refuses_each_row() {
    for (args, expect) in table() {
        let argv = std::iter::once("tau").chain(args.iter().copied());
        match (parse(argv), expect) {
            (Ok(cli), Expect::Parses(check)) => {
                assert!(check(&cli), "{args:?} parsed into {cli:?}")
            }
            (Err(error), Expect::Fails(kind)) => assert_eq!(error.kind(), kind, "{args:?}"),
            (Err(_), Expect::FailsAny) => {}
            (Ok(cli), _) => panic!("{args:?} should fail, parsed {cli:?}"),
            (Err(error), Expect::Parses(_)) => panic!("{args:?} should parse: {error:?}"),
        }
    }
}
