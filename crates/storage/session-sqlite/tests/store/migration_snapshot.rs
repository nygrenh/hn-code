//! Fails when a migration changes; `HN_CODE_UPDATE_SNAPSHOTS=1` rewrites `migrations.snap`.
use std::fmt::Write as _;

const SNAPSHOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/store/migrations.snap");

/// One `version description sha384` line per migration.
fn current() -> String {
    let migrator = sqlx::migrate!("./migrations");
    let mut out = String::new();
    for migration in migrator.iter() {
        let digest: String = migration
            .checksum
            .iter()
            .fold(String::new(), |mut hex, byte| {
                let _written = write!(hex, "{byte:02x}");
                hex
            });
        let _written = writeln!(
            out,
            "{:04} {} {digest}",
            migration.version, migration.description
        );
    }
    out
}

#[test]
fn migrations_match_the_snapshot() {
    let current = current();
    if std::env::var("HN_CODE_UPDATE_SNAPSHOTS").is_ok_and(|value| value == "1") {
        std::fs::write(SNAPSHOT, &current).expect("write snapshot");
        return;
    }
    let stored = std::fs::read_to_string(SNAPSHOT).expect("read snapshot");
    assert_eq!(
        stored, current,
        "a migration changed; before 1.0 this wipes stored databases, so confirm it is deliberate \
         and rerun with HN_CODE_UPDATE_SNAPSHOTS=1"
    );
}
