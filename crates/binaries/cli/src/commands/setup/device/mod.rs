//! Create a reviewed connection URL without storing or logging its code.
use crate::prelude::*;

use super::{
    choices,
    prompt::{InputVisibility::Visible, Session},
};
use crate::{client::Client, output};
use client_runtime::re_exports::MasterId;
use client_state::view::{Intent, IntentReply, Mutation};

pub(super) async fn invite(
    client: &mut Client,
    master: MasterId,
    prompts: &mut Session,
) -> Result<Exit, Error> {
    let label = prompts
        .read("Invite label (e.g. laptop): ", Visible)
        .await?;
    let ttl = prompts
        .read(
            "Invite lifetime in seconds [60-900, Enter for 600]: ",
            Visible,
        )
        .await?;
    let ttl_s = if ttl.trim().is_empty() {
        600
    } else {
        choices::seconds(&ttl, 60, 900)?
    };
    output::line(&format!(
        "Create one single-use connection URL\nMaster: {master}\nLabel: {}\nExpires in: {ttl_s} seconds",
        label.trim()
    ))?;
    if !choices::confirm(prompts, "Create connection URL? [y/N]: ").await? {
        output::line("Connection URL was not created.")?;
        return Ok(Exit::Success);
    }
    let IntentReply::InviteCreated(created) = client
        .request(Intent::Mutate(Mutation::CreateInvite {
            master,
            label: label.trim().to_owned(),
            ttl_s,
        }))
        .await?
    else {
        return Err(super::super::unexpected());
    };
    output::line(
        "On the other device run `tau setup`, choose connect to an existing master, then paste this URL into the hidden Invite URI prompt. Keep it private; it authorizes one new device and expires automatically.",
    )?;
    output::line(created.link.reveal())?;
    Ok(Exit::Success)
}
