//! Negative and boundary cases of every validated value type.
use std::time::Duration;

use hn_code_catalog::{
    AttentionDetail, AvailabilityReason, BaseUrl, BootEpoch, BranchName, ChangeSeq, CommandKind,
    ContextWindowTokens, CredentialRef, DeviceName, ErrorKind, FeedCursor, HeadSeq,
    IdempotencyOutcome, InviteAttempts, InviteLabel, InviteTtl, LatencyMillis, MasterDisplayName,
    MaxOutputTokens, ModelName, PageLimit, ProfileName, ProjectName, ProjectSlug, ProviderKind,
    ProviderSlug, Quantization, QueuedCount, ReasoningBudgetTokens, ReasoningEffort, RepoPath,
    Revision, SessionTitle, SortBy, SortPartition, SummaryVersion, TemperatureMilli,
    TitleSearchQuery, TokensPerSecond, TombstoneFloor, re_exports::ProfileId,
};

fn long(bytes: usize) -> String {
    "a".repeat(bytes)
}

macro_rules! assert_invalid {
    ($type:ty, $input:expr, $field:literal) => {
        let error = <$type>::try_from($input)
            .expect_err(concat!(stringify!($type), " accepted an invalid value"));
        assert_eq!(error.kind(), ErrorKind::Invalid { field: $field });
    };
}

macro_rules! text_bounds {
    ($test:ident, $type:ty, $field:literal, $min_input:expr, $max:expr) => {
        #[test]
        fn $test() {
            assert_invalid!($type, long($max + 1).as_str(), $field);
            assert_eq!(<$type>::MAX_BYTES, $max);
            <$type>::try_from(long($max).as_str()).expect("value at the upper bound");
            <$type>::try_from($min_input).expect("value at the lower bound");
        }
    };
}

text_bounds!(
    project_name_upper_bound,
    ProjectName,
    "project_name",
    "a",
    128
);
text_bounds!(
    project_slug_upper_bound,
    ProjectSlug,
    "project_slug",
    "a",
    48
);
text_bounds!(device_name_upper_bound, DeviceName, "device_name", "a", 64);
text_bounds!(
    invite_label_upper_bound,
    InviteLabel,
    "invite_label",
    "",
    64
);
text_bounds!(
    profile_name_upper_bound,
    ProfileName,
    "profile_name",
    "a",
    64
);
text_bounds!(
    provider_slug_upper_bound,
    ProviderSlug,
    "provider_slug",
    "a",
    64
);
text_bounds!(model_name_upper_bound, ModelName, "model", "a", 128);
text_bounds!(session_title_upper_bound, SessionTitle, "title", "", 200);
text_bounds!(
    availability_reason_upper_bound,
    AvailabilityReason,
    "availability_reason",
    "",
    256
);
text_bounds!(
    branch_name_upper_bound,
    BranchName,
    "default_branch",
    "a",
    255
);
text_bounds!(
    command_kind_upper_bound,
    CommandKind,
    "command_kind",
    "a",
    48
);
text_bounds!(
    display_name_upper_bound,
    MasterDisplayName,
    "display_name",
    "a",
    64
);
text_bounds!(
    title_query_upper_bound,
    TitleSearchQuery,
    "title_query",
    "a",
    256
);

#[test]
fn required_text_rejects_empty() {
    assert_invalid!(ProjectName, "", "project_name");
    assert_invalid!(ProjectSlug, "", "project_slug");
    assert_invalid!(RepoPath, "", "repo_path");
    assert_invalid!(BranchName, "", "default_branch");
    assert_invalid!(DeviceName, "", "device_name");
    assert_invalid!(ProfileName, "", "profile_name");
    assert_invalid!(ProviderKind, "", "provider_kind");
    assert_invalid!(ProviderSlug, "", "provider_slug");
    assert_invalid!(ModelName, "", "model");
    assert_invalid!(BaseUrl, "", "base_url");
    assert_invalid!(CredentialRef, "", "credential_ref");
    assert_invalid!(CommandKind, "", "command_kind");
    assert_invalid!(MasterDisplayName, "", "display_name");
    assert_invalid!(TitleSearchQuery, "", "title_query");
}

#[test]
fn byte_bounds_count_utf8_bytes_not_characters() {
    assert_invalid!(DeviceName, "é".repeat(33).as_str(), "device_name");
    DeviceName::try_from("é".repeat(32)).expect("64 bytes");
}

#[test]
fn project_slug_rejects_characters_outside_its_alphabet() {
    for slug in ["Upper", "under_score", "sp ace", "ümlaut", "a/b"] {
        assert_invalid!(ProjectSlug, slug, "project_slug");
    }
    ProjectSlug::try_from("a-1").expect("valid slug");
}

