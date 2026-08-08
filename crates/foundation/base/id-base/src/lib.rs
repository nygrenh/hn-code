#![forbid(unsafe_code)]

pub use uuid;
pub type Id = uuid::Uuid;

pub mod prelude {
    pub use crate::Id;
    pub use uuid::Uuid;
}

pub mod re_exports {
    pub use uuid::Uuid;
}
