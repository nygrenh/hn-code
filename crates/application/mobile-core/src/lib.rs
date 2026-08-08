#![forbid(unsafe_code)]

error_base::define_error!(Error, ErrorKind, mobile_core_err { Internal });

pub mod prelude {
    pub use crate::{Error, ErrorKind};
}

pub mod re_exports {}
