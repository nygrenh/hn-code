//! A maximal instance of every kind: each string, number and list at its
//! bound. `Encoded`-fit kinds carry one maximal list entry (the sender packs).
use crate::prelude::*;
use crate::re_exports::*;
use crate::*;

pub fn s(len: usize) -> String {
    "a".repeat(len)
}

fn bytes(len: usize) -> WireBytes {
    WireBytes::new(vec![0xFF; len])
}

const fn id16() -> [u8; 16] {
    [0xFF; 16]
}

pub fn ms() -> UnixMillis {
    UnixMillis(i64::MIN)
}

pub fn actor() -> WireActor {
    WireActor::Device(DeviceId::from_bytes([0xFF; 32]))
}

fn session() -> SessionId {
    SessionId::from_bytes(id16())
}

fn item_id() -> ItemId {
    ItemId::from_bytes(id16())
}

fn digest() -> WireDigest {
    WireDigest::from_bytes([0xFF; 32])
}

pub fn ext() -> Vec<Ext> {
    (0..MAX_EXT_ENTRIES)
        .map(|_| Ext {
            tag: u16::MAX,
            body: bytes(MAX_EXT_BYTES / MAX_EXT_ENTRIES),
        })
        .collect()
}

pub fn blob_ref() -> BlobRefW {
    BlobRefW {
        digest: digest(),
        size: u64::MAX,
        media_type: s(MAX_MEDIA_TYPE),
    }
}

pub fn attachments() -> Vec<AttachmentRefW> {
    vec![
        AttachmentRefW {
            blob: blob_ref(),
            name: s(MAX_FILE_NAME),
        };
        MAX_ATTACHMENTS
    ]
}

pub fn content() -> MessageContent {
    MessageContent::Inline {
        markdown: s(MAX_INLINE_TEXT),
    }
}

pub fn overrides() -> TurnOverrides {
    TurnOverrides {
        profile: Some(ProfileId::from_bytes(id16())),
        mode: Some(Mode::new(u16::MAX)),
    }
}

pub fn item_state() -> ItemStateW {
    ItemStateW {
        state: ItemState::new(u16::MAX),
        outcome: Some(OutcomeW {
            class: FailureClass::new(u16::MAX),
            by: Some(actor()),
            effects: Some(Effects::new(u16::MAX)),
            message: s(MAX_OUTCOME_MESSAGE),
        }),
    }
}

pub fn work_item() -> WorkItemSummary {
    WorkItemSummary {
        item_id: item_id(),
        lane: LaneW {
            kind: LaneKind::new(u16::MAX),
            key: Some(s(MAX_NAME)),
        },
        kind: ItemKind::new(u16::MAX),
        position: u32::MAX,
        state: item_state(),
        revision: u32::MAX,
        delivery: Some(Delivery::Steer),
        overrides: Some(overrides()),
        preview: s(512),
        turn_id: Some(TurnId::from_bytes(id16())),
        retry_of: Some(item_id()),
        target: Some(item_id()),
        submitted_by: actor(),
        submitted_at_ms: ms(),
        last_edited_by: Some(actor()),
        updated_at_ms: ms(),
        ext: ext(),
    }
}

pub fn project() -> ProjectInfo {
    ProjectInfo {
        project_id: ProjectId::from_bytes(id16()),
        name: s(MAX_PROJECT_NAME),
        repo_path: s(MAX_PATH),
        archived: Archived::Yes,
        created_by: actor(),
        created_at_ms: ms(),
        revision: u32::MAX,
        environment: Some(EnvironmentSummaryW {
            revision: u32::MAX,
            captured: Some(digest()),
            active: Some(digest()),
            capture: CapturePhaseW::new(u16::MAX),
        }),
        ext: ext(),
    }
}

/// `count` paths that together reach the byte bound of an environment list.
pub fn environment_texts(count: usize) -> Vec<String> {
    vec![s(MAX_ENVIRONMENT_TEXT / count); count]
}

