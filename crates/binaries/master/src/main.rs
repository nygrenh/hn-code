#![forbid(unsafe_code)]

fn main() -> Result<(), master::Error> {
    let runtime = process_base::runtime_base::tokio::runtime::Runtime::new().map_err(|error| {
        master::Error::new_with_source(
            master::ErrorKind::Startup,
            "failed to start the Tokio runtime",
            Some(Box::new(error)),
        )
    })?;
    runtime.block_on(async {
        let database_url =
            std::env::var("TAU_SESSION_DATABASE").unwrap_or_else(|_| "sqlite::memory:".to_owned());
        let _master = master::open_master(&database_url).await?;
        Ok(())
    })
}
