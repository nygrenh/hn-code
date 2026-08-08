#![forbid(unsafe_code)]

error_base::define_error!(Error, ErrorKind, worktree_git_err { Internal });

pub mod prelude {
    pub use crate::{Error, ErrorKind};
}

pub mod re_exports {}
