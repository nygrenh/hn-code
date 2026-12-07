//! Every kind round-trips through a postcard frame.
use std::collections::BTreeSet;

use hn_code_codec_postcard::PostcardCodec;
use hn_code_protocol::*;

use crate::common::{C2S, S2C, all_bodies, context_for, frame_fault, is_bootstrap, raw_frame};
use crate::samples::{hello, reject, welcome};

#[test]
fn every_non_bootstrap_kind_round_trips_through_a_postcard_frame() {
    let codec = PostcardCodec;
    let parts = FrameHeaderParts {
        flags: FrameFlags::MUST_UNDERSTAND,
        corr: Corr(7),
        sub: SubId(11),
    };
    for (index, body) in all_bodies().into_iter().enumerate() {
        if is_bootstrap(body.kind()) {
            continue;
        }
        let frame = codec.encode(parts, &body, MAX_BODY).expect("encode");
        let expected_body = serde_base::encode(&body).expect("postcard");
        assert_eq!(&frame.as_slice()[HEADER_LEN..], expected_body.as_slice());
        let expected = all_bodies().swap_remove(index);
        match codec.decode(frame.as_slice(), context_for(&body)) {
            Ok(Decoded::Known { header, body }) => {
                assert_eq!(header.kind, expected.kind());
                assert_eq!(header.flags, FrameFlags::MUST_UNDERSTAND);
                assert_eq!(header.corr, Corr(7));
                assert_eq!(header.sub, SubId(11));
                assert_eq!(header.len as usize, expected_body.len());
                assert_eq!(body, expected);
            }
            other => panic!("{:?} did not round-trip: {other:?}", expected.kind()),
        }
    }
}

#[test]
fn samples_cover_every_registered_non_bootstrap_kind_and_direction() {
    let covered: BTreeSet<(u16, bool)> = all_bodies()
        .iter()
        .map(|body| {
            (
                body.kind().get(),
                body.direction() == Direction::ClientToServer,
            )
        })
        .collect();
    for info in KINDS {
        if info.class == KindClass::Bootstrap {
            continue;
        }
        for (direction, is_c2s) in [
            (Direction::ClientToServer, true),
            (Direction::ServerToClient, false),
        ] {
            if info.direction.allows(direction) {
                assert!(
                    covered.contains(&(info.kind.get(), is_c2s)),
                    "no sample for {:?} {direction:?}",
                    info.kind
                );
            }
        }
    }
}

#[test]
fn bootstrap_kinds_are_refused_by_the_postcard_encoder() {
    let bodies = [
        Body::from(ClientBody::from(hello())),
        Body::from(ServerBody::from(welcome())),
        Body::from(ServerBody::from(reject())),
    ];
    for body in bodies {
        let error = PostcardCodec
            .encode(FrameHeaderParts::default(), &body, MAX_BODY)
            .expect_err("bootstrap is json only");
        assert_eq!(error.kind(), ErrorKind::Encode, "{:?}", body.kind());
    }
}

#[test]
fn bootstrap_kinds_in_a_postcard_frame_are_unexpected_kinds() {
    let hello = serde_base::encode(&hello()).expect("postcard");
    let frame = raw_frame(0, Kind::HELLO, 1, &hello);
    assert_eq!(
        frame_fault(&frame, C2S),
        InvalidFrameReason::UNEXPECTED_KIND
    );
    let reject = serde_base::encode(&reject()).expect("postcard");
    let frame = raw_frame(0, Kind::REJECT, 0, &reject);
    assert_eq!(
        frame_fault(&frame, S2C),
        InvalidFrameReason::UNEXPECTED_KIND
    );
}
