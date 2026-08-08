#![forbid(unsafe_code)]

pub use serde;
pub use serde::{Deserialize, Serialize};

pub mod prelude {
    pub use serde::{Deserialize, Serialize};
}

pub mod re_exports {
    pub use serde;
    pub use serde::{Deserialize, Serialize};
}
