use crate::prelude::*;

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    time::Duration,
};

use crate::{MAX_COMMAND_BYTES, MAX_COMMAND_ITEMS, MAX_PREVIEW_BYTES, STANDARD_INHERITED};

#[test]
fn relative_directory_rejects_traversal_absolute_and_empty_paths() {
    for bad in ["../escape", "/abs", "", ".", "a/../b"] {
        let error = RelativeDirectory::new(bad).expect_err(bad);
        assert_eq!(error.kind(), ErrorKind::InvalidDirectory);
    }
    let directory = RelativeDirectory::try_from(PathBuf::from("src/bin")).expect("directory");
    assert_eq!(directory.as_ref(), Path::new("src/bin"));
    assert_eq!(PathBuf::from(directory), PathBuf::from("src/bin"));
}

#[test]
fn command_line_rejects_empty_nul_and_oversized_input() {
    CommandLine::argv("", Vec::new()).unwrap_err();
    CommandLine::argv("a\0b", Vec::new()).unwrap_err();
    CommandLine::argv("echo", vec![OsString::from("x\0")]).unwrap_err();
    CommandLine::argv("echo", vec![OsString::from("x"); MAX_COMMAND_ITEMS + 1]).unwrap_err();
    CommandLine::argv("echo", vec![OsString::from("x".repeat(MAX_COMMAND_BYTES))]).unwrap_err();
    CommandLine::shell("   ").unwrap_err();
    CommandLine::shell("echo \0").unwrap_err();
    CommandLine::shell("x".repeat(MAX_COMMAND_BYTES + 1)).unwrap_err();
    let shell = CommandLine::shell("echo hi").expect("shell");
    assert_eq!(shell.as_shell(), Some("echo hi"));
    assert!(shell.as_argv().is_none());
}

#[test]
fn debug_output_redacts_arguments_scripts_and_environment_values() {
    let argv = CommandLine::argv("tool", vec![OsString::from("secret-argument")]).expect("argv");
    let shell = CommandLine::shell("curl -H 'token: secret-script'").expect("shell");
    let environment = Environment::empty()
        .set("TOKEN", "secret-value")
        .expect("environment");
    let request = CommandRequest::new(argv, Duration::from_secs(1))
        .expect("request")
        .with_environment(environment);
    let debug = format!("{request:?} {shell:?}");
    for secret in ["secret-argument", "secret-script", "secret-value"] {
        assert!(!debug.contains(secret), "{debug}");
    }
    assert!(debug.contains("TOKEN"));
}

#[test]
fn environment_rejects_malformed_keys_and_values() {
    Environment::empty().inherit("").unwrap_err();
    Environment::empty().inherit("A=B").unwrap_err();
    Environment::empty().set("A", "x\0").unwrap_err();
    let standard = Environment::standard();
    assert!(standard.inherited().any(|key| key == "PATH"));
    assert_eq!(standard.explicit().count(), 0);
}

#[test]
fn standard_allowlist_is_valid_and_carries_no_credentials() {
    let mut environment = Environment::empty();
    for key in STANDARD_INHERITED {
        environment = environment.inherit(*key).expect(key);
        let upper = key.to_ascii_uppercase();
        for secret in ["TOKEN", "SECRET", "PASSWORD", "KEY", "CREDENTIAL", "AUTH"] {
            assert!(!upper.contains(secret), "{key} looks like a credential");
        }
    }
    assert_eq!(environment, Environment::standard());
    assert_eq!(environment.inherited().count(), STANDARD_INHERITED.len());
}

#[cfg(not(windows))]
#[test]
fn standard_allowlist_is_the_unix_one() {
    for key in ["PATH", "HOME", "TMPDIR", "LANG"] {
        assert!(STANDARD_INHERITED.contains(&key), "{key}");
    }
    assert!(!STANDARD_INHERITED.contains(&"SystemRoot"));
}

#[cfg(windows)]
#[test]
fn standard_allowlist_lets_windows_programs_start() {
    for key in [
        "PATH",
        "PATHEXT",
        "SystemRoot",
        "windir",
        "ComSpec",
        "TEMP",
        "TMP",
        "USERPROFILE",
    ] {
        assert!(STANDARD_INHERITED.contains(&key), "{key}");
    }
    assert!(!STANDARD_INHERITED.contains(&"HOME"));
}

#[test]
fn request_rejects_zero_timeout_and_out_of_range_preview() {
    let line = CommandLine::shell("true").expect("shell");
    CommandRequest::new(line.clone(), Duration::ZERO).unwrap_err();
    let request = CommandRequest::new(line, Duration::from_secs(1)).expect("request");
    request.clone().with_preview_limit(0).unwrap_err();
    request
        .clone()
        .with_preview_limit(MAX_PREVIEW_BYTES + 1)
        .unwrap_err();
    assert_eq!(
        request
            .with_preview_limit(10)
            .expect("preview")
            .preview_limit(),
        10
    );
}

#[test]
fn command_output_requires_a_blob_when_the_preview_is_truncated() {
    CommandOutput::new(b"tail".to_vec(), 10, None).unwrap_err();
    CommandOutput::new(b"tail".to_vec(), 2, None).unwrap_err();
    let blob = SpooledOutput::new(BlobDigest::of(b"0123456tail"), 10, false);
    let output = CommandOutput::new(b"tail".to_vec(), 10, Some(blob)).expect("output");
    assert!(output.truncated());
    assert_eq!(output.omitted_prefix_bytes(), 6);
    let whole = CommandOutput::new(b"all".to_vec(), 3, None).expect("output");
    assert!(!whole.truncated());
}

fn assert_send_sync<T: Send + Sync>() {}

#[test]
fn port_values_are_send_sync_and_executor_is_object_safe() {
    assert_send_sync::<CommandRequest>();
    assert_send_sync::<CommandResult>();
    assert_send_sync::<ExecutionIo<'static>>();
    assert_send_sync::<Box<dyn CommandExecutor>>();
    assert_send_sync::<Box<dyn OutputSpool>>();
    assert_send_sync::<Box<dyn OutputProgress>>();
}
