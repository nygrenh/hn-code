//! Rules that need neither git nor Nix.
use crate::prelude::*;

use std::collections::{BTreeMap, BTreeSet};

use crate::{
    InputSet, MAX_VALUE_BYTES, SourceIdentity, VariableAllowlist,
    captured::Facts,
    nix::{is_store_path, store_paths},
    variables::{check, check_rooted, filter, redact},
};

const BASH: &str = "/nix/store/0pyz2yqh3dicxn8sgiqgbvp052rxm42h-bash-5.3p20";

fn vars(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
    let owned = |(name, value): &(&str, &str)| ((*name).to_owned(), (*value).to_owned());
    entries.iter().map(owned).collect()
}

#[test]
fn every_part_of_an_environment_changes_its_identity() {
    let facts = Facts {
        source: SourceIdentity::from_bytes([1; 32]),
        revision: "a".to_owned(),
        system: "x86_64-linux".to_owned(),
        shell: "default".to_owned(),
        variables: vars(&[("PATH", "/a"), ("CC", "gcc")]),
    };
    let changes: [fn(&mut Facts); 5] = [
        |facts| facts.source = SourceIdentity::from_bytes([2; 32]),
        |facts| facts.system = "aarch64-linux".to_owned(),
        |facts| facts.shell = "ci".to_owned(),
        |facts| facts.variables = vars(&[("PATH", "/b"), ("CC", "gcc")]),
        |facts| facts.variables = vars(&[("PATH", "/a"), ("CCg", "cc")]),
    ];
    let changed = changes.map(|change| {
        let mut facts = facts.clone();
        change(&mut facts);
        facts
    });
    let identities: BTreeSet<_> = changed.iter().map(Facts::identity).collect();
    assert_eq!(identities.len(), 5);
    assert!(!identities.contains(&facts.identity()));
    let mut moved = facts.clone();
    moved.revision = "b".to_owned();
    assert_eq!(
        moved.identity(),
        facts.identity(),
        "the commit is display only"
    );
}

#[test]
fn input_paths_stay_in_the_folder() {
    for path in [
        "", "/etc", "../x", "a/../b", "./a", "a//b", "a/", "a\\b", "a\nb",
    ] {
        let error = InputSet::new([path.to_owned()]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidRequest, "{path:?}");
    }
    let inputs = InputSet::new(["nix".to_owned()]).unwrap();
    let paths: Vec<_> = inputs.paths().collect();
    assert_eq!(paths, ["flake.lock", "flake.nix", "nix"]);
}

#[test]
fn an_allowlist_has_no_reserved_or_secret_names() {
    for name in [
        "HOME",
        "BASH_ENV",
        "HN_CODE_SCRATCH",
        "LD_PRELOAD",
        "shellHook",
        "API_TOKEN",
        "Db_Password",
        "A=B",
        "1A",
        "",
    ] {
        let error = VariableAllowlist::new([name.to_owned()]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidRequest, "{name:?}");
    }
    let allowed = VariableAllowlist::new(["CC".to_owned()]).unwrap();
    assert_eq!(allowed.names().collect::<Vec<_>>(), ["CC", "PATH"]);
    let defaults = crate::DEFAULT_VARIABLES
        .iter()
        .map(|name| (*name).to_owned());
    assert_eq!(
        VariableAllowlist::new(defaults).unwrap(),
        VariableAllowlist::default()
    );
}

#[test]
fn only_allowed_exported_text_is_kept() {
    let printed = br#"{"bashFunctions":{"f":"x"},"variables":{
        "PATH":{"type":"exported","value":"/a"},
        "CC":{"type":"var","value":"gcc"},
        "LD":{"type":"array","value":["x"]},
        "AR":{"type":"unknown"},
        "API_TOKEN":{"type":"exported","value":"ghp_0123456789abcdef"},
        "shellHook":{"type":"exported","value":"touch x"}}}"#;
    let kept = filter(printed, &VariableAllowlist::default()).unwrap();
    assert_eq!(kept, vars(&[("PATH", "/a")]));
    let error = filter(b"{\"variables\":\"s3cret\"}", &VariableAllowlist::default()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidOutput);
    assert!(!format!("{error:?}").contains("s3cret"));
}

#[test]
fn unusable_values_are_refused_without_being_shown() {
    let big = "x".repeat(MAX_VALUE_BYTES + 1);
    let cases = [
        (vars(&[("PATH", "/a"), ("CC", &big)]), ErrorKind::TooLarge),
        (vars(&[("PATH", "/a:bin")]), ErrorKind::InvalidOutput),
        (vars(&[("PATH", "/a::/b")]), ErrorKind::InvalidOutput),
        (vars(&[("CC", "gcc")]), ErrorKind::InvalidOutput),
        (
            vars(&[("PATH", "/a"), ("CC", "a\0b")]),
            ErrorKind::InvalidOutput,
        ),
        (
            vars(&[("PATH", "/a"), ("CC", "https://me:hunter2@example.org/x")]),
            ErrorKind::Secret,
        ),
        (
            vars(&[("PATH", "/a"), ("CC", "x ghp_0123456789abcdef")]),
            ErrorKind::Secret,
        ),
        (
            vars(&[("PATH", "/a"), ("CC", "-----BEGIN KEY-----")]),
            ErrorKind::Secret,
        ),
    ];
    for (variables, kind) in cases {
        let error = check(&variables).unwrap_err();
        assert_eq!(error.kind(), kind, "{error}");
        for shown in ["hunter2", "0123456789abcdef", "BEGIN", "xxxx"] {
            assert!(!format!("{error:?}").contains(shown), "{error:?}");
        }
    }
}

#[test]
fn every_named_store_path_must_be_in_the_closure() {
    let closure = BTreeSet::from([BASH.to_owned()]);
    let good = vars(&[("PATH", &format!("{BASH}/bin:{BASH}/sbin:/usr/bin"))]);
    check_rooted(&good, &closure).unwrap();
    let other = BASH.replace("bash", "jq");
    for value in [
        format!("{BASH}/bin:{other}/bin"),
        "-L/nix/store/".to_owned(),
    ] {
        let error = check_rooted(&vars(&[("CC", &value)]), &closure).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UnpinnedSource, "{value}");
    }
    let text = format!("-I{BASH}/include -L{other}");
    assert_eq!(store_paths(&text).collect::<Vec<_>>(), [BASH, &other]);
    assert!(is_store_path(BASH));
    for path in [
        "/nix/store/x",
        "/nix/store/../etc",
        "/etc",
        &format!("{BASH}/bin"),
    ] {
        assert!(!is_store_path(path), "{path}");
    }
}

#[test]
fn messages_lose_credentials_and_control_characters() {
    for (text, shown) in [
        (
            "path 'a/b.nix' does not exist",
            "path 'a/b.nix' does not exist",
        ),
        ("fetch https://u:p@host/x failed", "fetch [redacted] failed"),
        ("API_TOKEN=abc x", "[redacted] x"),
        ("password: abc x", "password: [redacted] x"),
        ("db_password = abc x", "db_password = [redacted] x"),
        ("got 'ghp_0123456789abcdef'", "got [redacted]"),
        ("a\u{1b}[31mb", "a[31mb"),
    ] {
        assert_eq!(redact(text), shown);
    }
}
