//! A master database an older build wrote is named as such; other store failures keep their reason.

use super::common::Dirs;

/// A one-page SQLite file whose `application_id` is not the master's.
fn foreign_database() -> Vec<u8> {
    let mut page = vec![0_u8; 4096];
    page[..16].copy_from_slice(b"SQLite format 3\0");
    page[16..18].copy_from_slice(&4096_u16.to_be_bytes());
    page[18] = 1;
    page[19] = 1;
    page[21..24].copy_from_slice(&[64, 32, 32]);
    page[24..28].copy_from_slice(&1_u32.to_be_bytes());
    page[28..32].copy_from_slice(&1_u32.to_be_bytes());
    page[44..48].copy_from_slice(&4_u32.to_be_bytes());
    page[56..60].copy_from_slice(&1_u32.to_be_bytes());
    page[68..72].copy_from_slice(&0x1234_5678_u32.to_be_bytes());
    page[100] = 0x0d;
    page[105..107].copy_from_slice(&4096_u16.to_be_bytes());
    page
}

async fn with_database(bytes: &[u8]) -> (Dirs, super::common::Run) {
    let dirs = Dirs::new();
    // The first run creates the private data directory.
    let created = dirs.master(&["devices", "list"]).await;
    assert_eq!(created.code, 4, "{created:?}");
    std::fs::write(dirs.data().join("master.db"), bytes).unwrap();
    let run = dirs.master(&["devices", "list"]).await;
    (dirs, run)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_database_of_another_schema_is_named_as_older_data() {
    let (_dirs, run) = with_database(&foreign_database()).await;
    assert_eq!(run.code, 4, "{run:?}");
    assert!(
        run.stderr.contains(process_base::STALE_DATA_MESSAGE),
        "{run:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn another_store_failure_keeps_its_own_reason() {
    let (_dirs, run) = with_database(b"not a database at all, just text").await;
    assert_eq!(run.code, 4, "{run:?}");
    assert!(
        run.stderr.contains("master database not opened: "),
        "{run:?}"
    );
    assert!(
        !run.stderr.contains(process_base::STALE_DATA_MESSAGE),
        "{run:?}"
    );
}
