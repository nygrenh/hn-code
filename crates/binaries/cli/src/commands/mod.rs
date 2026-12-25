//! Dispatch: one function per subcommand, all on the same client runtime.
use crate::prelude::*;

use std::io::IsTerminal;

use client_runtime::AttentionFeed;
use client_runtime::re_exports::MasterId;
use client_state::re_exports::SessionId;
use client_state::view::{
    BlobRefView, BlobText, BlobTextStep, ConflictPolicy, IncludeArchived, Intent, IntentReply,
    Mutation, Q, ReadRequest,
};
use observe_base::tracing::debug;

use crate::args::{
    BranchCommand, Cli, Command, DefaultsCommand, DevicesCommand, InvitesCommand, MastersCommand,
    ModelsCommand, PolicyCommand, ProfilesCommand, ProjectsCommand, ServersCommand,
    SessionsCommand, TitleCommand,
};
use crate::client::Client;
use crate::config::Settings;

pub(crate) mod approvals;
mod catalog;
pub(crate) mod choices;
mod defaults;
pub(crate) mod devices;
mod environment;
pub(crate) mod files;
mod history;
pub(crate) mod listing;
mod master;
mod masters;
mod models;
pub(crate) mod plans;
pub(crate) mod profiles;
pub(crate) mod projects;
pub(crate) mod queue;
mod scripts;
mod servers;
mod sessions;
mod setup;
mod summaries;
pub(crate) mod turns;
pub(crate) mod workspace;

/// Runs the command `cli` names. Ctrl-C ends a subcommand with
/// [`ErrorKind::Interrupted`]; the inline UI handles it as a key instead.
///
/// # Errors
///
/// Whatever the command fails with; [`Exit::of`] maps it to the exit code.
pub(crate) async fn run(cli: Cli) -> Result<Exit, Error> {
    let conflict = if cli.rebase {
        ConflictPolicy::Rebase
    } else {
        ConflictPolicy::Discard
    };
    if cli.idempotency_key.is_some() && !cli.command.as_ref().is_some_and(Command::mutates) {
        return Err(cli_err!(
            Usage,
            "--idempotency-key applies only to a command that sends one change"
        ));
    }
    let settings = Settings::resolve(cli.config_dir.clone(), cli.timeout)?
        .with_conflict(conflict)
        .with_idempotency_key(cli.idempotency_key)
        .with_json(cli.json)
        .with_master(cli.master.clone());
    debug!(?cli, config = %settings.dir().display(), "running");
    if let Some(Command::Setup(args)) = &cli.command {
        return setup::run(&settings, args.clone()).await;
    }
    if matches!(cli.command, Some(Command::Profiles(ProfilesCommand::Setup))) {
        return setup::profile(&settings).await;
    }
    let wizard = match &cli.command {
        Some(Command::Projects(ProjectsCommand::Setup)) => Some(setup::Wizard::Project),
        Some(Command::Sessions(SessionsCommand::Setup)) => Some(setup::Wizard::Session),
        Some(Command::Invites(InvitesCommand::Setup)) => Some(setup::Wizard::Invite),
        Some(Command::Policy(PolicyCommand::Setup { session })) => {
            Some(setup::Wizard::Policy(*session))
        }
        _ => None,
    };
    if let Some(wizard) = wizard {
        return setup::wizard(&settings, wizard).await;
    }
    if cli.command.is_none()
        && !cli.json
        && setup::interactive()
        && masters::registry(&settings).await?.is_empty()
    {
        setup::first_run(
            &settings,
            std::env::var_os("HN_CODE_DATA_DIR").map(Into::into),
        )
        .await?;
    } else if cli.command.is_none()
        && !cli.json
        && cli.session.is_none()
        && setup::interactive()
        && setup::missing(
            &settings,
            std::env::var_os("HN_CODE_DATA_DIR").map(Into::into),
        )
        .await
    {
        // A registered master that cannot chat yet: finish what is missing first.
        setup::first_run(
            &settings,
            std::env::var_os("HN_CODE_DATA_DIR").map(Into::into),
        )
        .await?;
    }
    if cli.command.is_none() && !cli.json && !cli.plain && !std::io::stdin().is_terminal() {
        // The chat needs a keyboard; without one it would only wait forever.
        return Err(cli_err!(
            Usage,
            "hn-code needs a terminal to chat; run it in one, or pass --plain to follow a session, or use `hn-code send` and `hn-code follow` in scripts. First time here? Run `hn-code setup`"
        ));
    }
    if cli.command.is_none() && !cli.json && interactive(cli.plain) {
        let settings = settings
            .with_attention(AttentionFeed::Follow)
            .with_conflict(ConflictPolicy::Ask);
        return crate::tui::run(&settings, &cli).await;
    }
    tokio::select! {
        result = dispatch(&settings, cli) => result,
        () = interrupted() => Err(cli_err!(Interrupted, "interrupted")),
    }
}

