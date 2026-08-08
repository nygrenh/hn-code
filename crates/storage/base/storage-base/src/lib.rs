#![forbid(unsafe_code)]

pub use sqlx;
pub type SqlitePool = sqlx::SqlitePool;

pub mod prelude {
    pub use crate::SqlitePool;
    pub use sqlx::{Acquire, Executor, Row};
}

pub mod re_exports {
    pub use sqlx;
}
