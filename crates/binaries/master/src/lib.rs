#![forbid(unsafe_code)]

use master_services::MasterService;
use session_sqlite::SqliteSessionRepository;

error_base::define_error!(Error, ErrorKind { Startup });

pub async fn open_master(
    database_url: &str,
) -> Result<MasterService<SqliteSessionRepository>, Error> {
    let repository = SqliteSessionRepository::connect(database_url)
        .await
        .map_err(|error| {
            Error::new_with_source(
                ErrorKind::Startup,
                "failed to initialize the session repository",
                Some(error.into_source()),
            )
        })?;
    Ok(MasterService::new(repository))
}

pub mod prelude {
    pub use crate::{Error, ErrorKind, open_master};
}

pub mod re_exports {
    pub use master_services::MasterService;
    pub use session_sqlite::SqliteSessionRepository;
}
