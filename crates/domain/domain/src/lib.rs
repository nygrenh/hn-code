#![forbid(unsafe_code)]

use id_base::Id;

error_base::define_error!(Error, ErrorKind, domain_err { InvalidProject });

pub type ProjectId = Id;

pub mod prelude {
    pub use crate::{Error, ErrorKind, ProjectId};
}

pub mod re_exports {
    pub use id_base::Id;
}
