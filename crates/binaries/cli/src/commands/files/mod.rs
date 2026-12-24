//! `hn-code sessions files`: the session's scratch folder, read only.
use crate::prelude::*;

use std::io::{IsTerminal, Write};

use client_present::re_exports::UtcOffset;
use client_present::{
    ScratchFolder, ScratchOpen, ScratchShown, ScratchStep, scratch_binary, scratch_empty,
    scratch_text, visible_text,
};
use client_state::re_exports::Timestamp;
use client_state::view::{Intent, Q, ScratchContents, ScratchKind};
use serde_json::json;

use super::{blob_chunk, connect};
use crate::args::SessionsFiles;
use crate::client::Client;
use crate::config::Settings;
use crate::output;

/// Lists a folder, or writes a file's contents to stdout.
///
/// A file goes out byte for byte unless stdout is a terminal, which gets its text with control
/// characters written out. All of a file comes from one version of it.
///
/// # Errors
///
/// [`ErrorKind::Rejected`] for a path that cannot be read, a file that keeps changing, and a
/// file that is not text when stdout is a terminal; connection and request failures.
pub(crate) async fn run(
    settings: &Settings,
    wanted: Option<&str>,
    args: SessionsFiles,
    json: bool,
) -> Result<Exit, Error> {
    let (mut client, master) = connect(settings, wanted).await?;
    let read = match blob_chunk(&client, master) {
        Ok(chunk) => {
            let path = args.path.trim_end_matches('/').to_owned();
            let session = Q::new(master, args.session);
            let mut open = ScratchOpen::new(session, path, ScratchKind::Folder, chunk, u64::MAX);
            read_all(&mut client, &mut open).await.map(|()| open)
        }
        Err(error) => Err(error),
    };
    client.shutdown().await;
    let open = read?;
    match open.shown() {
        Some(ScratchShown::Folder(folder)) => print_folder(open.path(), folder, json).await?,
        Some(ScratchShown::File(contents)) if json => {
            let file = output::scratch_file(open.path(), contents);
            output::line(&output::plain_json(&json!({ "file": file })))?;
        }
        Some(ScratchShown::File(contents)) => {
            let bytes = printed(contents, std::io::stdout().is_terminal())?;
            write_out(&bytes)?;
        }
        None => return Err(super::unexpected()),
    }
    Ok(Exit::Success)
}

/// Reads every page of a folder, or a whole file.
async fn read_all(client: &mut Client, open: &mut ScratchOpen) -> Result<(), Error> {
    let mut step = open.start();
    loop {
        step = match step {
            ScratchStep::Read(read) => match client.outcome(Intent::Read(read)).await? {
                Ok(reply) => open.answered(&reply),
                Err(failure) => open.failed(failure),
            },
            ScratchStep::Done => match open.shown() {
                Some(ScratchShown::Folder(folder)) if folder.has_more() => open.more(0),
                _ => return Ok(()),
            },
            ScratchStep::Failed(failure) => {
                return Err(Error::scratch(&failure, open.is_folder()));
            }
        };
    }
}

async fn print_folder(path: &str, folder: &ScratchFolder, json: bool) -> Result<(), Error> {
    let entries = folder.entries();
    if json {
        let rows: Vec<_> = entries
            .iter()
            .map(|entry| output::scratch_entry(path, entry))
            .collect();
        let listing = json!({ "folder": { "path": path, "entries": rows } });
        return output::line(&output::plain_json(&listing));
    }
    let offset = tokio::task::spawn_blocking(UtcOffset::current_local_offset).await;
    let offset = offset.ok().and_then(Result::ok).unwrap_or(UtcOffset::UTC);
    let now = Timestamp::now()
        .map_err(|error| cli_err!(Runtime, "the system clock cannot be read", error))?;
    let empty = client_present::Case::Lower.apply(scratch_empty(path));
    output::lines_or_note(&output::scratch_lines(entries, now, offset), &empty)
}

/// What stdout gets of a file: its bytes, or on a terminal its text without control characters.
pub(crate) fn printed(contents: &ScratchContents, terminal: bool) -> Result<Vec<u8>, Error> {
    if !terminal {
        return Ok(contents.data().to_vec());
    }
    let Some(text) = scratch_text(contents) else {
        let binary = scratch_binary(contents.total_size());
        return Err(cli_err!(
            Rejected,
            format!("{binary} Redirect the output to save it.")
        ));
    };
    let mut text = visible_text(&text.replace("\r\n", "\n")).into_owned();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    Ok(text.into_bytes())
}

/// Writes `bytes` to stdout. A closed pipe is not an error: the reader left.
fn write_out(bytes: &[u8]) -> Result<(), Error> {
    let mut out = std::io::stdout().lock();
    match out.write_all(bytes).and_then(|()| out.flush()) {
        Err(error) if error.kind() != std::io::ErrorKind::BrokenPipe => {
            Err(cli_err!(Runtime, "stdout cannot be written", error))
        }
        _ => Ok(()),
    }
}
