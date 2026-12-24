//! Answers the file operations of the VM with requests to the master.
use crate::prelude::*;

use std::{
    io::{Read, Write},
    time::Duration,
};

use frame_protocol::{
    FileData, FileFailure, FileFailureKind, FileForm, FileKind, FilePath, FileRequest, FileStat,
    FileValue, Links, MAX_FILE_PATH_BYTES, MAX_TEXT_BYTES, Message, OpenMode,
};
use monty_types::{
    ExcType, FileMode, MontyException, MontyFileHandle, MontyObject, MontyPath, OsFunctionCall,
    stat_result,
};

use crate::wire::Wire;

mod scan;

const MIB: usize = 1024 * 1024;
/// Room for everything in a request beside its content.
const REQUEST_BYTES: usize = 64 * 1024;

type Raised<T> = Result<T, MontyException>;

/// Why a file operation gave the script nothing.
pub(super) enum Failed {
    /// The script gets this exception.
    Raised(MontyException),
    /// Its computing time ran out.
    OutOfTime,
}

impl From<MontyException> for Failed {
    fn from(error: MontyException) -> Self {
        Self::Raised(error)
    }
}

/// What the script gets from an answer.
enum Reply {
    Content,
    /// Whether the entry exists and `kind` accepts it.
    Test(fn(FileKind) -> bool),
    Stat,
    /// The entries of the folder with this path.
    Names(String),
    Handle(String, FileMode),
    Path,
    Count,
    Nothing,
}

/// Whether `call` is about files.
pub(super) const fn handles(call: &OsFunctionCall) -> bool {
    use OsFunctionCall as Os;
    matches!(
        call,
        Os::Exists(_)
            | Os::IsFile(_)
            | Os::IsDir(_)
            | Os::IsSymlink(_)
            | Os::ReadText(_)
            | Os::ReadBytes(_)
            | Os::Stat(_)
            | Os::Iterdir(_)
            | Os::Scan(_)
            | Os::Resolve(_)
            | Os::Absolute(_)
            | Os::WriteText(_)
            | Os::AppendText(_)
            | Os::WriteBytes(_)
            | Os::AppendBytes(_)
            | Os::WriteBytesAt(_)
            | Os::Open(_)
            | Os::CreateExclusive(_)
            | Os::Mkdir(_)
            | Os::Unlink(_)
            | Os::Rmdir(_)
            | Os::Rename(_)
    )
}

/// Answers `call`, made at `range`.
///
/// `is_late` tells from the time spent waiting for the master whether the computing time is over.
pub(super) fn answer<R: Read, W: Write>(
    wire: &mut Wire<R, W>,
    range: SourceRange,
    call: OsFunctionCall,
    is_late: &dyn Fn(Duration) -> bool,
) -> Result<Result<MontyObject, Failed>, Error> {
    let call = match call {
        OsFunctionCall::Scan(args) => return scan::answer(wire, range, args, is_late),
        OsFunctionCall::Absolute(path) => return Ok(Ok(MontyObject::path(path.into_string()))),
        call => call,
    };
    let (request, reply) = match translate(call) {
        Ok(translated) => translated,
        Err(error) => return Ok(Err(error.into())),
    };
    let answered = ask(wire, range, request)?;
    script_value(reply, answered).map(|value| value.map_err(Failed::from))
}

/// Sends one request and waits for its answer.
fn ask<R: Read, W: Write>(
    wire: &mut Wire<R, W>,
    range: SourceRange,
    request: FileRequest,
) -> Result<Result<FileValue, FileFailure>, Error> {
    let request_id = wire.request_id();
    wire.send(Message::File {
        request_id,
        range,
        request,
    })?;
    let Message::FileResult {
        request_id: result_id,
        result,
    } = wire.receive()?
    else {
        return Err(host_err!(Protocol, "missing file result"));
    };
    if result_id != request_id {
        return Err(host_err!(Protocol, "file result identity mismatch"));
    }
    super::resume(wire)?;
    Ok(result)
}

