#![forbid(unsafe_code)]

error_base::define_error!(Error, ErrorKind, blobs_fs_err { Internal });

pub mod prelude {
    pub use crate::{Error, ErrorKind};
}

pub mod re_exports {}
