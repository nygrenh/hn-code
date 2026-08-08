#![forbid(unsafe_code)]

pub use serde_base::re_exports as serde_re_exports;
pub use serde_json;

pub mod prelude {
    pub use serde_base::prelude::*;
    pub use serde_json::{Value, from_slice, to_vec};
}

pub mod re_exports {
    pub use serde_json;
}
