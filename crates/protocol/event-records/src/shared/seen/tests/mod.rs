#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use super::*;
use crate::MediaType;

fn seen(path: &str) -> SeenFiles {
    let file = |version| SeenFile {
        path: BoundedText::new(path).unwrap(),
        version,
    };
    let known = SeenVersion::Known(BlobDigest::of(b"one"));
    SeenFiles {
        complete: false,
        files: BoundedVec::new(vec![file(known), file(SeenVersion::Unknown)]).unwrap(),
    }
}

#[test]
fn seen_files_survive_a_round_trip_and_damage_is_refused() {
    let files = seen("src/a.rs");
    let bytes = files.encode().unwrap();
    assert_eq!(SeenFiles::decode(&bytes).unwrap(), files);
    let mut longer = bytes.clone();
    longer.push(0);
    SeenFiles::decode(&longer).unwrap_err();
    let (_last, shorter) = bytes.split_last().unwrap();
    SeenFiles::decode(shorter).unwrap_err();
    let field = ErrorKind::InvalidField {
        field: "seen_files",
    };
    assert_eq!(seen("").encode().unwrap_err().kind(), field);
    let nameless = serde_base::encode(&seen("")).unwrap();
    assert_eq!(SeenFiles::decode(&nameless).unwrap_err().kind(), field);
}

#[test]
fn an_update_names_only_a_blob_of_seen_files() {
    let stored = |media_type| {
        SeenFilesUpdate::Stored(BlobRef {
            digest: BlobDigest::of(b"one"),
            size: 3,
            media_type: MediaType::new(media_type).unwrap(),
        })
    };
    stored(SEEN_FILES_MEDIA_TYPE)
        .check(CheckMode::Read)
        .unwrap();
    stored("text/plain").check(CheckMode::Read).unwrap_err();
    SeenFilesUpdate::Lost.check(CheckMode::Write).unwrap();
}