#[test]
fn project_slug_derivation_always_yields_a_valid_slug() {
    let cases = [
        ("My Cool  Project!", "my-cool-project"),
        ("---x", "x"),
        ("日本語", "project"),
    ];
    for (name, expected) in cases {
        let name = ProjectName::try_from(name).expect("name");
        assert_eq!(ProjectSlug::from_name(&name).as_str(), expected);
    }
    let long_name = ProjectName::try_from(format!("{}-tail", long(47))).expect("name");
    let derived = ProjectSlug::from_name(&long_name);
    ProjectSlug::try_from(derived.as_str()).expect("derived slug revalidates");
    assert_eq!(derived.as_str(), long(47));
}

#[test]
fn repo_path_must_be_absolute_and_in_bounds() {
    assert_invalid!(RepoPath, "relative/path", "repo_path");
    assert_invalid!(RepoPath, "/", "repo_path");
    assert_invalid!(RepoPath, "/a\0b", "repo_path");
    assert_invalid!(RepoPath, format!("/{}", long(4096)).as_str(), "repo_path");
    RepoPath::try_from(format!("/{}", long(4095))).expect("path at the upper bound");
}

#[test]
fn branch_name_rejects_nul() {
    assert_invalid!(BranchName, "ma\0in", "default_branch");
}

#[test]
fn provider_kind_is_a_closed_set_of_stable_names() {
    for kind in ["Open", "openai ", "open_ai-2", "anthropic", "OpenRouter"] {
        assert_invalid!(ProviderKind, kind, "provider_kind");
    }
    for (kind, name) in [
        (ProviderKind::OpenAi, "openai"),
        (ProviderKind::OpenRouter, "openrouter"),
    ] {
        assert_eq!(kind.as_str(), name);
        assert_eq!(kind.to_string(), name);
        assert_eq!(ProviderKind::try_from(name).expect("known kind"), kind);
    }
    assert_eq!(ProviderKind::ALL.len(), 2);
}

#[test]
fn named_enums_round_trip_their_names_and_reject_others() {
    for effort in ReasoningEffort::ALL {
        assert_eq!(
            ReasoningEffort::try_from(effort.as_str()).expect("effort"),
            *effort
        );
    }
    assert_eq!(ReasoningEffort::ALL.len(), 6);
    assert_eq!(ReasoningEffort::XHigh.as_str(), "xhigh");
    assert_invalid!(ReasoningEffort, "none", "reasoning_effort");
    for quantization in Quantization::ALL {
        assert_eq!(
            Quantization::try_from(quantization.as_str()).expect("quantization"),
            *quantization
        );
    }
    assert_eq!(Quantization::ALL.len(), 9);
    assert_invalid!(Quantization, "int2", "quantization");
    for sort in SortBy::ALL {
        assert_eq!(SortBy::try_from(sort.as_str()).expect("sort"), *sort);
    }
    assert_invalid!(SortBy, "speed", "sort");
    for partition in SortPartition::ALL {
        assert_eq!(
            SortPartition::try_from(partition.as_str()).expect("partition"),
            *partition
        );
    }
    assert_invalid!(SortPartition, "provider", "sort_partition");
}

#[test]
fn provider_slug_rejects_characters_outside_its_alphabet() {
    for slug in ["Anthropic", "deep infra", "a+b", "ümlaut"] {
        assert_invalid!(ProviderSlug, slug, "provider_slug");
    }
    ProviderSlug::try_from("deepinfra/turbo-1.5_x").expect("valid slug");
}

#[test]
fn base_url_requires_http_scheme_and_a_host() {
    for url in ["ftp://x", "https://", "http://", "example.com"] {
        assert_invalid!(BaseUrl, url, "base_url");
    }
    assert_invalid!(
        BaseUrl,
        format!("https://{}", long(2041)).as_str(),
        "base_url"
    );
    BaseUrl::try_from(format!("https://{}", long(2040))).expect("url at the upper bound");
    BaseUrl::try_from("http://localhost:1234").expect("http url");
}

#[test]
fn credential_ref_accepts_only_the_versioned_key_store_alias_shape() {
    for alias in [
        "provider-",
        "provider-xyz",
        "master-identity",
        "provider-0123456789ABCDEF0123456789ABCDEF",
        "provider-0123456789abcdef0123456789abcde",
        "provider-0123456789abcdef0123456789abcdef-0000000000000000",
        "../provider-0123456789abcdef0123456789abcdef-0000000000000001",
    ] {
        assert_invalid!(CredentialRef, alias, "credential_ref");
    }
    let derived = CredentialRef::for_profile(ProfileId::from_bytes([0xab; 16]));
    assert_eq!(
        derived.as_str(),
        format!("provider-{}-0000000000000001", "ab".repeat(16))
    );
    CredentialRef::try_from(derived.as_str()).expect("derived alias revalidates");
}

