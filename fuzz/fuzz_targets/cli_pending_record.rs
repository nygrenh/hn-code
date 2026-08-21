#![no_main]

use libfuzzer_sys::fuzz_target;

// Exercises the pending-command record decode (size cap + JSON parse) that
// `PendingStore::read_record` runs on a durable on-disk file. `tau-cli` is a
// binary crate, so this target fuzzes the format mirror in
// `crates/binaries/cli/src/lib.rs` (`fuzzing` feature) rather than the
// private module directly; see that file's doc comment. Must never panic.
fuzz_target!(|data: &[u8]| {
    cli::fuzz_support::parse_pending_record(data);
});