pub fn captured_environment() -> CapturedEnvironmentW {
    CapturedEnvironmentW {
        identity: digest(),
        source: digest(),
        shell: s(MAX_NAME),
        inputs: environment_texts(MAX_ENVIRONMENT_INPUTS),
        commit: s(MAX_NAME),
        system: s(MAX_NAME),
        variables: environment_texts(64),
        captured_at_ms: ms(),
    }
}

pub fn project_environment() -> ProjectEnvironmentInfo {
    ProjectEnvironmentInfo {
        project_id: ProjectId::from_bytes(id16()),
        status: EnvironmentStatusW::new(u16::MAX),
        environment: Some(EnvironmentStateW {
            revision: u32::MAX,
            shell: s(MAX_NAME),
            inputs: environment_texts(MAX_ENVIRONMENT_INPUTS),
            captured: Some(captured_environment()),
            active: Some(Box::new(ActiveEnvironmentW {
                captured: captured_environment(),
                stale: StaleSource::Accept,
                activated_at_ms: ms(),
                activated_by: actor(),
            })),
            capture: EnvironmentCaptureW::Failed {
                problem: EnvironmentProblemW::new(u16::MAX),
                message: s(MAX_ENVIRONMENT_MESSAGE),
                at_ms: ms(),
            },
            updated_at_ms: ms(),
        }),
    }
}

pub fn environment_source() -> EnvironmentSource {
    EnvironmentSource {
        project_id: ProjectId::from_bytes(id16()),
        source: digest(),
        commit: s(MAX_NAME),
        inputs: environment_texts(MAX_ENVIRONMENT_INPUTS),
        files: environment_texts(MAX_ENVIRONMENT_FILES),
        files_total: u32::MAX,
        variables: environment_texts(64),
    }
}

pub fn summary() -> SessionSummary {
    SessionSummary {
        session_id: session(),
        project_id: ProjectId::from_bytes(id16()),
        title: s(MAX_TITLE),
        title_source: TitleSource::new(u16::MAX),
        status: SessionStatus::new(u16::MAX),
        flags: SessionFlags {
            archived: Archived::Yes,
            unavailable: Availability::Unavailable,
        },
        last_activity_ms: ms(),
        head_seq: u64::MAX,
        queued: u16::MAX,
        pending_approvals: u32::MAX,
        oldest_approval: Some(ApprovalId::from_bytes(id16())),
        created_by: actor(),
        created_at_ms: ms(),
        ext: ext(),
    }
}

pub fn matcher() -> OpenEnum {
    RuleMatcher::ArgvPrefix(vec![
        s(MAX_MATCHER_TEXT / MAX_MATCHER_ARGS);
        MAX_MATCHER_ARGS
    ])
    .to_open()
    .expect("matcher encodes")
}

pub fn rule_spec() -> AllowRuleSpecW {
    AllowRuleSpecW {
        tool: s(MAX_NAME),
        effect: ToolEffect::new(u16::MAX),
        matcher: matcher(),
        environment: Some(digest()),
    }
}

pub fn policy() -> SessionPolicyW {
    SessionPolicyW {
        mode: Mode::new(u16::MAX),
        default_profile: Some(ProfileId::from_bytes(id16())),
        allow_rules: vec![AllowRuleW {
            rule_id: RuleId::from_bytes(id16()),
            tool: s(MAX_NAME),
            effect: ToolEffect::new(u16::MAX),
            matcher: matcher(),
            environment: Some(digest()),
        }],
        approval_timeout_s: Some(u32::MAX),
        as_of_seq: u64::MAX,
    }
}

pub fn defaults() -> SessionDefaultsW {
    SessionDefaultsW {
        mode: Mode::AGENT,
        default_profile: Some(ProfileId::from_bytes(id16())),
        edit: Permission::ALLOW,
        run_commands: Permission::ASK,
    }
}

pub fn device() -> DeviceInfo {
    DeviceInfo {
        device_id: DeviceId::from_bytes([0xFF; 32]),
        name: s(MAX_NAME),
        kind: DeviceKind::new(u16::MAX),
        paired_at_ms: ms(),
        paired_via: Some(InviteId::from_bytes(id16())),
        last_seen_ms: ms(),
        revoked_at_ms: Some(ms()),
        revoked_by: Some(actor()),
        this_connection: IsSelf::Yes,
        ext: ext(),
    }
}

