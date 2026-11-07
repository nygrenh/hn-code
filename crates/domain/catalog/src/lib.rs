//! Master catalog domain types (placeholder until the catalog rewrite).
//!
//! Domain identifiers are opaque semantic newtypes. Persistence rows and
//! protocol DTOs keep their raw representations and convert explicitly at
//! their owning boundaries.
//!
//! ```
//! use tau_catalog::ProjectId;
//!
//! let project = ProjectId::random().unwrap();
//! assert_eq!(project, ProjectId::from_bytes(project.into_bytes()));
//! ```
#![forbid(unsafe_code)]

error_base::define_error!(
    Error,
    ErrorKind,
    #[expect(
        unused_macros,
        reason = "the required crate-local error constructor is reserved for future fallible APIs"
    )]
    catalog_err { InvalidProject }
);

pub use id_base::ProjectId;

pub mod prelude;
pub mod re_exports;
