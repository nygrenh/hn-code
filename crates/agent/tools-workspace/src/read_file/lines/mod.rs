//! Line ranges found by scanning a file in bounded chunks.
use crate::prelude::*;

use folder::{FileStamp, ReadWindow, WorkspaceHandle, WorkspacePath};

use crate::bounded::Stop;

/// Bytes read per scan step.
const CHUNK_BYTES: u64 = 64 * 1024;

/// The selected lines as raw bytes and where they sit in the file.
#[derive(Debug)]
pub(super) struct Selected {
    pub(super) bytes: Vec<u8>,
    pub(super) next_offset: Option<u64>,
    pub(super) first_line: usize,
    pub(super) last_line: usize,
    pub(super) total_lines: Option<usize>,
    pub(super) file_size: u64,
    /// Of the first chunk, so that a change during the scan counts as one after it.
    pub(super) stamp: FileStamp,
    /// The budget ended the range before its last requested line.
    pub(super) cut: bool,
}

/// How far a scan got.
enum Scan {
    Reading,
    RangeDone,
    Eof,
    Budget,
}

/// Scans from the file start for lines `start..=end` (`end` open when `None`).
///
/// At most `budget` bytes are read. Returns `None` when `stop` fired.
///
/// # Errors
///
/// [`ErrorKind::InvalidArguments`] when the range lies past the file's last
/// line; [`ErrorKind::TooLarge`] when the budget ends before the range starts
/// or before one line of it ends; [`ErrorKind::NotText`] for a NUL byte in
/// the selection.
pub(super) fn select(
    workspace: &dyn WorkspaceHandle,
    path: &WorkspacePath,
    (start, end): (usize, Option<usize>),
    budget: u64,
    stop: &Stop,
) -> Result<Option<Selected>, Error> {
    let mut bytes = Vec::new();
    let mut start_offset = None;
    let mut stamp = None;
    let (mut position, mut line, mut file_size) = (0_u64, 1_usize, 0_u64);
    let mut open_line = false;
    let mut next_offset = None;
    let mut state = Scan::Reading;
    while matches!(state, Scan::Reading) {
        if stop.reached() {
            return Ok(None);
        }
        if position >= budget && position < file_size {
            state = Scan::Budget;
            continue;
        }
        let window = ReadWindow::new(position, CHUNK_BYTES.min(budget.saturating_sub(position)));
        let read = workspace
            .read(path, window)
            .map_err(crate::args::from_folder)?;
        file_size = read.file_size();
        stamp.get_or_insert(*read.stamp());
        if read.bytes().is_empty() {
            state = Scan::Eof;
            continue;
        }
        for piece in read.bytes().split_inclusive(|byte| *byte == b'\n') {
            let ends = piece.last() == Some(&b'\n');
            if line >= start && end.is_none_or(|end| line <= end) {
                start_offset.get_or_insert(position);
                bytes.extend_from_slice(piece);
            }
            position += piece.len() as u64;
            open_line = !ends;
            if ends {
                if end == Some(line) {
                    next_offset = Some(position);
                    state = Scan::RangeDone;
                    break;
                }
                line += 1;
            }
        }
    }
    let total = matches!(state, Scan::Eof).then(|| if open_line { line } else { line - 1 });
    if total.is_some_and(|total| start > total) || (total == Some(0)) {
        let message = format!("range is outside the file's {} lines", total.unwrap_or(0));
        return Err(tools_workspace_err!(InvalidArguments, message));
    }
    let cut = matches!(state, Scan::Budget);
    let Some(start_offset) = start_offset else {
        let message = format!(
            "line {start} is not within the first {budget} bytes; read by bytes with offset and limit"
        );
        return Err(tools_workspace_err!(TooLarge, message));
    };
    if cut {
        // Keep whole lines only, so the next read resumes at a line start.
        let whole = bytes
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |at| at + 1);
        if whole == 0 {
            let message = format!(
                "line {start} is longer than the {budget}-byte read budget; read it by bytes with offset {start_offset} and limit"
            );
            return Err(tools_workspace_err!(TooLarge, message));
        }
        bytes.truncate(whole);
        next_offset = Some(start_offset + whole as u64);
    }
    super::window::reject_nul(&bytes, start_offset)?;
    let stamp = stamp.ok_or_else(|| tools_workspace_err!(Internal, "scan read nothing"))?;
    let count = bytes.iter().filter(|byte| **byte == b'\n').count()
        + usize::from(bytes.last().is_some_and(|byte| *byte != b'\n'));
    if matches!(state, Scan::RangeDone) && next_offset.is_some_and(|next| next >= file_size) {
        next_offset = None;
    }
    Ok(Some(Selected {
        first_line: start,
        last_line: start + count.saturating_sub(1),
        bytes,
        next_offset,
        total_lines: total,
        file_size,
        stamp,
        cut,
    }))
}