pub fn profile() -> ProfileInfo {
    ProfileInfo {
        profile_id: ProfileId::from_bytes(id16()),
        name: s(MAX_NAME),
        provider_kind: ProviderKindCode::OPENROUTER,
        model: s(128),
        base_url: Some(s(512)),
        server: address(),
        params: params(),
        openrouter: Some(openrouter()),
        has_secret: HasSecret::Yes,
        used_by_sessions: u32::MAX,
        revision: u32::MAX,
        updated_by: actor(),
        updated_at_ms: ms(),
        ext: ext(),
    }
}

/// The longest server address.
pub fn address() -> ServerAddress {
    ServerAddress::of_url(&format!("https://{}:65534", s(253))).expect("server address")
}

pub fn server() -> ModelServerW {
    ModelServerW {
        address: address(),
        settings: ModelServerSettingsW {
            requests_at_once: Some(u16::MAX),
            order: QueueOrderCode::new(u16::MAX),
            first_token_secs: u32::MAX,
        },
    }
}

pub fn params() -> ProfileParamsW {
    ProfileParamsW {
        context_window: Some(ContextWindowW {
            tokens: u32::MAX,
            source: WindowSourceCode::new(u16::MAX),
        }),
        max_output_tokens: Some(u32::MAX),
        temperature_milli: Some(u16::MAX),
        reasoning: ReasoningW {
            mode: ReasoningModeCode::new(u16::MAX),
            effort: Some(ReasoningLevel::new(u16::MAX)),
            budget_tokens: Some(u32::MAX),
            visibility: ReasoningVisibilityCode::new(u16::MAX),
        },
    }
}

pub fn openrouter() -> OpenRouterSettingsW {
    let slugs = || vec![s(MAX_PROVIDER_SLUG); MAX_PROVIDER_SLUGS];
    OpenRouterSettingsW {
        fallback_models: vec![s(128); MAX_FALLBACK_MODELS],
        order: slugs(),
        only: slugs(),
        ignore: slugs(),
        allow_fallbacks: Some(FallbackPolicyCode::new(u16::MAX)),
        require_parameters: Some(ParameterPolicyCode::new(u16::MAX)),
        data_collection: Some(DataCollectionCode::new(u16::MAX)),
        zdr: Some(RetentionCode::new(u16::MAX)),
        quantizations: vec![QuantizationCode::new(u16::MAX); MAX_QUANTIZATIONS],
        sort: Some(SortByCode::new(u16::MAX)),
        sort_partition: Some(SortPartitionCode::new(u16::MAX)),
        max_prompt_pico_usd: Some(u64::MAX),
        max_completion_pico_usd: Some(u64::MAX),
        min_throughput_tps: Some(u32::MAX),
        max_latency_ms: Some(u32::MAX),
        ext: ext(),
    }
}

fn price() -> Option<PriceW> {
    Some(PriceW {
        kind: PriceKind::new(u16::MAX),
        pico_usd: u64::MAX,
    })
}

/// A catalogue model with every field at its bound.
pub fn model_info() -> ModelInfoW {
    ModelInfoW {
        id: s(MAX_MODEL_ID),
        name: s(MAX_MODEL_ID),
        context_length: Some(u32::MAX),
        max_completion_tokens: Some(u32::MAX),
        prompt_pico_usd: price().expect("price"),
        completion_pico_usd: price().expect("price"),
        cache_read_pico_usd: price(),
        cache_write_pico_usd: price(),
        reasoning_pico_usd: price(),
        request_pico_usd: price(),
        params: vec![ModelParamCode::new(u16::MAX); MAX_MODEL_PARAMS],
        reasoning: Some(ReasoningSupportW {
            mandatory: ReasoningRequirement::new(u16::MAX),
            efforts: vec![ReasoningLevel::new(u16::MAX); MAX_MODEL_EFFORTS],
            budget: ReasoningBudgetSupport::new(u16::MAX),
        }),
        input: vec![ModalityCode::new(u16::MAX); MAX_MODEL_MODALITIES],
        expires_on: Some("9999-12-31".to_owned()),
        ext: (0..MAX_MODEL_EXT_ENTRIES)
            .map(|_| Ext {
                tag: u16::MAX,
                body: bytes(MAX_MODEL_EXT_BYTES / MAX_MODEL_EXT_ENTRIES),
            })
            .collect(),
    }
}

