#![forbid(unsafe_code)]

pub use serde_json;

pub mod prelude {
    pub use serde_base::{Deserialize, Serialize};
    pub use serde_json::{Value, from_slice, to_vec};
}

pub mod re_exports {
    pub use serde_base::serde;
    pub use serde_base::{Deserialize, Serialize};
    pub use serde_json;
}
