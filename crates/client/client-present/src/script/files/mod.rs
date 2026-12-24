//! What a finished script did with files itself, outside of its calls.
use crate::prelude::*;

use client_state::re_exports::ChildDigest;

/// Such as `Read 41 files, listed 3 folders, made 2 changes in the scratch folder`; `None` when it did nothing.
pub fn file_counts(digest: &ChildDigest) -> Option<String> {
    let files = &digest.files;
    let said = [
        ("read", files.files_read, "file", "files", ""),
        ("listed", files.listings, "folder", "folders", ""),
        (
            "made",
            files.scratch_writes,
            "change",
            "changes",
            " in the scratch folder",
        ),
    ];
    let parts: Vec<String> = said
        .into_iter()
        .filter(|(_, count, ..)| *count > 0)
        .map(|(verb, count, one, many, place)| {
            format!("{verb} {}{place}", crate::plural(count, one, many))
        })
        .collect();
    (!parts.is_empty()).then(|| Case::Sentence.apply(&parts.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(read: u64, listed: u64, changed: u64) -> Option<String> {
        let mut digest = ChildDigest::default();
        digest.files.files_read = read;
        digest.files.listings = listed;
        digest.files.scratch_writes = changed;
        file_counts(&digest)
    }

    #[test]
    fn only_what_happened_is_said() {
        assert_eq!(
            said(41, 3, 2).as_deref(),
            Some("Read 41 files, listed 3 folders, made 2 changes in the scratch folder")
        );
        assert_eq!(said(1, 0, 0).as_deref(), Some("Read 1 file"));
        assert_eq!(said(0, 1, 0).as_deref(), Some("Listed 1 folder"));
        assert_eq!(
            said(0, 0, 1).as_deref(),
            Some("Made 1 change in the scratch folder")
        );
        assert_eq!(said(0, 0, 0), None);
    }
}
