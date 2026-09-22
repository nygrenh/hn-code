//! Tau's master backend process.
//!
//! The backend reads these process-local settings; it never forwards them to
//! clients or includes them in protocol errors:
//!
//! - Without `TAU_MODEL_CONFIG`, `TAU_OPENAI_API_KEY` and `TAU_OPENAI_MODEL`
//!   define the legacy implicit `default` profile.
//! - `TAU_MODEL_CONFIG`, when set, names a TOML registry with a
//!   `default_profile` and `[profiles.<alias>]` tables. Each table sets
//!   `provider = "openai-compatible"|"openrouter"`, `model`, and
//!   `api_key_env`; OpenAI-compatible entries may also set `base_url`.
//!   Credentials remain in their named environment variables and are never
//!   exposed to clients. An absent durable selection uses `default_profile`.
//! - `TAU_OPENAI_BASE_URL` is optional and defaults to the official OpenAI
//!   endpoint.
//! - `TAU_OPENAI_TIMEOUT_MS` is optional, defaults to 30,000 milliseconds,
//!   and must be an integer from 1 through 120,000.
//! - `TAU_OPENAI_BASE_URL`, when set, must be an HTTP(S) URL without
//!   credentials, a query, or a fragment.
//!
//! OpenAI settings are validated before the listener is bound. Other process
//! settings select the session database (`TAU_SESSION_DATABASE`), listener
//! address (`TAU_MASTER_ADDRESS`), credential backend
//! (`TAU_KEY_STORE_BACKEND=native|filesystem`), filesystem credential path
//! (`TAU_KEY_STORE`), and optional 64-character hexadecimal pairing code
//! (`TAU_PAIRING_CODE`). Linux defaults to the private filesystem adapter at
//! `.tau/keys`; macOS defaults to its native credential store. Setting
//! `TAU_KEY_STORE` without a backend explicitly selects the filesystem
//! adapter for compatibility. Native selection and a filesystem path conflict,
//! and an unavailable native adapter is an error rather than a silent
//! fallback. The client must receive the master's 32-byte public key out of
//! band before first pairing and configure it as `TAU_MASTER_STATIC_KEY`.

#![forbid(unsafe_code)]

use observe_base::tracing::error;

fn main() -> std::process::ExitCode {
    process_base::init_tracing(0);
    let result = run();
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(startup_error) => {
            error!(error = %startup_error.message(), "master exited with a startup error");
            process_base::report_error(&startup_error);
            std::process::ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), master::Error> {
    let runtime = runtime_base::tokio::runtime::Runtime::new().map_err(master::startup_error)?;
    runtime.block_on(async {
        let database_url = std::env::var("TAU_SESSION_DATABASE")
            .unwrap_or_else(|_| "sqlite://tau-session.db".to_owned());
        let address =
            std::env::var("TAU_MASTER_ADDRESS").unwrap_or_else(|_| "127.0.0.1:4321".to_owned());
        master::run_master(&database_url, &address).await
    })
}
