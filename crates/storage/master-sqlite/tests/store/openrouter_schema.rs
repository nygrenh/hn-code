//! One violating insert per CHECK of the OpenRouter settings tables.
use catalog::{
    Actor, AddProfile, MasterStore, ModelName, OpenRouterSettings, ProfileName, ProfileParams,
    SecretState,
};
use id_base::ProfileId;
use sqlx::SqliteConnection;
use storage_base::SqliteDb;

use crate::support::{Fixture, at};

const SQLITE_CONSTRAINT_CHECK: &str = "275";
const SQLITE_CONSTRAINT_UNIQUE: &str = "2067";

/// A named change that must make a base row violate one CHECK.
type Case<Row> = (&'static str, fn(&mut Row));

#[derive(Clone)]
struct SettingsRow {
    id: Vec<u8>,
    kind: String,
    allow_fallbacks: String,
    require_parameters: String,
    data_collection: String,
    zdr: String,
    sort_by: Option<String>,
    sort_partition: Option<String>,
    prompt: Option<i64>,
    completion: Option<i64>,
    throughput: Option<i64>,
    latency: Option<i64>,
}

#[derive(Clone)]
struct ListRow {
    id: Vec<u8>,
    list: String,
    position: i64,
    value: String,
}

impl SettingsRow {
    fn base() -> Self {
        Self {
            id: vec![2; 16],
            kind: "openrouter".to_owned(),
            allow_fallbacks: "default".to_owned(),
            require_parameters: "default".to_owned(),
            data_collection: "default".to_owned(),
            zdr: "default".to_owned(),
            sort_by: Some("price".to_owned()),
            sort_partition: Some("model".to_owned()),
            prompt: Some(0),
            completion: None,
            throughput: Some(1),
            latency: Some(1),
        }
    }

    async fn insert(&self, conn: &mut SqliteConnection) -> Result<(), sqlx::Error> {
        sqlx::query!(
            "INSERT INTO openrouter_profiles (profile_id, provider_kind, allow_fallbacks,
                require_parameters, data_collection, zdr, sort_by, sort_partition,
                max_price_prompt, max_price_completion, preferred_min_throughput,
                preferred_max_latency)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            self.id,
            self.kind,
            self.allow_fallbacks,
            self.require_parameters,
            self.data_collection,
            self.zdr,
            self.sort_by,
            self.sort_partition,
            self.prompt,
            self.completion,
            self.throughput,
            self.latency,
        )
        .execute(conn)
        .await
        .map(|_| ())
    }
}

impl ListRow {
    fn base(value: &str) -> Self {
        Self {
            id: vec![1; 16],
            list: "order".to_owned(),
            position: 0,
            value: value.to_owned(),
        }
    }

    async fn insert_slug(&self, conn: &mut SqliteConnection) -> Result<(), sqlx::Error> {
        sqlx::query!(
            "INSERT INTO openrouter_profile_slugs (profile_id, list, position, slug)
             VALUES (?1, ?2, ?3, ?4)",
            self.id,
            self.list,
            self.position,
            self.value,
        )
        .execute(conn)
        .await
        .map(|_| ())
    }

    async fn insert_quantization(&self, conn: &mut SqliteConnection) -> Result<(), sqlx::Error> {
        sqlx::query!(
            "INSERT INTO openrouter_profile_quantizations (profile_id, position, quantization)
             VALUES (?1, ?2, ?3)",
            self.id,
            self.position,
            self.value,
        )
        .execute(conn)
        .await
        .map(|_| ())
    }

    async fn insert_fallback(&self, conn: &mut SqliteConnection) -> Result<(), sqlx::Error> {
        sqlx::query!(
            "INSERT INTO openrouter_fallback_models (profile_id, position, model)
             VALUES (?1, ?2, ?3)",
            self.id,
            self.position,
            self.value,
        )
        .execute(conn)
        .await
        .map(|_| ())
    }
}

/// Profile 1 has default settings; profile 2 is an OpenRouter profile without them.
async fn fixture() -> (Fixture, SqliteDb) {
    let fixture = Fixture::new().await;
    for n in [1, 2] {
        fixture
            .store
            .add_profile(
                AddProfile {
                    profile_id: ProfileId::from_bytes([n; 16]),
                    name: ProfileName::try_from(format!("router {n}")).expect("name"),
                    provider: OpenRouterSettings::default().into(),
                    model: ModelName::try_from("anthropic/claude").expect("model"),
                    base_url: None,
                    params: ProfileParams::default(),
                    secret: SecretState::None,
                    by: Actor::Master,
                    at: at(0),
                },
                fixture.write(),
            )
            .await
            .expect("add");
    }
    let raw = fixture.raw().await;
    let id = vec![2_u8; 16];
    sqlx::query!("DELETE FROM openrouter_profiles WHERE profile_id = ?1", id)
        .execute(raw.pool())
        .await
        .expect("drop settings of profile 2");
    (fixture, raw)
}

