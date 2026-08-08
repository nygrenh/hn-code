#![forbid(unsafe_code)]

fn main() -> Result<(), master::Error> {
    let runtime = process_base::runtime_base::tokio::runtime::Runtime::new()
        .map_err(master::startup_error)?;
    runtime.block_on(async {
        let database_url = std::env::var("TAU_SESSION_DATABASE")
            .unwrap_or_else(|_| "sqlite::tau-session.db".to_owned());
        let address =
            std::env::var("TAU_MASTER_ADDRESS").unwrap_or_else(|_| "127.0.0.1:4321".to_owned());
        master::run_master(&database_url, &address).await
    })
}