#[test]
fn numeric_params_reject_out_of_range_values() {
    assert_invalid!(MaxOutputTokens, 0_u32, "max_output_tokens");
    assert_invalid!(MaxOutputTokens, 1_048_577_u32, "max_output_tokens");
    MaxOutputTokens::try_from(1_048_576_u32).expect("upper bound");
    assert_invalid!(ContextWindowTokens, 0_u32, "context_window_tokens");
    assert_invalid!(ContextWindowTokens, 16_777_217_u32, "context_window_tokens");
    ContextWindowTokens::try_from(16_777_216_u32).expect("upper bound");
    assert_invalid!(TemperatureMilli, 2001_u16, "temperature_milli");
    TemperatureMilli::try_from(0_u16).expect("lower bound");
    TemperatureMilli::try_from(2000_u16).expect("upper bound");
    assert_invalid!(ReasoningBudgetTokens, 0_u32, "reasoning_budget");
    assert_invalid!(
        ReasoningBudgetTokens,
        MaxOutputTokens::MAX + 1,
        "reasoning_budget"
    );
    ReasoningBudgetTokens::try_from(MaxOutputTokens::MAX).expect("upper bound");
    assert_invalid!(TokensPerSecond, 0_u32, "preferred_min_throughput");
    assert_invalid!(TokensPerSecond, 1_000_001_u32, "preferred_min_throughput");
    TokensPerSecond::try_from(1_000_000_u32).expect("upper bound");
    assert_invalid!(LatencyMillis, 0_u32, "preferred_max_latency");
    assert_invalid!(LatencyMillis, 3_600_001_u32, "preferred_max_latency");
    LatencyMillis::try_from(3_600_000_u32).expect("upper bound");
}

#[test]
fn counters_reject_values_below_minimum_and_outside_sqlite_range() {
    assert_invalid!(ChangeSeq, 0_i64, "change_seq");
    assert_invalid!(ChangeSeq, -1_i64, "change_seq");
    assert_invalid!(ChangeSeq, u64::MAX, "change_seq");
    assert_invalid!(SummaryVersion, 0_i64, "summary_version");
    assert_invalid!(HeadSeq, 0_i64, "indexed_through_seq");
    assert_invalid!(Revision, 0_i64, "revision");
    assert_invalid!(FeedCursor, -1_i64, "feed_cursor");
    assert_invalid!(TombstoneFloor, -1_i64, "tombstone_floor");
    assert_invalid!(BootEpoch, -1_i64, "boot_epoch");
    FeedCursor::try_from(0_i64).expect("cursor at start");
    TombstoneFloor::try_from(0_i64).expect("floor at start");
    BootEpoch::try_from(0_i64).expect("first boot");
}

#[test]
fn counter_next_reports_exhaustion() {
    let top = Revision::try_from(i64::MAX).expect("top");
    assert_eq!(
        top.next().expect_err("no successor").kind(),
        ErrorKind::Invalid { field: "revision" }
    );
    assert_eq!(Revision::MIN.next().expect("next").get(), 2);
}

#[test]
fn queued_count_and_page_limit_and_attempts_reject_out_of_range() {
    assert_invalid!(QueuedCount, 257_u16, "queued_count");
    QueuedCount::try_from(256_u16).expect("queue bound");
    assert_invalid!(PageLimit, 0_u16, "limit");
    assert_invalid!(PageLimit, PageLimit::MAX + 1, "limit");
    PageLimit::try_from(PageLimit::MAX).expect("largest page");
    assert_invalid!(InviteAttempts, 6_u8, "attempts_left");
    InviteAttempts::try_from(0_u8).expect("no attempts");
}

#[test]
fn invite_ttl_rejects_outside_one_to_fifteen_minutes() {
    assert_invalid!(InviteTtl, Duration::from_secs(59), "ttl");
    assert_invalid!(InviteTtl, Duration::from_secs(901), "ttl");
    InviteTtl::try_from(Duration::from_secs(60)).expect("lower bound");
    InviteTtl::try_from(Duration::from_secs(900)).expect("upper bound");
}

#[test]
fn opaque_blobs_reject_oversize() {
    assert_invalid!(AttentionDetail, vec![0_u8; 1025], "attention_detail");
    AttentionDetail::try_from(vec![0_u8; 1024]).expect("upper bound");
    assert_invalid!(IdempotencyOutcome, vec![0_u8; 4097], "idempotency_result");
    IdempotencyOutcome::try_from(vec![0_u8; 4096]).expect("upper bound");
}

#[test]
fn title_query_escapes_like_metacharacters_and_folds_case() {
    let query = TitleSearchQuery::try_from(r"50%_A\b").expect("query");
    assert_eq!(query.like_pattern(), r"%50\%\_a\\b%");
}

#[test]
fn title_fold_lowercases() {
    let title = SessionTitle::try_from("Fix ÄBC").expect("title");
    assert_eq!(title.fold(), "fix äbc");
}

#[test]
fn error_messages_are_lowercase_without_trailing_punctuation() {
    let error = ProjectName::try_from("").expect_err("empty");
    let message = error.to_string();
    assert_eq!(message, message.to_lowercase());
    assert!(!message.ends_with('.'));
}
