use hn_code_protocol::*;

use crate::bodies::client_bodies;
use crate::common::{PostcardCodec, json_body, postcard_body};
use crate::samples::{hello, model_page, reject, welcome};
use crate::server_bodies::server_bodies;

fn all_bodies() -> Vec<Body> {
    client_bodies()
        .into_iter()
        .map(Body::from)
        .chain(server_bodies().into_iter().map(Body::from))
        .collect()
}

fn fit(kind: Kind) -> FrameFit {
    kind.info().map(|info| info.fit).expect("registered kind")
}

#[test]
fn every_maximal_body_passes_validate() {
    for body in all_bodies() {
        if let Err(error) = body.validate() {
            panic!("{:?} rejected: {:?}", body.kind(), error.kind());
        }
    }
}

#[test]
fn maximal_instance_of_every_kind_fits_max_body_under_postcard() {
    // Bounded kinds are built with every list full; Encoded kinds with one
    // maximal entry, which the sender's packing must always admit.
    for body in all_bodies() {
        let len = postcard_body(&body).len();
        assert!(
            len <= MAX_BODY,
            "{:?} ({:?}) encodes to {len} > {MAX_BODY}",
            body.kind(),
            fit(body.kind())
        );
    }
}

#[test]
fn bootstrap_maximal_bodies_fit_their_json_caps() {
    let hello = serde_json::to_vec(&hello()).expect("json");
    let welcome = serde_json::to_vec(&welcome()).expect("json");
    let reject = serde_json::to_vec(&reject()).expect("json");
    assert!(hello.len() <= MAX_HELLO, "hello {}", hello.len());
    assert!(welcome.len() <= MAX_WELCOME, "welcome {}", welcome.len());
    assert!(reject.len() <= MAX_WELCOME, "reject {}", reject.len());
}

#[test]
fn every_body_round_trips_through_a_postcard_frame() {
    let codec = PostcardCodec;
    for (index, body) in all_bodies().into_iter().enumerate() {
        let parts = FrameHeaderParts {
            flags: FrameFlags::empty(),
            corr: Corr(7),
            sub: SubId(0),
        };
        let frame = codec.encode(parts, &body, MAX_BODY).expect("encode");
        let context = DecodeContext {
            direction: body.direction(),
            max_body: MAX_BODY,
        };
        let expected = all_bodies().swap_remove(index);
        match codec.decode(frame.as_slice(), context).expect("header") {
            Decoded::Known { header, body } => {
                assert_eq!(header.kind, expected.kind());
                assert_eq!(header.corr, Corr(7));
                assert_eq!(body, expected);
            }
            other => panic!("{:?} did not round-trip: {other:?}", expected.kind()),
        }
    }
}

#[test]
fn every_body_decodes_identically_from_json_and_postcard() {
    for (index, body) in all_bodies().into_iter().enumerate() {
        let json = json_body(&body);
        let mut deserializer = serde_json::Deserializer::from_slice(&json);
        let decoded = Body::deserialize_kind(body.kind(), body.direction(), &mut deserializer)
            .expect("json decodes")
            .expect("known kind");
        deserializer.end().expect("no trailing json");
        let postcard = postcard_body(&body);
        let from_postcard: Body = postcard_decode(&body, &postcard);
        assert_eq!(decoded, from_postcard, "kind {:?}", body.kind());
        assert_eq!(decoded, all_bodies().swap_remove(index));
    }
}

#[test]
fn full_model_page_of_maximal_entries_fits_one_frame_in_both_codecs() {
    // ASCII strings at their caps; escape-heavy JSON is packed by the sender.
    let body = Body::from(ServerBody::from(model_page()));
    body.validate().expect("maximal page is valid");
    let postcard = postcard_body(&body).len();
    let json = json_body(&body).len();
    println!("model page: postcard {postcard}, json {json}");
    assert!(postcard <= MAX_BODY, "postcard {postcard} > {MAX_BODY}");
    assert!(json <= MAX_BODY, "json {json} > {MAX_BODY}");
}

fn postcard_decode(body: &Body, bytes: &[u8]) -> Body {
    let mut deserializer = postcard::Deserializer::from_bytes(bytes);
    Body::deserialize_kind(body.kind(), body.direction(), &mut deserializer)
        .expect("postcard decodes")
        .expect("known kind")
}
