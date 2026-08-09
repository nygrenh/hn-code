//! Shared domain identifiers and domain-level error vocabulary.
//!
//! Domain identifiers are opaque semantic newtypes. Persistence rows and
//! protocol DTOs keep their raw representations and convert explicitly at
//! their owning boundaries.
//!
//! ```
//! use tau_domain::ProjectId;
//!
//! let project = ProjectId::new();
//! assert_eq!(project, ProjectId::from_uuid(project.into_uuid()));
//! ```
#![forbid(unsafe_code)]

error_base::define_error!(Error, ErrorKind, domain_err { InvalidProject });

pub use id_base::ProjectId;

/// Common domain imports.
pub mod prelude {
    pub use crate::{Error, ErrorKind, ProjectId};
}

/// Explicit domain boundary exports. Raw UUIDs are intentionally not
/// re-exported from this facade.
pub mod re_exports {
    pub use crate::ProjectId;
}
