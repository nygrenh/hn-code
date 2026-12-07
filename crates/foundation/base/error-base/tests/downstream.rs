use std::error::Error as _;

pub type UpwardType = u16;

mod generated {
    pub type RelativeType = u8;
    pub type GenericType<T> = Option<T>;

    hn_code_error_base::define_error! {
        DownstreamError,
        DownstreamKind,
        downstream_err {
            Primitive(u32),
            Reference(&'static str),
            Relative(RelativeType),
            Absolute(::std::string::String),
            Upward(super::UpwardType),
            Generic(GenericType<RelativeType>),
        }
    }

    pub fn make_error() -> DownstreamError {
        downstream_err!(Generic(Some(7_u8)), "downstream message")
    }

    pub fn make_type_fragment_errors() -> [DownstreamError; 6] {
        [
            downstream_err!(Primitive(1), "primitive"),
            downstream_err!(Reference("reference"), "reference"),
            downstream_err!(Relative(2), "relative"),
            downstream_err!(Absolute("absolute".to_owned()), "absolute"),
            downstream_err!(Upward(3), "upward"),
            downstream_err!(Generic(Some(4_u8)), "generic"),
        ]
    }

    pub fn make_error_with_source() -> DownstreamError {
        downstream_err!(Primitive(7), "outer", std::io::Error::other("inner"))
    }
}

#[test]
fn exported_generator_is_hygienic_from_a_downstream_crate() {
    let error = generated::make_error();

    assert_eq!(error.to_string(), "downstream message");
    assert_eq!(error.message(), "downstream message");
    assert_eq!(error.kind(), generated::DownstreamKind::Generic(Some(7)));
}

#[test]
fn downstream_macro_supports_all_type_fragment_paths() {
    let errors = generated::make_type_fragment_errors();

    assert_eq!(errors[0].kind(), generated::DownstreamKind::Primitive(1));
    assert_eq!(
        errors[1].kind(),
        generated::DownstreamKind::Reference("reference")
    );
    assert_eq!(errors[2].kind(), generated::DownstreamKind::Relative(2));
    assert_eq!(
        errors[3].kind(),
        generated::DownstreamKind::Absolute("absolute".to_owned())
    );
    assert_eq!(errors[4].kind(), generated::DownstreamKind::Upward(3));
    assert_eq!(
        errors[5].kind(),
        generated::DownstreamKind::Generic(Some(4_u8))
    );
}

#[test]
fn downstream_error_preserves_source_and_thread_safety() {
    fn assert_send_sync<T: Send + Sync>() {}

    assert_send_sync::<generated::DownstreamError>();
    assert_send_sync::<generated::DownstreamKind>();

    let error = generated::make_error_with_source();
    assert_eq!(error.to_string(), "outer");
    assert_eq!(error.source().expect("source").to_string(), "inner");

    let nested = generated::DownstreamError::new_with_source(
        generated::DownstreamKind::Reference("outer"),
        "outer message",
        Some(error.into_source()),
    );
    assert_eq!(nested.to_string(), "outer message");
    assert_eq!(nested.source().expect("nested source").to_string(), "outer");
}