#[track_caller]
fn assert_code(result: Result<(), sqlx::Error>, code: &str, case: &str) {
    match result {
        Ok(()) => panic!("{case}: the insert must be refused"),
        Err(sqlx::Error::Database(database)) => assert_eq!(
            database.code().as_deref(),
            Some(code),
            "{case}: {}",
            database.message()
        ),
        Err(other) => panic!("{case}: unexpected error {other:?}"),
    }
}

#[tokio::test]
async fn settings_checks_refuse_each_violation() {
    let (_fixture, raw) = fixture().await;
    let mut tx = raw.pool().begin().await.expect("begin");
    SettingsRow::base()
        .insert(&mut tx)
        .await
        .expect("the base row must insert");
    tx.rollback().await.expect("rollback");
    let mut conn = raw.pool().acquire().await.expect("connection");
    let cases: [Case<SettingsRow>; 13] = [
        ("kind", |row| row.kind = "openai".to_owned()),
        ("allow_fallbacks", |row| {
            row.allow_fallbacks = "maybe".to_owned()
        }),
        ("require_parameters", |row| {
            row.require_parameters = "deny".to_owned()
        }),
        ("data_collection", |row| {
            row.data_collection = "maybe".to_owned()
        }),
        ("zdr", |row| row.zdr = "allow".to_owned()),
        ("sort_by", |row| row.sort_by = Some("speed".to_owned())),
        ("sort_partition", |row| {
            row.sort_partition = Some("all".to_owned())
        }),
        ("sort without partition", |row| row.sort_partition = None),
        ("negative prompt price", |row| row.prompt = Some(-1)),
        ("negative completion price", |row| row.completion = Some(-1)),
        ("throughput below", |row| row.throughput = Some(0)),
        ("throughput above", |row| row.throughput = Some(1_000_001)),
        ("latency above", |row| row.latency = Some(3_600_001)),
    ];
    for (case, change) in cases {
        let mut row = SettingsRow::base();
        change(&mut row);
        assert_code(row.insert(&mut conn).await, SQLITE_CONSTRAINT_CHECK, case);
    }
}

#[tokio::test]
async fn list_checks_refuse_each_violation() {
    let (_fixture, raw) = fixture().await;
    let mut conn = raw.pool().acquire().await.expect("connection");
    let slug_cases: [Case<ListRow>; 5] = [
        ("list", |row| row.list = "prefer".to_owned()),
        ("position above", |row| row.position = 16),
        ("empty slug", |row| row.value = String::new()),
        ("long slug", |row| row.value = "x".repeat(65)),
        ("slug characters", |row| row.value = "Deep Infra".to_owned()),
    ];
    for (case, change) in slug_cases {
        let mut row = ListRow::base("anthropic");
        change(&mut row);
        assert_code(
            row.insert_slug(&mut conn).await,
            SQLITE_CONSTRAINT_CHECK,
            case,
        );
    }
    let mut quantization = ListRow::base("fp64");
    assert_code(
        quantization.insert_quantization(&mut conn).await,
        SQLITE_CONSTRAINT_CHECK,
        "quantization",
    );
    quantization.value = "fp8".to_owned();
    quantization.position = 9;
    assert_code(
        quantization.insert_quantization(&mut conn).await,
        SQLITE_CONSTRAINT_CHECK,
        "quantization position",
    );
    let mut fallback = ListRow::base("");
    assert_code(
        fallback.insert_fallback(&mut conn).await,
        SQLITE_CONSTRAINT_CHECK,
        "empty fallback",
    );
    fallback.value = "meta/llama".to_owned();
    fallback.position = 8;
    assert_code(
        fallback.insert_fallback(&mut conn).await,
        SQLITE_CONSTRAINT_CHECK,
        "fallback position",
    );
}

#[tokio::test]
async fn lists_refuse_a_repeated_entry() {
    let (_fixture, raw) = fixture().await;
    let mut conn = raw.pool().acquire().await.expect("connection");
    let first = ListRow::base("anthropic");
    first.insert_slug(&mut conn).await.expect("slug");
    let mut again = first.clone();
    again.position = 1;
    assert_code(
        again.insert_slug(&mut conn).await,
        SQLITE_CONSTRAINT_UNIQUE,
        "slug",
    );
    let mut other_list = again.clone();
    other_list.list = "only".to_owned();
    other_list
        .insert_slug(&mut conn)
        .await
        .expect("the same slug in another list");

    ListRow::base("fp8")
        .insert_quantization(&mut conn)
        .await
        .expect("quantization");
    let mut quantization = ListRow::base("fp8");
    quantization.position = 1;
    assert_code(
        quantization.insert_quantization(&mut conn).await,
        SQLITE_CONSTRAINT_UNIQUE,
        "quantization",
    );
    ListRow::base("meta/llama")
        .insert_fallback(&mut conn)
        .await
        .expect("fallback");
    let mut fallback = ListRow::base("meta/llama");
    fallback.position = 1;
    assert_code(
        fallback.insert_fallback(&mut conn).await,
        SQLITE_CONSTRAINT_UNIQUE,
        "fallback",
    );
}
