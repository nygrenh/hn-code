//! The scratch folder of the scripted session: folders of several pages, and files of every kind.

use protocol::{
    ClientBody, End, ErrorDetail, InvalidRequestReason, NotFoundEntity, PreconditionCurrent,
    ScratchChunk, ScratchEntryW, ScratchKind, ScratchNameW, ScratchPage, ServerBody, UnixMillis,
    WireBytes, WireDigest, WireError,
};

use crate::script::SESSION;

/// Files in the folder `many`, more than fit in two pages.
pub(crate) const MANY: usize = 1_100;
/// A name with an escape sequence.
pub(crate) const ODD: &str = "odd\u{1b}[31m.txt";

/// The content of the file at `path`.
pub(crate) fn content(path: &str) -> Option<Vec<u8>> {
    match path {
        "notes.md" => Some(b"# Notes\r\nred \x1b[31m text\n".to_vec()),
        "raw.bin" => Some((0..=255).cycle().take(200_000).collect()),
        "busy.log" => Some(vec![b'x'; 200_000]),
        ODD => Some(b"x".to_vec()),
        _ => None,
    }
}

fn error(detail: &ErrorDetail) -> ServerBody {
    ServerBody::WireError(WireError::new(detail, "refused", None).unwrap())
}

fn invalid(reason: InvalidRequestReason) -> ServerBody {
    error(&ErrorDetail::InvalidRequest {
        field: "path".into(),
        reason,
    })
}

fn missing(entity: NotFoundEntity) -> ServerBody {
    error(&ErrorDetail::NotFound { entity })
}

fn entry(name: &str, kind: ScratchKind, size: usize) -> ScratchEntryW {
    ScratchEntryW {
        name: name.to_owned(),
        form: ScratchNameW::Exact,
        kind,
        is_link: false,
        size: size as u64,
        modified_ms: Some(UnixMillis(0)),
    }
}

fn entries(path: &str) -> Option<Vec<ScratchEntryW>> {
    let file = |name| entry(name, ScratchKind::FILE, content(name).unwrap().len());
    match path {
        "" => Some(vec![
            ScratchEntryW {
                form: ScratchNameW::Unusable,
                ..entry("caf\u{fffd}", ScratchKind::FILE, 3)
            },
            entry("empty", ScratchKind::FOLDER, 0),
            entry("many", ScratchKind::FOLDER, 0),
            file("notes.md"),
            file(ODD),
            file("raw.bin"),
        ]),
        "many" => Some(
            (0..MANY)
                .map(|n| entry(&format!("{n:04}"), ScratchKind::FILE, n))
                .collect(),
        ),
        "empty" => Some(Vec::new()),
        _ => None,
    }
}

pub(crate) fn respond(body: &ClientBody) -> Option<ServerBody> {
    let (session, path) = match body {
        ClientBody::ListScratch(list) => (list.session_id, list.path.as_str()),
        ClientBody::ReadScratch(read) => (read.session_id, read.path.as_str()),
        _ => return None,
    };
    if session != SESSION {
        return Some(missing(NotFoundEntity::SESSION));
    }
    if path == "secret" {
        return Some(invalid(InvalidRequestReason::PATH_DENIED));
    }
    let (list, file) = (entries(path), content(path));
    Some(match body {
        ClientBody::ListScratch(list_) => match (list, file) {
            (Some(all), _) => {
                let start = list_.after.as_ref().map_or(0, |after| {
                    usize::from(u16::from_le_bytes(after.as_ref().try_into().unwrap()))
                });
                let end = all.len().min(start + usize::from(list_.limit));
                let next = u16::try_from(end).unwrap().to_le_bytes();
                ServerBody::ScratchPage(ScratchPage {
                    entries: all[start..end].to_vec(),
                    next: (end < all.len()).then(|| WireBytes::from(next.to_vec())),
                })
            }
            (None, Some(_)) => invalid(InvalidRequestReason::PATH_NOT_FOLDER),
            (None, None) => missing(NotFoundEntity::SCRATCH_PATH),
        },
        ClientBody::ReadScratch(read) => match (list, file) {
            (None, Some(_)) if path == "busy.log" && read.offset > 0 => {
                error(&ErrorDetail::PreconditionFailed {
                    current: PreconditionCurrent::FileChanged.to_open().unwrap(),
                })
            }
            (None, Some(data)) => {
                let start = usize::try_from(read.offset).unwrap();
                let end = data.len().min(start + read.len as usize);
                ServerBody::ScratchChunk(ScratchChunk {
                    offset: read.offset,
                    total_size: data.len() as u64,
                    stamp: WireDigest::from_bytes([7; 32]),
                    data: WireBytes::from(data[start..end].to_vec()),
                    end: if end == data.len() {
                        End::Eof
                    } else {
                        End::More
                    },
                })
            }
            (Some(_), _) => invalid(InvalidRequestReason::PATH_IS_FOLDER),
            (None, None) => missing(NotFoundEntity::SCRATCH_PATH),
        },
        _ => return None,
    })
}
