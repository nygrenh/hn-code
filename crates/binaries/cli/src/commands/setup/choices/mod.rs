//! Shared numbered choices; labels are displayed without requiring copied identifiers.
use crate::prelude::*;

use client_runtime::re_exports::MasterId;
use client_state::re_exports::ProfileId;
use client_state::view::{Intent, IntentReply, Mode, ReadRequest};

use super::prompt::{InputVisibility::Visible, Session};
use crate::{client::Client, config::Settings, output};

pub(super) async fn choose(
    prompts: &mut Session,
    label: &str,
    rows: &[String],
) -> Result<usize, Error> {
    if rows.is_empty() {
        return Err(cli_err!(Usage, format!("no {label} available")));
    }
    for (index, row) in rows.iter().enumerate() {
        output::line(&format!("{}. {row}", index + 1))?;
    }
    let answer = prompts
        .read(&format!("Choose {label} [1-{}]: ", rows.len()), Visible)
        .await?;
    choice_index(&answer, rows.len())
}

pub(super) fn choice_index(answer: &str, count: usize) -> Result<usize, Error> {
    answer
        .trim()
        .parse::<usize>()
        .ok()
        .and_then(|number| number.checked_sub(1))
        .filter(|index| *index < count)
        .ok_or_else(|| cli_err!(Usage, "choose a listed number"))
}

pub(super) fn item<T>(rows: &[T], index: usize) -> Result<&T, Error> {
    rows.get(index)
        .ok_or_else(|| cli_err!(Usage, "choose a listed number"))
}

pub(super) fn seconds(answer: &str, min: u32, max: u32) -> Result<u32, Error> {
    answer
        .trim()
        .parse::<u32>()
        .ok()
        .filter(|value| (min..=max).contains(value))
        .ok_or_else(|| cli_err!(Usage, format!("seconds must be between {min} and {max}")))
}

pub(super) async fn confirm(prompts: &mut Session, question: &str) -> Result<bool, Error> {
    Ok(prompts
        .read(question, Visible)
        .await?
        .trim()
        .eq_ignore_ascii_case("y"))
}

pub(super) async fn master(settings: &Settings, prompts: &mut Session) -> Result<Settings, Error> {
    if settings.master().is_some() {
        return Ok(settings.clone());
    }
    let records = super::super::masters::registry(settings).await?;
    let rows = records
        .iter()
        .map(|record| format!("{} ({})", record.label, record.master_id()))
        .collect::<Vec<_>>();
    let index = choose(prompts, "master", &rows).await?;
    Ok(settings
        .clone()
        .with_master(Some(item(&records, index)?.master_id().to_string())))
}

pub(super) async fn model(
    client: &mut Client,
    master: MasterId,
    prompts: &mut Session,
) -> Result<(ProfileId, String), Error> {
    let IntentReply::Profiles { profiles: rows, .. } = client
        .request(Intent::Read(ReadRequest::ListProfiles(master)))
        .await?
    else {
        return Err(super::super::unexpected());
    };
    let labels = rows
        .iter()
        .map(|row| format!("{} ({})", row.name, row.model))
        .collect::<Vec<_>>();
    let index = choose(
        prompts,
        "model profile (add one with `tau profiles setup` if needed)",
        &labels,
    )
    .await?;
    Ok((*item(&rows, index)?.id.id(), item(&labels, index)?.clone()))
}

pub(super) async fn mode(
    client: &mut Client,
    master: MasterId,
    prompts: &mut Session,
) -> Result<Mode, Error> {
    let IntentReply::MasterInfo(info) = client
        .request(Intent::Read(ReadRequest::GetMasterInfo(master)))
        .await?
    else {
        return Err(super::super::unexpected());
    };
    let modes = info
        .modes
        .into_iter()
        .filter(|mode| matches!(mode, Mode::Ask | Mode::Plan | Mode::Agent))
        .collect::<Vec<_>>();
    let labels = modes
        .iter()
        .map(|mode| match mode {
            Mode::Ask => "Ask: answer questions using read-only tools".to_owned(),
            Mode::Plan => "Plan: develop a plan using read-only tools".to_owned(),
            _ => "Agent: edit files and run commands, subject to approvals and allow-rules"
                .to_owned(),
        })
        .collect::<Vec<_>>();
    let index = choose(prompts, "mode", &labels).await?;
    Ok(*item(&modes, index)?)
}

#[cfg(test)]
mod tests {
    use super::{choice_index, seconds};

    #[test]
    fn rejects_invalid_choices_and_bounds() {
        for answer in ["", "0", "-1", "3", "name", "184467440737095516160"] {
            choice_index(answer, 2).unwrap_err();
        }
        assert_eq!(choice_index(" 2 ", 2).unwrap(), 1);
        choice_index("1", 0).unwrap_err();
        for answer in ["59", "901", "-1", "", "unlimited"] {
            seconds(answer, 60, 900).unwrap_err();
        }
        assert_eq!(seconds("60", 60, 900).unwrap(), 60);
        assert_eq!(seconds("900", 60, 900).unwrap(), 900);
    }
}