fn translate(call: OsFunctionCall) -> Raised<(FileRequest, Reply)> {
    use OsFunctionCall as Os;
    let stat = |path, links, reply| Ok((FileRequest::Stat { path, links }, reply));
    let read = |path, form| Ok((FileRequest::Read { path, form }, Reply::Content));
    match call {
        Os::Exists(path) => stat(named(path)?, Links::Follow, Reply::Test(|_| true)),
        Os::IsFile(path) => {
            let test = Reply::Test(|kind| kind == FileKind::File);
            stat(named(path)?, Links::Follow, test)
        }
        Os::IsDir(path) => {
            let test = Reply::Test(|kind| kind == FileKind::Folder);
            stat(named(path)?, Links::Follow, test)
        }
        Os::IsSymlink(path) => {
            let test = Reply::Test(|kind| kind == FileKind::Symlink);
            stat(named(path)?, Links::Keep, test)
        }
        Os::Stat(path) => stat(named(path)?, Links::Follow, Reply::Stat),
        Os::ReadText(path) => read(named(path)?, FileForm::Text),
        Os::ReadBytes(path) => read(named(path)?, FileForm::Bytes),
        Os::Iterdir(path) => {
            let path = named(path)?;
            let folder = path.as_str().to_owned();
            Ok((FileRequest::List { path }, Reply::Names(folder)))
        }
        Os::Resolve(path) => Ok((FileRequest::Resolve { path: named(path)? }, Reply::Path)),
        Os::WriteText(args) => write(args.path, FileData::Text(args.data)),
        Os::WriteBytes(args) => write(args.path, FileData::Bytes(args.data)),
        Os::AppendText(args) => append(args.path, FileData::Text(args.data)),
        Os::AppendBytes(args) => append(args.path, FileData::Bytes(args.data)),
        Os::WriteBytesAt(args) => {
            args.validate()
                .map_err(|text| MontyException::new(ExcType::ValueError, Some(text.to_owned())))?;
            let path = named(args.path)?;
            let data = sized(&path, FileData::Bytes(args.data))?;
            let offset = args.offset;
            Ok((FileRequest::WriteAt { path, offset, data }, Reply::Count))
        }
        Os::Open(args) => {
            let mode = match args.mode {
                FileMode::Read(_) => OpenMode::Read,
                FileMode::Write(_) | FileMode::WriteUpdate(_) => OpenMode::Truncate,
                FileMode::Append(_) => OpenMode::Append,
                FileMode::ReadUpdate(_) | FileMode::AppendUpdate(_) => {
                    return Err(unsupported("this open mode is not supported"));
                }
            };
            let path = named(args.path)?;
            let handle = Reply::Handle(path.as_str().to_owned(), args.mode);
            Ok((FileRequest::Open { path, mode }, handle))
        }
        Os::Mkdir(args) => Ok((
            FileRequest::Mkdir {
                path: named(args.path)?,
                parents: args.parents,
                exist_ok: args.exist_ok,
            },
            Reply::Nothing,
        )),
        Os::Unlink(path) => Ok((FileRequest::Unlink { path: named(path)? }, Reply::Nothing)),
        Os::Rmdir(path) => Ok((FileRequest::Rmdir { path: named(path)? }, Reply::Nothing)),
        Os::Rename(args) => Ok((
            FileRequest::Rename {
                from: named(args.src)?,
                to: named(args.dst)?,
            },
            Reply::Nothing,
        )),
        _ => Err(unsupported("this file operation is not supported")),
    }
}

fn write(path: MontyPath, data: FileData) -> Raised<(FileRequest, Reply)> {
    let path = named(path)?;
    let data = sized(&path, data)?;
    Ok((FileRequest::Write { path, data }, Reply::Count))
}

fn append(path: MontyPath, data: FileData) -> Raised<(FileRequest, Reply)> {
    let path = named(path)?;
    let data = sized(&path, data)?;
    Ok((FileRequest::Append { path, data }, Reply::Count))
}

fn named(path: MontyPath) -> Raised<FilePath> {
    FilePath::try_new(path.into_string()).map_err(|error| {
        if error.kind() == frame_protocol::ErrorKind::TooLarge {
            let text = format!("the path is longer than {MAX_FILE_PATH_BYTES} bytes.");
            MontyException::new(ExcType::OSError, Some(text))
        } else {
            let text = "the path is empty or has a NUL character.".to_owned();
            MontyException::new(ExcType::ValueError, Some(text))
        }
    })
}

