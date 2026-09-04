#![expect(
    unused_imports,
    reason = "migration helpers are selected by enabled database features"
)]
use crate::prelude::*;

pub(crate) fn migrator() -> sqlx::migrate::Migrator {
    use std::borrow::Cow;

    sqlx::migrate::Migrator {
        migrations: Cow::Owned(vec![
            sqlx::migrate::Migration::new(
                1,
                Cow::Borrowed("initial"),
                sqlx::migrate::MigrationType::Simple,
                Cow::Borrowed(include_str!("../../migrations/0001_initial.sql")),
                false,
            ),
            sqlx::migrate::Migration::new(
                2,
                Cow::Borrowed("event_time_index"),
                sqlx::migrate::MigrationType::Simple,
                Cow::Borrowed(include_str!("../../migrations/0002_event_time_index.sql")),
                false,
            ),
            sqlx::migrate::Migration::new(
                3,
                Cow::Borrowed("command_idempotency"),
                sqlx::migrate::MigrationType::Simple,
                Cow::Borrowed(include_str!(
                    "../../migrations/0003_command_idempotency.sql"
                )),
                false,
            ),
            sqlx::migrate::Migration::new(
                4,
                Cow::Borrowed("data_constraints"),
                sqlx::migrate::MigrationType::Simple,
                Cow::Borrowed(include_str!("../../migrations/0004_data_constraints.sql")),
                false,
            ),
            sqlx::migrate::Migration::new(
                5,
                Cow::Borrowed("positive_event_sequence"),
                sqlx::migrate::MigrationType::Simple,
                Cow::Borrowed(include_str!(
                    "../../migrations/0005_positive_event_sequence.sql"
                )),
                false,
            ),
            sqlx::migrate::Migration::new(
                6,
                Cow::Borrowed("session_creation_idempotency"),
                sqlx::migrate::MigrationType::Simple,
                Cow::Borrowed(include_str!(
                    "../../migrations/0006_session_creation_idempotency.sql"
                )),
                false,
            ),
            sqlx::migrate::Migration::new(
                7,
                Cow::Borrowed("multi_session"),
                sqlx::migrate::MigrationType::Simple,
                Cow::Borrowed(include_str!("../../migrations/0007_multi_session.sql")),
                false,
            ),
            sqlx::migrate::Migration::new(
                8,
                Cow::Borrowed("execution_attempt_reservations"),
                sqlx::migrate::MigrationType::Simple,
                Cow::Borrowed(include_str!(
                    "../../migrations/0008_execution_attempt_reservations.sql"
                )),
                false,
            ),
        ]),
        ..sqlx::migrate::Migrator::DEFAULT
    }
}