async fn dispatch(settings: &Settings, cli: Cli) -> Result<Exit, Error> {
    let json = cli.json;
    let wanted = cli.master.as_deref();
    match cli.command {
        Some(
            Command::Setup(_)
            | Command::Profiles(ProfilesCommand::Setup)
            | Command::Projects(ProjectsCommand::Setup)
            | Command::Sessions(SessionsCommand::Setup)
            | Command::Invites(InvitesCommand::Setup)
            | Command::Policy(PolicyCommand::Setup { .. }),
        ) => Err(cli_err!(Usage, "setup requires an interactive terminal")),
        None => turns::follow_default(settings, wanted, cli.session, json).await,
        Some(Command::Master(command)) => master::run(settings, command, json).await,
        Some(Command::Masters(MastersCommand::Add(args))) => {
            masters::add(settings, args, json).await
        }
        Some(Command::Masters(MastersCommand::Ls)) => masters::list(settings, json).await,
        Some(Command::Masters(MastersCommand::Set(args))) => {
            masters::set(settings, args, json).await
        }
        Some(Command::Masters(MastersCommand::Rm(args))) => {
            masters::remove(settings, args, json).await
        }
        Some(Command::Devices(DevicesCommand::Ls)) => {
            devices::list_devices(settings, wanted, json).await
        }
        Some(Command::Devices(DevicesCommand::Rename(args))) => {
            devices::rename_device(settings, wanted, args, json).await
        }
        Some(Command::Devices(DevicesCommand::Revoke(args))) => {
            devices::revoke_device(settings, wanted, args, json).await
        }
        Some(Command::Invites(InvitesCommand::Create(args))) => {
            devices::create_invite(settings, wanted, args, json).await
        }
        Some(Command::Invites(InvitesCommand::Ls)) => {
            devices::list_invites(settings, wanted, json).await
        }
        Some(Command::Invites(InvitesCommand::Revoke(args))) => {
            devices::revoke_invite(settings, wanted, args, json).await
        }
        Some(Command::Sessions(SessionsCommand::Show(args))) => {
            sessions::show(settings, wanted, args.session, json).await
        }
        Some(Command::Sessions(SessionsCommand::Context(args))) => {
            sessions::context(settings, wanted, args.session, json).await
        }
        Some(Command::Sessions(SessionsCommand::Files(args))) => {
            files::run(settings, wanted, args, json).await
        }
        Some(Command::Sessions(SessionsCommand::Summarise(args))) => {
            summaries::summarise(settings, wanted, args, json).await
        }
        Some(Command::Sessions(SessionsCommand::Summary(args))) => {
            summaries::show(settings, wanted, args.session, json).await
        }
        Some(Command::Sessions(SessionsCommand::SummaryChoice(command))) => {
            choices::run(settings, wanted, command, json).await
        }
        Some(Command::Sessions(SessionsCommand::UndoSummary(args))) => {
            let change = summaries::Change::Undo;
            summaries::change(settings, wanted, (args.session, change), json).await
        }
        Some(Command::Sessions(SessionsCommand::RedoSummary(args))) => {
            let change = summaries::Change::Redo;
            summaries::change(settings, wanted, (args.session, change), json).await
        }
        Some(Command::Plans(command)) => plans::run(settings, wanted, command, json).await,
        Some(Command::Sessions(SessionsCommand::Rename(args))) => {
            sessions::rename(settings, wanted, args, json).await
        }
        Some(Command::Sessions(SessionsCommand::Archive(args))) => {
            let change = sessions::Lifecycle::Archive;
            sessions::lifecycle(settings, wanted, args.session, change, json).await
        }
        Some(Command::Sessions(SessionsCommand::Unarchive(args))) => {
            let change = sessions::Lifecycle::Unarchive;
            sessions::lifecycle(settings, wanted, args.session, change, json).await
        }
        Some(Command::Sessions(SessionsCommand::Delete(args))) => {
            sessions::delete(settings, wanted, args, json).await
        }
        Some(Command::Sessions(SessionsCommand::Search(args))) => {
            sessions::search(settings, wanted, args, json).await
        }
        Some(Command::Queue(args)) => queue::run(settings, wanted, args, json).await,
        Some(Command::Regenerate(args)) => history::regenerate(settings, wanted, args, json).await,
        Some(Command::EditResend(args)) => history::edit_resend(settings, wanted, args, json).await,
        Some(Command::Retry(args)) => history::retry(settings, wanted, args, json).await,
        Some(Command::Branch(BranchCommand::List(args))) => {
            history::branch_list(settings, wanted, args, json).await
        }
        Some(Command::Branch(BranchCommand::Switch(args))) => {
            history::branch_switch(settings, wanted, args, json).await
        }
        Some(Command::Policy(PolicyCommand::Show(args))) => {
            sessions::show(settings, wanted, args.session, json).await
        }
        Some(Command::Policy(PolicyCommand::Set(args))) => {
            history::policy_set(settings, wanted, args, json).await
        }
        Some(Command::Title(TitleCommand::Generate(args))) => {
            history::generate_title(settings, wanted, args.session, json).await
        }
        Some(Command::Sessions(SessionsCommand::Ls(args))) => {
            listing::list_sessions(settings, wanted, args, json).await
        }
        Some(Command::Sessions(SessionsCommand::New(args))) => {
            catalog::new_session(settings, wanted, args, json).await
        }
        Some(Command::Projects(ProjectsCommand::Add(args))) => {
            projects::add(settings, wanted, args, json).await
        }
        Some(Command::Projects(ProjectsCommand::Ls(args))) => {
            projects::list(settings, wanted, args, json).await
        }
        Some(Command::Projects(ProjectsCommand::Rename(args))) => {
            projects::rename(settings, wanted, args, json).await
        }
        Some(Command::Projects(ProjectsCommand::Archive(args))) => {
            projects::archive(settings, wanted, args, json).await
        }
        Some(Command::Projects(ProjectsCommand::Unarchive(args))) => {
            projects::unarchive(settings, wanted, args, json).await
        }
        Some(Command::Projects(ProjectsCommand::Env(command))) => {
            environment::run(settings, wanted, command, json).await
        }
        Some(Command::Profiles(ProfilesCommand::Add(args))) => {
            profiles::add_profile(settings, wanted, args, json).await
        }
        Some(Command::Profiles(ProfilesCommand::Update(args))) => {
            profiles::update_profile(settings, wanted, args, json).await
        }
        Some(Command::Profiles(ProfilesCommand::Ls)) => {
            profiles::list_profiles(settings, wanted, json).await
        }
        Some(Command::Profiles(ProfilesCommand::Check(args))) => {
            profiles::check_profile(settings, wanted, args, json).await
        }
        Some(Command::Defaults(DefaultsCommand::Show)) => {
            defaults::show(settings, wanted, json).await
        }
        Some(Command::Defaults(DefaultsCommand::Set(args))) => {
            defaults::set(settings, wanted, args, json).await
        }
        Some(Command::Servers(ServersCommand::Ls)) => servers::list(settings, wanted, json).await,
        Some(Command::Servers(ServersCommand::Set(args))) => {
            servers::set(settings, wanted, args, json).await
        }
        Some(Command::Models(ModelsCommand::Ls(args))) => {
            models::list(settings, wanted, args, json).await
        }
        Some(Command::Send(args)) => turns::send(settings, wanted, args, json).await,
        Some(Command::Stop(args)) => turns::stop(settings, wanted, args, json).await,
        Some(Command::Follow(args)) => turns::follow(settings, wanted, args, json).await,
        Some(Command::Approvals(args)) => approvals::list(settings, wanted, args, json).await,
        Some(Command::Scripts(args)) => scripts::scripts(settings, wanted, args, json).await,
        Some(Command::Calls(args)) => scripts::calls(settings, wanted, args, json).await,
        Some(Command::Approve(args)) => approvals::approve(settings, wanted, args, json).await,
        Some(Command::Deny(args)) => approvals::deny(settings, wanted, args, json).await,
        Some(Command::Exec(args)) => workspace::exec(settings, wanted, args, json).await,
    }
}

