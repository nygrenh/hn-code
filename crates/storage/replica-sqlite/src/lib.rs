#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    replica_sqlite_err {
        Database,
        InvalidData,
        Conflict
    }
);

pub mod migration;
pub mod repository;
pub mod rows;

pub use repository::SqliteReplicaStore;

pub mod prelude {
    pub use crate::{Error, ErrorKind, SqliteReplicaStore};
}

pub mod re_exports {
    pub use storage_base::SqlitePool;
}

#[cfg(test)]
mod tests;
