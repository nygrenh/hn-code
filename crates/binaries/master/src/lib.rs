#![forbid(unsafe_code)]

use master_services::MasterService;
use session_sqlite::SqliteSessionRepository;

error_base::define_error!(Error, ErrorKind, master_err { Startup });

pub async fn open_master(
    database_url: &str,
) -> Result<MasterService<SqliteSessionRepository>, Error> {
    let repository = SqliteSessionRepository::connect(database_url)
        .await
        .map_err(|error| {
            master_err!(
                Startup,
                "failed to initialize the session repository",
                error,
            )
        })?;
    Ok(MasterService::new(repository))
}

pub fn startup_error(error: impl std::error::Error + Send + Sync + 'static) -> Error {
    master_err!(Startup, "failed to start or initialize the master", error)
}

pub mod prelude {
    pub use crate::{Error, ErrorKind, open_master};
}

pub mod re_exports {
    pub use master_services::MasterService;
    pub use session_sqlite::SqliteSessionRepository;
}
