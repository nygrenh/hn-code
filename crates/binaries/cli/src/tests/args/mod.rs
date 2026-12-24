//! The argument table: what parses, into what, and what is refused.
use crate::prelude::*;

use std::time::Duration;

use clap::error::ErrorKind as ClapKind;

use crate::args::{
    BranchCommand, Cli, Command, DevicesCommand, InvitesCommand, MastersCommand, ModeArg,
    PlansCommand, PolicyCommand, ProfilesCommand, ProjectsCommand, QueueCommand, SessionsCommand,
    Switch, TitleCommand, parse,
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
        (vec!["--reset-db"], Parses(|cli| cli.reset_db)),
        (
            vec!["--reset-db", "masters", "ls"],
            Fails(ClapKind::ArgumentConflict),
        ),
        (
            vec!["masters", "ls", "--reset-db"],
            Fails(ClapKind::ArgumentConflict),
        ),
        (
            vec!["--reset-db", "--plain"],
            Fails(ClapKind::ArgumentConflict),
        ),
        (
            vec!["--reset-db", "--master", "lab"],
            Fails(ClapKind::ArgumentConflict),
        ),
        (
            vec![],
            Parses(|cli| {
                cli.command.is_none() && !cli.json && cli.timeout == Duration::from_secs(30)
            }),
        ),
        (
            vec!["plans", "accept", "--session", UUID, UUID],
            Fails(ClapKind::MissingRequiredArgument),
        ),
        (
            vec![
                "plans",
                "accept",
                "--session",
                UUID,
                UUID,
                "--start",
                "later",
            ],
            Fails(ClapKind::InvalidValue),
        ),
        (
            vec![
                "plans",
                "accept",
                "--session",
                UUID,
                UUID,
                "--start",
                "fresh",
            ],
            Parses(|cli| {
                cli.command.as_ref().is_some_and(Command::mutates)
                    && matches!(&cli.command, Some(Command::Plans(PlansCommand::Accept(args)))
                        if args.note.is_empty()
                            && args.start.choice() == client_present::PlanChoice::Fresh)
            }),
        ),
        (
            vec!["plans", "show", "--session", UUID],
            Parses(|cli| !cli.command.as_ref().is_some_and(Command::mutates)),
        ),
        (
            vec!["sessions", "context", UUID],
            Parses(|cli| !cli.command.as_ref().is_some_and(Command::mutates)),
        ),
        (
            vec!["--session", UUID, "--plain", "--reflow"],
            Parses(|cli| cli.session.is_some() && cli.plain && cli.reflow),
        ),
        (
            vec!["--idempotency-key", UUID, "send", "--session", UUID, "hi"],
            Parses(|cli| {
                cli.idempotency_key
                    .is_some_and(|key| key.to_string() == UUID)
                    && cli.command.as_ref().is_some_and(Command::mutates)
            }),
        ),
        (
            vec![
                "--idempotency-key",
                "00000000-0000-1000-8000-000000000001",
                "send",
                "--session",
                UUID,
                "hi",
            ],
            Fails(ClapKind::ValueValidation),
        ),
        (
            vec!["queue", UUID],
            Parses(|cli| !cli.command.as_ref().is_some_and(Command::mutates)),
        ),
        (
            vec!["queue", "cancel", UUID, UUID],
            Parses(|cli| cli.command.as_ref().is_some_and(Command::mutates)),
        ),
        (
            vec!["sessions", "ls"],
            Parses(|cli| !cli.command.as_ref().is_some_and(Command::mutates)),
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
            vec!["masters", "add", "hn-code://pair?code=00"],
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
            Parses(
                |cli| matches!(&cli.command, Some(Command::Sessions(SessionsCommand::New(new))) if new.mode.is_none() && new.profile.is_some()),
            ),
        ),
        (
            vec!["sessions", "new", "--mode", "chaos"],
            Fails(ClapKind::InvalidValue),
        ),
        (
            vec![
                "projects",
                "add",
                "hn-code",
                "/srv/hn-code",
                "--branch",
                "main",
            ],
            Fails(ClapKind::UnknownArgument),
        ),
        (
            vec!["projects", "add", "hn-code"],
            Fails(ClapKind::MissingRequiredArgument),
        ),
        (
            vec!["projects", "ls", "--archived"],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Projects(ProjectsCommand::Ls(ls))) if ls.archived),
            ),
        ),
        (
            vec!["projects", "ls"],
            Parses(|cli| !cli.command.as_ref().is_some_and(Command::mutates)),
        ),
        (
            vec!["projects", "rename", UUID, "new name"],
            Parses(|cli| {
                cli.command.as_ref().is_some_and(Command::mutates)
                    && matches!(&cli.command, Some(Command::Projects(ProjectsCommand::Rename(rename))) if rename.name == "new name")
            }),
        ),
        (
            vec!["projects", "rename", UUID],
            Fails(ClapKind::MissingRequiredArgument),
        ),
        (
            vec!["projects", "unarchive", UUID],
            Parses(|cli| {
                cli.command.as_ref().is_some_and(Command::mutates)
                    && matches!(
                        &cli.command,
                        Some(Command::Projects(ProjectsCommand::Unarchive(_)))
                    )
            }),
        ),
        (
            vec!["projects", "unarchive"],
            Fails(ClapKind::MissingRequiredArgument),
        ),
        (
            vec!["projects", "rename", "not-a-uuid", "name"],
            Fails(ClapKind::ValueValidation),
        ),
        (
            vec!["projects", "archive", UUID],
            Parses(|cli| {
                cli.command.as_ref().is_some_and(Command::mutates)
                    && matches!(
                        &cli.command,
                        Some(Command::Projects(ProjectsCommand::Archive(_)))
                    )
            }),
        ),
        (
            vec!["projects", "archive"],
            Fails(ClapKind::MissingRequiredArgument),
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
        (
            vec!["scripts", "--session", UUID, "--full", "--after", "5"],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Scripts(list)) if list.full && list.after == Some(5)),
            ),
        ),
        (
            vec!["calls", "--session", UUID, UUID, "--from", "3"],
            Parses(|cli| matches!(&cli.command, Some(Command::Calls(calls)) if calls.from == 3)),
        ),
        (
            vec!["calls", "--session", UUID, UUID, "--from", "0"],
            FailsAny,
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
        // P5: lifecycle, queue, history, policy, title, masters rm.
        (
            vec!["masters", "rm", "lab"],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Masters(MastersCommand::Rm(rm))) if rm.master == "lab"),
            ),
        ),
        (
            vec!["masters", "rm"],
            Fails(ClapKind::MissingRequiredArgument),
        ),
        // P6: masters set, rm --revoke, devices, invites.
        (
            vec!["masters", "rm", "lab", "--revoke"],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Masters(MastersCommand::Rm(rm))) if rm.revoke),
            ),
        ),
        (
            vec!["masters", "set", "lab", "--auto-connect", "off"],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Masters(MastersCommand::Set(set))) if set.auto_connect == Switch::Off && set.master == "lab"),
            ),
        ),
        (
            vec!["masters", "set", "lab", "--auto-connect", "maybe"],
            Fails(ClapKind::InvalidValue),
        ),
        (
            vec!["masters", "set", "lab"],
            Fails(ClapKind::MissingRequiredArgument),
        ),
        (
            vec!["devices", "ls"],
            Parses(|cli| {
                matches!(cli.command, Some(Command::Devices(DevicesCommand::Ls)))
                    && !cli.command.as_ref().is_some_and(Command::mutates)
            }),
        ),
        (
            vec!["devices", "rename", "laptop", "work laptop"],
            Parses(|cli| {
                matches!(&cli.command, Some(Command::Devices(DevicesCommand::Rename(rename))) if rename.name == "work laptop")
                    && cli.command.as_ref().is_some_and(Command::mutates)
            }),
        ),
        (
            vec!["--master", "lab", "devices", "revoke", "laptop"],
            Parses(|cli| {
                cli.master.as_deref() == Some("lab")
                    && matches!(&cli.command, Some(Command::Devices(DevicesCommand::Revoke(device))) if device.device == "laptop")
            }),
        ),
        (
            vec!["invites", "create"],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Invites(InvitesCommand::Create(create))) if create.ttl == 600 && create.label.is_empty()),
            ),
        ),
        (
            vec![
                "--idempotency-key",
                UUID,
                "invites",
                "create",
                "--label",
                "phone",
                "--ttl",
                "900",
            ],
            Parses(|cli| {
                matches!(&cli.command, Some(Command::Invites(InvitesCommand::Create(create))) if create.ttl == 900 && create.label == "phone")
                    && cli.command.as_ref().is_some_and(Command::mutates)
            }),
        ),
        (
            vec!["invites", "create", "--ttl", "59"],
            Fails(ClapKind::ValueValidation),
        ),
        (
            vec!["invites", "create", "--ttl", "901"],
            Fails(ClapKind::ValueValidation),
        ),
        (
            vec!["invites", "ls"],
            Parses(|cli| !cli.command.as_ref().is_some_and(Command::mutates)),
        ),
        (
            vec!["invites", "revoke", UUID],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Invites(InvitesCommand::Revoke(revoke))) if revoke.invite.to_string() == UUID),
            ),
        ),
        (
            vec!["invites", "revoke", "not-an-id"],
            Fails(ClapKind::ValueValidation),
        ),
        (
            vec!["sessions", "rename", UUID, "new title"],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Sessions(SessionsCommand::Rename(rename))) if rename.title == "new title"),
            ),
        ),
        (
            vec!["sessions", "archive", UUID],
            Parses(|cli| {
                matches!(
                    &cli.command,
                    Some(Command::Sessions(SessionsCommand::Archive(_)))
                )
            }),
        ),
        (
            vec!["sessions", "unarchive", UUID],
            Parses(|cli| {
                matches!(
                    &cli.command,
                    Some(Command::Sessions(SessionsCommand::Unarchive(_)))
                )
            }),
        ),
        (
            vec!["sessions", "archive"],
            Fails(ClapKind::MissingRequiredArgument),
        ),
        (
            vec!["sessions", "delete", UUID],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Sessions(SessionsCommand::Delete(delete))) if !delete.yes),
            ),
        ),
        (
            vec!["sessions", "delete", UUID, "--yes"],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Sessions(SessionsCommand::Delete(delete))) if delete.yes),
            ),
        ),
        (
            vec![
                "sessions",
                "search",
                "auth bug",
                "--archived",
                "--limit",
                "100",
            ],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Sessions(SessionsCommand::Search(search))) if search.query == "auth bug" && search.archived && search.limit == 100),
            ),
        ),
        (
            vec!["sessions", "search", "x", "--limit", "101"],
            Fails(ClapKind::ValueValidation),
        ),
        (
            vec!["sessions", "show", UUID],
            Parses(|cli| {
                matches!(
                    &cli.command,
                    Some(Command::Sessions(SessionsCommand::Show(_)))
                )
            }),
        ),
        (
            vec!["queue", UUID],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Queue(queue)) if queue.command.is_none() && queue.list.session.is_some() && !queue.list.follow),
            ),
        ),
        (
            vec!["queue", UUID, "--follow", "--finished", "5"],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Queue(queue)) if queue.list.follow && queue.list.finished == 5),
            ),
        ),
        (vec!["queue"], Fails(ClapKind::MissingRequiredArgument)),
        (
            vec!["queue", "ls", UUID],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Queue(queue)) if matches!(&queue.command, Some(QueueCommand::Ls(ls)) if ls.session.is_some())),
            ),
        ),
        (
            vec![
                "queue",
                "move",
                UUID,
                UUID,
                "--before",
                UUID,
                "--revision",
                "3",
            ],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Queue(queue)) if matches!(&queue.command, Some(QueueCommand::Move(moved)) if moved.before.is_some() && moved.revision == Some(3))),
            ),
        ),
        (
            vec!["queue", "move", UUID, UUID],
            Fails(ClapKind::MissingRequiredArgument),
        ),
        (
            vec!["queue", "move", UUID, UUID, "--head", "--tail"],
            Fails(ClapKind::ArgumentConflict),
        ),
        (
            vec!["queue", "edit", UUID, UUID, "new text"],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Queue(queue)) if matches!(&queue.command, Some(QueueCommand::Edit(edit)) if edit.text.as_deref() == Some("new text"))),
            ),
        ),
        (
            vec!["queue", "cancel", UUID, UUID],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Queue(queue)) if matches!(&queue.command, Some(QueueCommand::Cancel(cancel)) if cancel.revision.is_none())),
            ),
        ),
        (
            vec!["queue", "steer", UUID, UUID, "--off"],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Queue(queue)) if matches!(&queue.command, Some(QueueCommand::Steer(steer)) if steer.off)),
            ),
        ),
        (
            vec!["--rebase", "queue", "steer", UUID, UUID],
            Parses(|cli| cli.rebase),
        ),
        (
            vec!["regenerate", UUID],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Regenerate(regenerate)) if regenerate.turn.is_none() && !regenerate.wait),
            ),
        ),
        (
            vec![
                "regenerate",
                UUID,
                "--turn",
                UUID,
                "--mode",
                "plan",
                "--wait",
            ],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Regenerate(regenerate)) if regenerate.turn.is_some() && regenerate.wait && regenerate.overrides.mode == Some(ModeArg::Plan)),
            ),
        ),
        (
            vec![
                "edit-resend",
                UUID,
                UUID,
                "better question",
                "--profile",
                UUID,
            ],
            Parses(
                |cli| matches!(&cli.command, Some(Command::EditResend(edit)) if edit.text.as_deref() == Some("better question") && edit.overrides.profile.is_some()),
            ),
        ),
        (
            vec!["edit-resend", UUID],
            Fails(ClapKind::MissingRequiredArgument),
        ),
        (
            vec!["retry", UUID, UUID, "--mode", "ask"],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Retry(retry)) if retry.mode == Some(ModeArg::Ask)),
            ),
        ),
        (
            vec!["branch", "list", UUID],
            Parses(|cli| matches!(&cli.command, Some(Command::Branch(BranchCommand::List(_))))),
        ),
        (
            vec!["branch", "switch", UUID, UUID, "--exact"],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Branch(BranchCommand::Switch(switch))) if switch.exact),
            ),
        ),
        (
            vec!["branch", "switch", UUID],
            Fails(ClapKind::MissingRequiredArgument),
        ),
        (
            vec![
                "policy",
                "set",
                UUID,
                "--mode",
                "agent",
                "--approval-timeout",
                "600",
                "--allow",
                "run_command:run_process:argv=cargo test",
                "--remove-rule",
                UUID,
            ],
            Parses(
                |cli| matches!(&cli.command, Some(Command::Policy(PolicyCommand::Set(set))) if set.approval_timeout == Some(600) && set.allow.len() == 1 && set.remove_rule.len() == 1),
            ),
        ),
        (
            vec!["policy", "set", UUID, "--approval-timeout", "29"],
            Fails(ClapKind::ValueValidation),
        ),
        (
            vec!["policy", "set", UUID, "--profile", UUID, "--clear-profile"],
            Fails(ClapKind::ArgumentConflict),
        ),
        (
            vec![
                "policy",
                "set",
                UUID,
                "--approval-timeout",
                "60",
                "--no-approval-timeout",
            ],
            Fails(ClapKind::ArgumentConflict),
        ),
        (
            vec!["policy", "show", UUID],
            Parses(|cli| matches!(&cli.command, Some(Command::Policy(PolicyCommand::Show(_))))),
        ),
        (
            vec!["title", "generate", UUID],
            Parses(|cli| {
                matches!(
                    &cli.command,
                    Some(Command::Title(TitleCommand::Generate(_)))
                )
            }),
        ),
        (
            vec!["follow", "--session", UUID, "--stream"],
            Parses(|cli| matches!(&cli.command, Some(Command::Follow(follow)) if follow.stream)),
        ),
        (
            vec!["follow", "--session", UUID, "--stream", "--replay-only"],
            Fails(ClapKind::ArgumentConflict),
        ),
        (vec!["bogus"], Fails(ClapKind::InvalidSubcommand)),
        (vec!["--help"], Fails(ClapKind::DisplayHelp)),
        (vec!["--version"], Fails(ClapKind::DisplayVersion)),
    ]
}

#[test]
fn argument_table_parses_or_refuses_each_row() {
    for (args, expect) in table() {
        let argv = std::iter::once("hn-code").chain(args.iter().copied());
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