/// A page of `MAX_MODEL_PAGE` maximal models.
pub fn model_page() -> ModelPage {
    ModelPage {
        models: vec![model_info(); usize::from(MAX_MODEL_PAGE)],
        next: Some(PageToken::new(bytes(MAX_PAGE_TOKEN))),
        total: u32::MAX,
        generation: u64::MAX,
        fetched_at_ms: ms(),
        stale: CatalogStale::new(u16::MAX),
        reset: PageReset::new(u16::MAX),
        ext: ext(),
    }
}

/// A maximal saved-profile local model listing.
pub fn local_models() -> LocalModels {
    LocalModels {
        profile_id: ProfileId::from_bytes(id16()),
        profile_revision: u32::MAX,
        configured_model: s(MAX_MODEL_ID),
        status: LocalModelListStatus::LISTED,
        models: vec![
            LocalModelW {
                id: s(MAX_MODEL_ID),
                context_window_tokens: Some(u32::MAX),
            };
            usize::from(MAX_MODEL_PAGE)
        ],
    }
}

pub fn probed_local_models() -> ProbedLocalModels {
    ProbedLocalModels {
        status: LocalModelListStatus::LISTED,
        models: vec![
            LocalModelW {
                id: s(MAX_MODEL_ID),
                context_window_tokens: Some(u32::MAX)
            };
            usize::from(MAX_MODEL_PAGE)
        ],
    }
}

pub fn attention() -> AttentionEntryW {
    AttentionEntryW {
        seq: u64::MAX,
        session_id: session(),
        project_id: ProjectId::from_bytes(id16()),
        at_ms: ms(),
        state: AttentionState::AwaitingApproval {
            count: u32::MAX,
            approval_id: ApprovalId::from_bytes(id16()),
            tool: s(MAX_NAME),
            args_preview: s(512),
        }
        .to_open()
        .expect("attention encodes"),
        resolved: Some(ResolvedApprovalW {
            approval_id: ApprovalId::from_bytes(id16()),
            outcome: ApprovalState::new(u16::MAX),
            by: Some(actor()),
        }),
    }
}

pub fn valid_limits() -> LimitsW {
    LimitsW::paired(WireCodec::Postcard, u32::MAX)
}

fn capabilities() -> Vec<Capability> {
    vec![Capability::new(s(32)); 32]
}

pub fn hello() -> Hello {
    Hello {
        protocol: ProtocolRange::V10,
        codecs: vec![CodecName::new(s(16)); 4],
        master_id: MasterId::from_bytes([0xFF; 32]),
        client: ClientInfo {
            kind: s(16),
            name: s(MAX_NAME),
            build: s(MAX_NAME),
        },
        capabilities: capabilities(),
        idle_ms: u32::MAX,
        ext: BootstrapExt {},
    }
}

pub fn welcome() -> Welcome {
    Welcome {
        protocol: u16::MAX,
        codec: WireCodec::Postcard.into(),
        master: WelcomeMaster {
            id: MasterId::from_bytes([0xFF; 32]),
            name: s(MAX_NAME),
        },
        device: Some(WelcomeDevice {
            id: DeviceId::from_bytes([0xFF; 32]),
            name: s(MAX_NAME),
        }),
        capabilities: capabilities(),
        limits: valid_limits(),
        server_time_ms: ms(),
        ext: BootstrapExt {},
    }
}

pub fn reject() -> Reject {
    Reject {
        code: RejectCode::new(s(32)),
        message: s(256),
        retry_after_ms: Some(u32::MAX),
        supported: Some(ProtocolRange::V10),
        codecs: Some(vec![CodecName::new(s(16)); 4]),
        master_id: Some(MasterId::from_bytes([0xFF; 32])),
    }
}
