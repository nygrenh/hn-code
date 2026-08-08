#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    session_sqlite_err {
        Database,
        NotFound,
        InvalidData,
        Conflict
    }
);

pub mod migration;
pub mod repository;
pub mod rows;

pub use repository::SqliteSessionRepository;

pub mod prelude {
    pub use crate::{Error, ErrorKind, SqliteSessionRepository};
}

pub mod re_exports {
    pub use storage_base::SqlitePool;
}

#[cfg(test)]
mod tests;