/// Whether the inline UI can run: both ends are a capable terminal.
fn interactive(plain: bool) -> bool {
    !plain
        && std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
        && std::env::var("TERM").map_or(true, |term| term != "dumb")
}

/// The largest range `master` serves in one read of stored content.
fn blob_chunk(client: &Client, master: MasterId) -> Result<u32, Error> {
    client
        .handle()
        .snapshot()
        .connection(master)
        .and_then(|connection| connection.max_blob_chunk)
        .ok_or_else(|| cli_err!(Runtime, "the master does not serve stored content"))
}

/// Reads stored text whole and checks it against its digest; `failed` says what a bad read means.
async fn stored_text(
    client: &mut Client,
    session: Q<SessionId>,
    blob: &BlobRefView,
    failed: &'static str,
) -> Result<String, Error> {
    let invalid = |error| cli_err!(Runtime, failed, error);
    let chunk = blob_chunk(client, session.master())?;
    let mut reader = BlobText::new(session, blob.clone(), chunk).map_err(invalid)?;
    let mut step = reader.start().map_err(invalid)?;
    loop {
        let read = match step {
            BlobTextStep::Done(text) => return Ok(text),
            BlobTextStep::Read(read) => read,
        };
        let IntentReply::BlobChunk(range) = client.request(Intent::Read(read)).await? else {
            return Err(unexpected());
        };
        step = reader.push(range).map_err(invalid)?;
    }
}

