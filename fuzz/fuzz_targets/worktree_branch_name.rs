#![no_main]

use libfuzzer_sys::fuzz_target;
use worktree::BranchName;

// `BranchName::new` validates arbitrary strings against option-injection,
// path-traversal, and control-byte attacks. Must never panic.
fuzz_target!(|data: &[u8]| {
    let value = String::from_utf8_lossy(data).into_owned();
    let _ = BranchName::new(value);
});