/// Refuses content that no request can carry.
fn sized(path: &FilePath, data: FileData) -> Raised<FileData> {
    let bytes = match &data {
        FileData::Text(text) => text.len(),
        FileData::Bytes(bytes) => bytes.len(),
    };
    if bytes <= MAX_TEXT_BYTES - REQUEST_BYTES {
        return Ok(data);
    }
    let text = format!(
        "the data for '{}' is {} MiB; write less than {} MiB at once, the rest with open(path, \"a\").",
        path.as_str(),
        bytes.div_ceil(MIB),
        MAX_TEXT_BYTES / MIB
    );
    Err(MontyException::new(ExcType::OSError, Some(text)))
}

fn unsupported(text: &str) -> MontyException {
    MontyException::new(ExcType::NotImplementedError, Some(text.to_owned()))
}

/// The Python value of an answer; `Err` outside is an answer of the wrong shape.
fn script_value(
    reply: Reply,
    answered: Result<FileValue, FileFailure>,
) -> Result<Raised<MontyObject>, Error> {
    let value = match (&reply, answered) {
        (Reply::Test(_), Err(failure)) if is_absent(failure.kind) => {
            return Ok(Ok(MontyObject::bool(false)));
        }
        (_, Err(failure)) => return Ok(Err(raised(failure))),
        (_, Ok(value)) => value,
    };
    Ok(Ok(match (reply, value) {
        (Reply::Content, FileValue::Content(FileData::Text(text))) => MontyObject::string(text),
        (Reply::Content, FileValue::Content(FileData::Bytes(bytes))) => MontyObject::bytes(bytes),
        (Reply::Test(accepts), FileValue::Stat(stat)) => MontyObject::bool(accepts(stat.kind)),
        (Reply::Stat, FileValue::Stat(stat)) => described(stat),
        (Reply::Names(folder), FileValue::Names(names)) => {
            let folder = folder.trim_end_matches('/');
            MontyObject::list(
                names
                    .into_iter()
                    .map(|name| MontyObject::path(format!("{folder}/{name}"))),
            )
        }
        (Reply::Handle(path, mode), FileValue::Done) => MontyObject::file_handle(MontyFileHandle {
            path,
            mode,
            position: 0,
        }),
        (Reply::Path, FileValue::Path(path)) => MontyObject::path(path.as_str()),
        (Reply::Count, FileValue::Written(count)) => {
            MontyObject::int(i64::try_from(count).unwrap_or(i64::MAX))
        }
        (Reply::Nothing, FileValue::Done) => MontyObject::none(),
        _ => {
            return Err(host_err!(
                Protocol,
                "a file answer does not match its request"
            ));
        }
    }))
}

/// Whether a failure means that nothing is there, as `Path.exists` sees it.
const fn is_absent(kind: FileFailureKind) -> bool {
    matches!(
        kind,
        FileFailureKind::NotFound | FileFailureKind::NotDirectory
    )
}

fn raised(failure: FileFailure) -> MontyException {
    let kind = match failure.kind {
        FileFailureKind::NotFound => ExcType::FileNotFoundError,
        FileFailureKind::Exists => ExcType::FileExistsError,
        FileFailureKind::IsDirectory => ExcType::IsADirectoryError,
        FileFailureKind::NotDirectory => ExcType::NotADirectoryError,
        FileFailureKind::Permission => ExcType::PermissionError,
        FileFailureKind::NotUtf8 => ExcType::UnicodeDecodeError,
        FileFailureKind::CrossDevice | FileFailureKind::TooLarge | FileFailureKind::Other => {
            ExcType::OSError
        }
    };
    MontyException::new(kind, Some(failure.text))
}

fn described(stat: FileStat) -> MontyObject {
    let (type_bits, links) = match stat.kind {
        FileKind::File => (0o100_000, 1),
        FileKind::Folder => (0o040_000, 2),
        FileKind::Symlink => (0o120_000, 1),
        // Which special file it is stays unknown; a socket is none of the others.
        FileKind::Other => (0o140_000, 1),
    };
    let size = i64::try_from(stat.size).unwrap_or(i64::MAX);
    #[expect(
        clippy::cast_precision_loss,
        reason = "Python's st_mtime is a float too"
    )]
    let modified = stat.modified_ns as f64 / 1e9;
    let mode = type_bits | i64::from(stat.permissions);
    stat_result(mode, 0, 0, links, 0, 0, size, modified, modified, modified)
}
