#![forbid(unsafe_code)]

pub use sha2;
pub type Digest = [u8; 32];

pub mod prelude {
    pub use crate::Digest;
    pub use sha2::{Digest as Sha2Digest, Sha256};
}

pub mod re_exports {
    pub use sha2::{Digest as Sha2Digest, Sha256};
}
