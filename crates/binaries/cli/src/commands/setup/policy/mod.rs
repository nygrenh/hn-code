//! Queue a reviewed policy change without changing existing allow-rules.
use crate::prelude::*;

use client_runtime::re_exports::MasterId;
use client_state::re_exports::SessionId;
use client_state::view::{
    ApprovalTimeoutChange, IncludeArchived, Intent, IntentReply, Mutation, ProfileChange, Q,
    ReadRequest,
};

use super::{
    choices,
    prompt::{InputVisibility::Visible, Session},
};
use crate::{client::Client, output};

pub(super) async fn run(
    client: &mut Client,
    master: MasterId,
    prompts: &mut Session,
    wanted: Option<SessionId>,
) -> Result<Exit, Error> {
    let session = match wanted {
        Some(session) => Q::new(master, session),
        None => {
            let IntentReply::Sessions { rows, next, .. } = client
                .request(Intent::Read(ReadRequest::ListSessions {
                    master,
                    project: None,
                    include_archived: IncludeArchived::No,
                    after: None,
                    limit: 200,
                }))
                .await?
            else {
                return Err(super::super::unexpected());
            };
            if next.is_some() {
                output::line(
                    "Showing the 200 most recently active sessions. Use `tau policy setup SESSION` for an older session.",
                )?;
            }
            let labels = rows
                .iter()
                .map(|row| format!("{} ({})", row.title, row.id.id()))
                .collect::<Vec<_>>();
            choices::item(&rows, choices::choose(prompts, "session", &labels).await?)?.id
        }
    };
    let IntentReply::SessionDetail(detail) = client
        .request(Intent::Read(ReadRequest::GetSession(session)))
        .await?
    else {
        return Err(super::super::unexpected());
    };
    let IntentReply::Profiles { profiles, .. } = client
        .request(Intent::Read(ReadRequest::ListProfiles(master)))
        .await?
    else {
        return Err(super::super::unexpected());
    };
    let current_model = detail.default_profile.map_or_else(
        || "none".to_owned(),
        |id| {
            profiles.iter().find(|row| *row.id.id() == id).map_or_else(
                || format!("unavailable profile ({id})"),
                |row| format!("{} ({})", row.name, row.model),
            )
        },
    );
    output::line(&format!(
        "Session: {}\nCurrent mode: {}\nCurrent model: {current_model}\nExisting allow-rules: {} (preserved)",
        detail.row.title,
        detail.mode,
        detail.allow_rules.len()
    ))?;
    let change_model = choices::choose(
        prompts,
        "model setting",
        &[
            format!("Keep current: {current_model}"),
            "Choose a model profile".to_owned(),
        ],
    )
    .await?;
    let (profile, model) = if change_model == 0 {
        (
            ProfileChange::Keep,
            format!("keep current ({current_model})"),
        )
    } else {
        let (id, name) = choices::model(client, master, prompts).await?;
        (ProfileChange::Set(id), name)
    };
    let change_mode = choices::choose(
        prompts,
        "mode setting",
        &[
            format!("Keep current: {}", detail.mode),
            "Choose a mode".to_owned(),
        ],
    )
    .await?;
    let mode = if change_mode == 0 {
        None
    } else {
        Some(choices::mode(client, master, prompts).await?)
    };
    let answer = prompts
        .read(
            "Approval timeout: Enter keeps current, seconds [30-86400], or unlimited: ",
            Visible,
        )
        .await?;
    let timeout = match answer.trim() {
        "" => ApprovalTimeoutChange::Keep,
        "unlimited" => ApprovalTimeoutChange::Unlimited,
        _ => ApprovalTimeoutChange::Seconds(choices::seconds(&answer, 30, 86_400)?),
    };
    if profile == ProfileChange::Keep && mode.is_none() && timeout == ApprovalTimeoutChange::Keep {
        output::line("No settings changed; nothing was queued.")?;
        return Ok(Exit::Success);
    }
    let mode_text = mode.map_or_else(|| "keep current".to_owned(), |mode| mode.to_string());
    output::line(&format!(
        "Session: {}\nModel: {model}\nMode: {mode_text}\nApproval timeout: {}\nChange is queued in the turn lane; later sends see it after it applies.",
        detail.row.title,
        if answer.trim().is_empty() {
            "keep current"
        } else {
            answer.trim()
        }
    ))?;
    if !choices::confirm(prompts, "Queue settings change? [y/N]: ").await? {
        output::line("Settings change was not queued.")?;
        return Ok(Exit::Success);
    }
    let reply = client
        .request(Intent::Mutate(Mutation::SetPolicy {
            session,
            mode,
            default_profile: profile,
            add_rules: Vec::new(),
            remove_rules: Vec::new(),
            approval_timeout: timeout,
        }))
        .await?;
    super::super::history::print_enqueued(reply, false, None)
}