/// Resolves when the user presses Ctrl-C; never when the signal cannot be watched.
async fn interrupted() {
    if tokio::signal::ctrl_c().await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// Starts the runtime and waits until the chosen master is ready.
///
/// # Errors
///
/// As [`Client::start`], [`Client::select_master`] and [`Client::ready`];
/// the runtime is shut down on error.
pub(crate) async fn connect(
    settings: &Settings,
    wanted: Option<&str>,
) -> Result<(Client, MasterId), Error> {
    let mut client = Client::start(settings).await?;
    let master = match client.select_master(wanted) {
        Ok(master) => master,
        Err(error) => {
            client.shutdown().await;
            return Err(error);
        }
    };
    if let Err(error) = client.ready(master).await {
        client.shutdown().await;
        return Err(error);
    }
    Ok((client, master))
}

/// The session to open: `wanted`, else the most recently active one, else a
/// new session when the master has exactly one project.
///
/// # Errors
///
/// [`ErrorKind::Usage`] when there is nothing to open; request failures.
pub(crate) async fn resolve_session(
    client: &mut Client,
    master: MasterId,
    wanted: Option<SessionId>,
) -> Result<Q<SessionId>, Error> {
    if let Some(session) = wanted {
        return Ok(Q::new(master, session));
    }
    let read = ReadRequest::ListSessions {
        master,
        project: None,
        include_archived: IncludeArchived::No,
        after: None,
        limit: 1,
    };
    if let IntentReply::Sessions { rows, .. } = client.request(Intent::Read(read)).await?
        && let Some(row) = rows.first()
    {
        return Ok(row.id);
    }
    let project = catalog::only_project(client, master).await?;
    let create = Mutation::CreateSession {
        project: Q::new(master, project),
        title: None,
        policy: None,
    };
    match client.request(Intent::Mutate(create)).await? {
        IntentReply::Session(row, _) => Ok(row.id),
        IntentReply::Done
        | IntentReply::Project(..)
        | IntentReply::Profile(..)
        | IntentReply::Enqueued(..)
        | IntentReply::StopAccepted(..)
        | IntentReply::Projects(..)
        | IntentReply::Sessions { .. }
        | IntentReply::SessionDetail(..)
        | IntentReply::Profiles { .. }
        | IntentReply::SessionDefaults(..)
        | IntentReply::ModelServer(..)
        | IntentReply::ProjectEnvironment(..)
        | IntentReply::EnvironmentSource(..)
        | IntentReply::MasterInfo(..)
        | IntentReply::Models(..)
        | IntentReply::LocalModels(..)
        | IntentReply::ProbedLocalModels(..)
        | IntentReply::BlobChunk(..)
        | IntentReply::ScratchPage(..)
        | IntentReply::ScratchChunk(..)
        | IntentReply::Children(..)
        | IntentReply::Scripts(..)
        | IntentReply::ToolArgs(..)
        | IntentReply::ApprovalResponded(..)
        | IntentReply::PlanResponded(..)
        | IntentReply::ChoiceResponded(..)
        | IntentReply::SummaryChoice(_)
        | IntentReply::QueueItemEdited(..)
        | IntentReply::SessionDeleted(..)
        | IntentReply::Queue { .. }
        | IntentReply::Approvals { .. }
        | IntentReply::Devices(..)
        | IntentReply::Device(..)
        | IntentReply::Invites(..)
        | IntentReply::InviteCreated(..)
        | IntentReply::InviteRevoked(..)
        | IntentReply::WorkItem(..) => Err(unexpected()),
    }
}

/// A reply of another kind than the request's own.
pub(crate) fn unexpected() -> Error {
    cli_err!(Runtime, "the master sent an unexpected reply")
}
