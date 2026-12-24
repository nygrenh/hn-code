//! `os.walk`, `os.scandir` and `Path.glob` over one listed tree.
use crate::prelude::*;

use std::{
    collections::HashMap,
    io::{Read, Write},
    time::Duration,
};

use frame_protocol::{
    FileFailure, FileFailureKind, FileKind, FileRequest, FileTree, FileValue, Links, TreeEntry,
};
use monty_types::{
    ExcType, MontyException, MontyObject, ScanArgs,
    scan::{
        EntryInfo, Listing, ScanEntry, ScanReply, ScanSource, collect_scan, normalize_relative,
        scan_reply,
    },
};

use super::{Failed, ask, named, raised};
use crate::wire::Wire;

/// Memory the matching of one pattern may take beside the tree.
const MAX_MATCHING_BYTES: usize = 64 * 1024 * 1024;
/// Entries examined between two looks at the clock.
const CLOCK_INTERVAL: usize = 1024;

const ROOT: EntryInfo = EntryInfo {
    is_dir: true,
    is_file: false,
    is_symlink: false,
};

pub(super) fn answer<R: Read, W: Write>(
    wire: &mut Wire<R, W>,
    range: SourceRange,
    args: ScanArgs,
    is_late: &dyn Fn(Duration) -> bool,
) -> Result<Result<MontyObject, Failed>, Error> {
    let path = match named(args.path.clone()) {
        Ok(path) => path,
        Err(error) => return Ok(Err(error.into())),
    };
    // A pattern without wildcards names one entry, which need not be a folder.
    if args.max_depth == Some(0) {
        return entry(wire, range, path);
    }
    let links = if args.follow_symlinks || args.recurse_symlinks {
        Links::Follow
    } else {
        Links::Keep
    };
    let request = FileRequest::Scan {
        path,
        max_depth: args.max_depth,
        links,
    };
    let tree = match ask(wire, range, request)? {
        Ok(FileValue::Tree(tree)) => tree,
        Ok(_) => return Err(mismatch()),
        Err(failure) => return Ok(Err(listing_failure(&args, failure).into())),
    };
    if args.pattern.is_none() {
        let entries = entries(&tree);
        return Ok(Ok(scan_reply(entries)));
    }
    let waited = wire.waited();
    let mut source = Source {
        folders: tree.folders().collect(),
        visited: 0,
        charged: 0,
        is_late: &|| is_late(waited),
    };
    Ok(collect_scan(&args, &mut source).map(|reply| {
        reply
            .unwrap_or_else(|| ScanReply::Matches(Vec::new()))
            .into_object()
    }))
}

/// Describes the one entry at `path`, links included.
fn entry<R: Read, W: Write>(
    wire: &mut Wire<R, W>,
    range: SourceRange,
    path: frame_protocol::FilePath,
) -> Result<Result<MontyObject, Failed>, Error> {
    let mut is_symlink = false;
    let mut links = Links::Keep;
    loop {
        let request = FileRequest::Stat {
            path: path.clone(),
            links,
        };
        let kind = match ask(wire, range, request)? {
            Ok(FileValue::Stat(stat)) => stat.kind,
            Ok(_) => return Err(mismatch()),
            // The link is there although what it names is not.
            Err(failure) if is_symlink && failure.kind == FileFailureKind::NotFound => {
                FileKind::Symlink
            }
            Err(failure) => return Ok(Err(raised(failure).into())),
        };
        if kind == FileKind::Symlink && !is_symlink {
            is_symlink = true;
            links = Links::Follow;
            continue;
        }
        let info = EntryInfo {
            is_symlink,
            ..info_of(kind)
        };
        let path = String::new();
        return Ok(Ok(scan_reply([ScanEntry { path, info }])));
    }
}

fn mismatch() -> Error {
    host_err!(Protocol, "a file answer does not match its request")
}

/// The exception for a failed listing.
///
/// `os.walk` and `Path.glob` drop every `OSError`, so one that does not mean "nothing there"
/// is raised as another type; otherwise a refused listing would look like an empty folder.
fn listing_failure(args: &ScanArgs, failure: FileFailure) -> MontyException {
    let is_scandir = args.pattern.is_none() && args.max_depth == Some(1);
    if is_scandir || super::is_absent(failure.kind) {
        raised(failure)
    } else {
        MontyException::new(ExcType::RuntimeError, Some(failure.text))
    }
}

const fn info_of(kind: FileKind) -> EntryInfo {
    EntryInfo {
        is_dir: matches!(kind, FileKind::Folder),
        is_file: matches!(kind, FileKind::File),
        is_symlink: matches!(kind, FileKind::Symlink),
    }
}

fn info(entry: &TreeEntry) -> EntryInfo {
    let info = info_of(entry.kind);
    EntryInfo {
        is_symlink: info.is_symlink || entry.is_link,
        ..info
    }
}

/// Every entry with its path, the listed folder itself first.
fn entries(tree: &FileTree) -> impl Iterator<Item = ScanEntry> {
    let root = ScanEntry {
        path: String::new(),
        info: ROOT,
    };
    let below = tree.folders().flat_map(|(folder, entries)| {
        entries.iter().map(move |entry| ScanEntry {
            path: if folder.is_empty() {
                entry.name.clone()
            } else {
                format!("{folder}/{}", entry.name)
            },
            info: info(entry),
        })
    });
    std::iter::once(root).chain(below)
}

/// The listed tree as the pattern matcher reads it.
struct Source<'a> {
    folders: HashMap<&'a str, &'a [TreeEntry]>,
    visited: usize,
    charged: usize,
    is_late: &'a dyn Fn() -> bool,
}

impl ScanSource for Source<'_> {
    type Error = Failed;

    fn list(&mut self, dir: &str) -> Result<Option<Listing>, Failed> {
        let listed = normalize_relative(dir).and_then(|dir| self.folders.get(dir.as_ref()));
        Ok(listed.map(|entries| {
            entries
                .iter()
                .map(|entry| (entry.name.clone(), info(entry)))
                .collect()
        }))
    }

    fn lookup(&mut self, path: &str) -> Result<Option<EntryInfo>, Failed> {
        let Some(path) = normalize_relative(path) else {
            return Ok(None);
        };
        if path.is_empty() {
            return Ok(Some(ROOT));
        }
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path.as_ref()));
        let entries = self.folders.get(folder).copied().unwrap_or_default();
        Ok(entries.iter().find(|entry| entry.name == name).map(info))
    }

    fn visit(&mut self) -> Result<(), Failed> {
        self.visited += 1;
        if self.visited.is_multiple_of(CLOCK_INTERVAL) && (self.is_late)() {
            return Err(Failed::OutOfTime);
        }
        Ok(())
    }

    fn charge(&mut self, bytes: usize) -> Result<(), Failed> {
        self.charged = self.charged.saturating_add(bytes);
        if self.charged > MAX_MATCHING_BYTES {
            let text = "the pattern has too many ways to match; use a simpler one".to_owned();
            let error = MontyException::new(ExcType::RuntimeError, Some(text));
            return Err(Failed::Raised(error));
        }
        Ok(())
    }
}
