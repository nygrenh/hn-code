#![forbid(unsafe_code)]

use std::{future::Future, pin::Pin};

pub type BoxError = Box<dyn std::error::Error + Send + Sync + 'static>;
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub mod prelude {
    pub use crate::{BoxError, BoxFuture};
}

pub mod re_exports {
    pub use crate::{BoxError, BoxFuture};
}
