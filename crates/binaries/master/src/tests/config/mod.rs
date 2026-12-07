//! Flag, environment, file and default precedence, and rejected values.
use crate::prelude::*;

use std::{
    ffi::OsString,
    io::{self, Write},
    net::SocketAddr,
    path::PathBuf,
};

use crate::{
    args,
    config::{DEFAULT_LISTEN, DEFAULT_NAME, FileConfig, Overrides, Settings},
};

fn dir() -> PathBuf {
    PathBuf::from("/srv/hn-code")
}

fn cli(args: &[&str]) -> Overrides {
    let mut full = vec!["hn-code-master"];
    full.extend_from_slice(args);
    args::parse(full).unwrap().overrides()
}

fn file(text: &str) -> FileConfig {
    FileConfig::parse(text).unwrap()
}

struct Row {
    name: &'static str,
    cli: &'static [&'static str],
    file: &'static str,
    listen: &'static str,
    endpoints: &'static [&'static str],
    display: &'static str,
}

#[test]
fn settings_take_flags_over_the_file_over_the_defaults() {
    let rows = [
        Row {
            name: "defaults",
            cli: &[],
            file: "",
            listen: DEFAULT_LISTEN,
            endpoints: &[],
            display: DEFAULT_NAME,
        },
        Row {
            name: "file only",
            cli: &[],
            file: "listen = \"0.0.0.0:9000\"\nendpoints = [\"wss://hn-code.example\"]\nname = \"box\"\n",
            listen: "0.0.0.0:9000",
            endpoints: &["wss://hn-code.example"],
            display: "box",
        },
        Row {
            name: "flags win",
            cli: &[
                "--listen",
                "127.0.0.1:1",
                "--endpoint",
                "ws://a:1,ws://b:2",
                "--name",
                "flag",
            ],
            file: "listen = \"0.0.0.0:9000\"\nendpoints = [\"wss://hn-code.example\"]\nname = \"box\"\n",
            listen: "127.0.0.1:1",
            endpoints: &["ws://a:1", "ws://b:2"],
            display: "flag",
        },
        Row {
            name: "mixed",
            cli: &[
                "--name",
                "flag",
                "--endpoint",
                "ws://a:1",
                "--endpoint",
                "ws://b:2",
            ],
            file: "listen = \"[::1]:7\"\n",
            listen: "[::1]:7",
            endpoints: &["ws://a:1", "ws://b:2"],
            display: "flag",
        },
        Row {
            name: "serve subcommand keeps global flags",
            cli: &["serve", "--listen", "127.0.0.1:2"],
            file: "",
            listen: "127.0.0.1:2",
            endpoints: &[],
            display: DEFAULT_NAME,
        },
    ];
    for row in rows {
        let settings = Settings::resolve(dir(), cli(row.cli), file(row.file))
            .unwrap_or_else(|error| panic!("{}: {error}", row.name));
        assert_eq!(
            settings.listen(),
            row.listen.parse::<SocketAddr>().unwrap(),
            "{}",
            row.name
        );
        let advertised = settings.advertised(settings.listen());
        if row.endpoints.is_empty() {
            let advertised = advertised.unwrap();
            assert!(
                advertised.iter().all(|url| url.starts_with("ws://")) && advertised.len() == 1,
                "{}",
                row.name
            );
        } else {
            assert_eq!(advertised.unwrap(), row.endpoints, "{}", row.name);
        }
        assert_eq!(settings.name().as_str(), row.display, "{}", row.name);
    }
}

#[test]
fn invalid_values_are_config_errors() {
    let long = "n".repeat(65);
    let rows: [(&str, &[&str], &str); 8] = [
        ("listen is a host name", &["--listen", "localhost:1"], ""),
        ("listen without a port", &["--listen", "127.0.0.1"], ""),
        ("file listen invalid", &[], "listen = \"nope\"\n"),
        ("endpoint scheme", &["--endpoint", "http://a:1"], ""),
        ("endpoint without host", &["--endpoint", "ws://"], ""),
        (
            "too many endpoints",
            &[
                "--endpoint",
                "ws://a,ws://b,ws://c,ws://d,ws://e,ws://f,ws://g,ws://h,ws://i",
            ],
            "",
        ),
        ("empty name", &["--name", ""], ""),
        ("long name", &["--name", long.as_str()], ""),
    ];
    for (name, flags, text) in rows {
        let error = Settings::resolve(dir(), cli(flags), file(text)).unwrap_err();
        assert!(matches!(error.kind(), ErrorKind::Config), "{name}: {error}");
    }
}

