//! Secrets are read from stdin only and never appear in `Debug` output.
use crate::prelude::*;

use std::io::Cursor;

use client_state::view::{Mutation, ProfileParams, ProviderView, SecretBytes};

use crate::invite;
use crate::secret::read_line;

const CODE: &str = "5ec2e75ec2e75ec2e75ec2e75ec2e75e";
const KEY: &str = "0202020202020202020202020202020202020202020202020202020202020202";

#[test]
fn piped_secret_is_one_line_without_its_ending() {
    let input = read_line(&mut Cursor::new(b"sk-live-123\r\nnext line".to_vec())).unwrap();
    assert_eq!(input.as_str().unwrap(), "sk-live-123");
    assert_eq!(input.take(), b"sk-live-123");
    let unterminated = read_line(&mut Cursor::new(b"sk-tail".to_vec())).unwrap();
    assert_eq!(unterminated.as_str().unwrap(), "sk-tail");
}

#[test]
fn empty_or_oversized_input_is_refused() {
    let empty = read_line(&mut Cursor::new(Vec::new())).unwrap_err();
    assert_eq!(empty.kind(), ErrorKind::Usage);
    let long = read_line(&mut Cursor::new(vec![b'a'; 9_000])).unwrap_err();
    assert_eq!(long.kind(), ErrorKind::Usage);
    assert!(!long.message().contains("aaaa"));
}

#[test]
fn debug_output_never_shows_secrets() {
    let input = read_line(&mut Cursor::new(b"sk-live-123\n".to_vec())).unwrap();
    assert!(!format!("{input:?}").contains("sk-live"));
    let profile = Mutation::AddProfile {
        master: client_runtime::MasterKey::from_bytes([2; 32]).master_id(),
        name: String::from("p"),
        provider: ProviderView::OpenAi,
        model: String::from("gpt"),
        base_url: None,
        params: ProfileParams::default(),
        secret: Some(SecretBytes::new(input.take())),
    };
    assert!(!format!("{profile:?}").contains("sk-live"));
    let uri = format!(
        "hn-code://pair?key={KEY}&invite=00000000-0000-4000-8000-0000000000aa&code={CODE}&endpoint=ws://a"
    );
    let invite = invite::from_uri(&uri).unwrap();
    assert!(!format!("{invite:?}").contains(CODE));
    let runtime_invite = invite::into_invite(&invite, None, String::from("laptop"));
    let debug = format!("{runtime_invite:?}");
    assert!(
        !debug.contains(CODE) && !debug.contains("5ec2e7"),
        "{debug}"
    );
}
