//! Generators of the raw constraint tests.

/// Generates a row struct whose `insert` binds every field to one checked statement.
macro_rules! table_row {
    ($name:ident, $sql:literal, { $($field:ident : $ty:ty),+ $(,)? }) => {
        #[derive(Clone)]
        struct $name { $($field: $ty),+ }

        impl $name {
            async fn insert(&self, conn: &mut SqliteConnection) -> Result<(), sqlx::Error> {
                sqlx::query!($sql, $(self.$field),+)
                    .execute(&mut *conn)
                    .await
                    .map(drop)
            }
        }
    };
}

/// Checks that the base row inserts, then that each changed row breaks a CHECK.
macro_rules! assert_violations {
    ($db:expr, $base:expr, [ $( $case:literal => |$row:ident| $change:expr ),+ $(,)? ]) => {{
        let base = $base;
        let mut tx = $crate::schema_log::begin_deferred($db).await;
        base.insert(&mut tx).await.expect("the base row must insert");
        tx.rollback().await.expect("rollback");
        let mut tx = $crate::schema_log::begin_deferred($db).await;
        $(
            let mut $row = base.clone();
            $change;
            $crate::schema_log::assert_code(
                $row.insert(&mut tx).await,
                $crate::schema_log::CONSTRAINT_CHECK,
                $case,
            );
        )+
        tx.rollback().await.expect("rollback");
    }};
}

/// Checks that each changed row still inserts, on its own.
macro_rules! assert_accepted {
    ($db:expr, $base:expr, [ $( $case:literal => |$row:ident| $change:expr ),+ $(,)? ]) => {{
        let base = $base;
        $(
            let mut tx = $crate::schema_log::begin_deferred($db).await;
            let mut $row = base.clone();
            $change;
            $row.insert(&mut tx).await.expect($case);
            tx.rollback().await.expect("rollback");
        )+
    }};
}