#[test]
fn endpoint_urls_are_structurally_validated() {
    for endpoint in [
        "ws://",
        "ws://host:bad",
        "ws://host:65536",
        "ws://host name",
        "ws://[::1",
        "ws://::1",
        "ws://[::1]oops",
        "ws://host/%zz",
    ] {
        let overrides = Overrides {
            endpoints: vec![endpoint.to_owned()],
            ..Overrides::default()
        };
        let error = Settings::resolve(dir(), overrides, FileConfig::default()).unwrap_err();
        assert!(
            matches!(error.kind(), ErrorKind::Config),
            "{endpoint}: {error}"
        );
    }
    for endpoint in [
        "ws://localhost",
        "wss://hn-code.example/ws",
        "ws://127.0.0.1:4321/path?query#fragment",
        "ws://[::1]:4321",
    ] {
        let overrides = Overrides {
            endpoints: vec![endpoint.to_owned()],
            ..Overrides::default()
        };
        Settings::resolve(dir(), overrides, FileConfig::default())
            .unwrap_or_else(|error| panic!("{endpoint}: {error}"));
    }
}

#[test]
fn invalid_config_files_are_rejected() {
    for text in [
        "listen = ",
        "unknown = 1\n",
        "listen = 4321\n",
        "endpoints = \"ws://a\"\n",
    ] {
        let error = FileConfig::parse(text).unwrap_err();
        assert!(matches!(error.kind(), ErrorKind::Config), "{text}: {error}");
    }
}

#[test]
fn advertised_endpoint_replaces_an_unspecified_address_with_loopback() {
    let settings = Settings::resolve(dir(), cli(&[]), FileConfig::default()).unwrap();
    let advertised = settings
        .advertised("0.0.0.0:4000".parse().unwrap())
        .unwrap();
    assert_eq!(advertised, ["ws://127.0.0.1:4000"]);
    let advertised = settings.advertised("[::]:4000".parse().unwrap()).unwrap();
    assert_eq!(advertised, ["ws://[::1]:4000"]);
    let error = settings
        .advertised("127.0.0.1:0".parse().unwrap())
        .unwrap_err();
    assert!(matches!(error.kind(), ErrorKind::Config), "{error}");
}

#[test]
fn data_dir_comes_from_flags_then_xdg_then_home_and_is_made_absolute() {
    let env = |vars: &'static [(&'static str, &'static str)]| {
        move |name: &str| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        }
    };
    let missing = PathBuf::from("/nonexistent/hn-code-master-test");
    let flagged = Overrides {
        data_dir: Some(missing.clone()),
        ..Overrides::default()
    };
    let settings = Settings::load(flagged, &env(&[("HOME", "/home/x")])).unwrap();
    assert_eq!(settings.data_dir(), missing);
    let settings = Settings::load(
        Overrides::default(),
        &env(&[("XDG_DATA_HOME", "/nonexistent/xdg"), ("HOME", "/home/x")]),
    )
    .unwrap();
    assert_eq!(
        settings.data_dir(),
        PathBuf::from("/nonexistent/xdg/hn-code/master")
    );
    let settings =
        Settings::load(Overrides::default(), &env(&[("HOME", "/nonexistent/h")])).unwrap();
    assert_eq!(
        settings.data_dir(),
        PathBuf::from("/nonexistent/h/.local/share/hn-code/master")
    );
    let error = Settings::load(Overrides::default(), &env(&[])).unwrap_err();
    assert!(matches!(error.kind(), ErrorKind::Config), "{error}");
    let relative = Overrides {
        data_dir: Some(PathBuf::from("relative/dir")),
        ..Overrides::default()
    };
    let settings = Settings::load(relative, &env(&[])).unwrap();
    assert!(settings.data_dir().is_absolute());
}

#[test]
fn invite_output_treats_a_closed_pipe_as_success() {
    struct ClosedPipe;

    impl Write for ClosedPipe {
        fn write(&mut self, _bytes: &[u8]) -> io::Result<usize> {
            Err(io::Error::from(io::ErrorKind::BrokenPipe))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    args::write_invite_to(ClosedPipe, "hn-code://pair").unwrap();
}

#[test]
fn invite_arguments_parse_label_and_ttl() {
    let cli = args::parse([
        "hn-code-master",
        "invite",
        "--label",
        "phone",
        "--ttl",
        "120",
    ])
    .unwrap();
    match cli.command {
        Some(args::Command::Invite(invite)) => {
            assert_eq!(invite.label, "phone");
            assert_eq!(invite.ttl.as_secs(), 120);
        }
        other => panic!("not an invite: {other:?}"),
    }
    let error = args::parse(["hn-code-master", "invite", "--ttl", "soon"]).unwrap_err();
    assert_eq!(error.kind(), clap::error::ErrorKind::ValueValidation);
}
