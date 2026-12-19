use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mellos_core::data::identity::{BossTrigger, SenderIdentity};
use mellos_core::data::node::{
    AgentKind, DirectoryMode, GitMode, ManagedNode, ManagedNodeParams, NodeId,
};
use mellos_core::data::paths::RelDirPath;
use mellos_core::data::project::{
    AsrHttpConfig, AsrProvider, TtsHttpConfig, TtsProvider, VoiceAnnouncePolicy, VoiceConfig,
};
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::thought::{ParticipationMode, ThoughtLevel};
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::tree::TreeTopology;
use mellos_core::rules::voice_policy::{VoiceEvent, VoicePriority};

use mellos_voice::announce_queue::{AnnounceQueue, EnqueueOutcome, MAX_SPOKEN_WORDS_FOR_15S};
use mellos_voice::ptt_router::{
    HotkeyError, HotkeySpec, ModifierKey, VoiceRouteError, VoiceRouteReason, VoiceRoutingContext,
    route_voice_transcript,
};
use mellos_voice::remote_provider::{
    ActiveAsrBackend, ActiveTtsBackend, AudioUpload, MapEnvLookup, PreparedVoiceProfile,
    ProfileVerifier, RemoteVoiceError, VoiceProviderSlot,
};
use mellos_voice::secret::{ApiSecretError, ApiSecretKey};
use mellos_voice::winrt_tts::{
    SpeakOutcome, SpeechBackend, SpeechRequest, TtsError, VoiceSlotIndex, WinRtTtsWorker,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn default_voice_config() -> VoiceConfig {
    VoiceConfig {
        enabled: true,
        announce_policy: VoiceAnnouncePolicy::RedAndWatched,
        tts_provider: TtsProvider::WinRt,
        tts_http: None,
        asr_provider: AsrProvider::None,
        asr_http: None,
        ptt_hotkey: NonEmptyText::parse("Alt+Space").unwrap(),
    }
}

fn build_sample_topology() -> TreeTopology {
    let root = ManagedNode::new(ManagedNodeParams {
        id: NodeId::parse("root").unwrap(),
        display_name: NonEmptyText::parse("AGame").unwrap(),
        dir: RelDirPath::root(),
        mode: DirectoryMode::Manager {
            own_writable_globs: Vec::new(),
        },
        agent: Some(AgentKind::Agy),
        fallback_agents: Vec::new(),
        git_mode: GitMode::SingleWorktree,
        watch_voice: false,
        agent_sandbox: false,
    })
    .unwrap();

    let source = ManagedNode::new(ManagedNodeParams {
        id: NodeId::parse("source").unwrap(),
        display_name: NonEmptyText::parse("Source").unwrap(),
        dir: RelDirPath::parse("Source").unwrap(),
        mode: DirectoryMode::Manager {
            own_writable_globs: Vec::new(),
        },
        agent: Some(AgentKind::Claude),
        fallback_agents: Vec::new(),
        git_mode: GitMode::Inherit,
        watch_voice: false,
        agent_sandbox: false,
    })
    .unwrap();

    let game_core = ManagedNode::new(ManagedNodeParams {
        id: NodeId::parse("source/game-core").unwrap(),
        display_name: NonEmptyText::parse("GameCore").unwrap(),
        dir: RelDirPath::parse("Source/GameCore").unwrap(),
        mode: DirectoryMode::Leaf {
            allowed_deps: Vec::new(),
            public_api_globs: Vec::new(),
        },
        agent: Some(AgentKind::Codex),
        fallback_agents: Vec::new(),
        git_mode: GitMode::Inherit,
        watch_voice: true,
        agent_sandbox: false,
    })
    .unwrap();

    let rendering = ManagedNode::new(ManagedNodeParams {
        id: NodeId::parse("source/rendering").unwrap(),
        display_name: NonEmptyText::parse("Rendering").unwrap(),
        dir: RelDirPath::parse("Source/Rendering").unwrap(),
        mode: DirectoryMode::Leaf {
            allowed_deps: Vec::new(),
            public_api_globs: Vec::new(),
        },
        agent: Some(AgentKind::Agy),
        fallback_agents: Vec::new(),
        git_mode: GitMode::Inherit,
        watch_voice: false,
        agent_sandbox: false,
    })
    .unwrap();

    let third_party = ManagedNode::new(ManagedNodeParams {
        id: NodeId::parse("third-party").unwrap(),
        display_name: NonEmptyText::parse("ThirdParty").unwrap(),
        dir: RelDirPath::parse("ThirdParty").unwrap(),
        mode: DirectoryMode::Frozen,
        agent: None,
        fallback_agents: Vec::new(),
        git_mode: GitMode::Inherit,
        watch_voice: false,
        agent_sandbox: false,
    })
    .unwrap();

    TreeTopology::build(vec![root, source, game_core, rendering, third_party]).unwrap()
}

#[test]
fn announce_queue_silences_note_and_unwatched_yellow_events() {
    let config = default_voice_config();
    let mut queue = AnnounceQueue::new(3_000, NonZeroUsize::new(8).unwrap());
    let t0 = TimestampMs::from_epoch_ms(10_000);

    let note_event = VoiceEvent::ThoughtPosted {
        node_id: NodeId::parse("source/game-core").unwrap(),
        display_name: NonEmptyText::parse("GameCore").unwrap(),
        level: ThoughtLevel::Note,
        summary: NonEmptyText::parse("Refactored damage calculation").unwrap(),
        node_watched: true,
    };
    assert_eq!(
        queue.enqueue_event(&config, ParticipationMode::Lead, &note_event, t0),
        EnqueueOutcome::Silent
    );

    let unwatched_yellow = VoiceEvent::ThoughtPosted {
        node_id: NodeId::parse("source/rendering").unwrap(),
        display_name: NonEmptyText::parse("Rendering").unwrap(),
        level: ThoughtLevel::Yellow,
        summary: NonEmptyText::parse("Considering shadow cascade tweak").unwrap(),
        node_watched: false,
    };
    assert_eq!(
        queue.enqueue_event(&config, ParticipationMode::Lead, &unwatched_yellow, t0),
        EnqueueOutcome::Silent
    );
    assert!(queue.is_empty());
}

#[test]
fn announce_queue_enforces_priority_coalescing_per_node_voice_and_15s_budget() {
    let config = default_voice_config();
    let mut queue = AnnounceQueue::new(3_000, NonZeroUsize::new(8).unwrap());
    let t0 = TimestampMs::from_epoch_ms(10_000);

    // Enqueue WatchedYellow, then Approval, then Red -> dequeue MUST order Red > Approval > WatchedYellow.
    let watched_yellow = VoiceEvent::ThoughtPosted {
        node_id: NodeId::parse("source/game-core").unwrap(),
        display_name: NonEmptyText::parse("GameCore").unwrap(),
        level: ThoughtLevel::Yellow,
        summary: NonEmptyText::parse("Need guidance on modifier table layout").unwrap(),
        node_watched: true,
    };
    assert!(matches!(
        queue.enqueue_event(&config, ParticipationMode::Lead, &watched_yellow, t0),
        EnqueueOutcome::Queued { .. }
    ));

    let approval = VoiceEvent::BossApprovalRequired {
        node_id: NodeId::parse("source").unwrap(),
        display_name: NonEmptyText::parse("Source").unwrap(),
        summary: NonEmptyText::parse("Delete legacy inventory directory").unwrap(),
    };
    assert!(matches!(
        queue.enqueue_event(
            &config,
            ParticipationMode::Lead,
            &approval,
            TimestampMs::from_epoch_ms(10_500)
        ),
        EnqueueOutcome::Queued { .. }
    ));

    let red_1 = VoiceEvent::ThoughtPosted {
        node_id: NodeId::parse("source/game-core").unwrap(),
        display_name: NonEmptyText::parse("GameCore").unwrap(),
        level: ThoughtLevel::Red,
        summary: NonEmptyText::parse("Special case patch breaks generality in `Combat::Strike()`")
            .unwrap(),
        node_watched: true,
    };
    assert!(matches!(
        queue.enqueue_event(
            &config,
            ParticipationMode::Lead,
            &red_1,
            TimestampMs::from_epoch_ms(11_000)
        ),
        EnqueueOutcome::Queued { .. }
    ));

    // Burst second Red from same node within 3s window coalesces into one concise utterance.
    let red_2 = VoiceEvent::BoundaryViolation {
        node_id: NodeId::parse("source/game-core").unwrap(),
        display_name: NonEmptyText::parse("GameCore").unwrap(),
        summary: NonEmptyText::parse("Attempted write outside owned subtree").unwrap(),
    };
    let coalesced = queue.enqueue_event(
        &config,
        ParticipationMode::Lead,
        &red_2,
        TimestampMs::from_epoch_ms(12_000),
    );
    match coalesced {
        EnqueueOutcome::Coalesced { utterance } => {
            assert_eq!(utterance.coalesced_count, 2);
            assert_eq!(utterance.priority, VoicePriority::Red);
            assert!(
                utterance
                    .spoken_text
                    .as_str()
                    .contains("GameCore has 2 red alerts")
            );
            assert!(
                utterance.spoken_text.as_str().split_whitespace().count()
                    <= MAX_SPOKEN_WORDS_FOR_15S
            );
        }
        other => panic!("expected Coalesced outcome, got {other:?}"),
    }

    assert_eq!(queue.len(), 3);

    // Pop order strictly Red > Approval > WatchedYellow.
    let first = queue.pop_next().unwrap();
    let second = queue.pop_next().unwrap();
    let third = queue.pop_next().unwrap();
    assert_eq!(first.priority, VoicePriority::Red);
    assert_eq!(second.priority, VoicePriority::Approval);
    assert_eq!(third.priority, VoicePriority::WatchedYellow);
    assert!(queue.is_empty());

    // Deterministic per-node voice routing: same node yields identical slot.
    assert_eq!(
        first.voice_slot,
        VoiceSlotIndex::for_node(&NodeId::parse("source/game-core").unwrap())
    );
    assert_eq!(first.voice_slot, third.voice_slot);
}

#[test]
fn secret_api_key_is_redacted_in_debug_and_rejects_invalid_tokens() {
    assert_eq!(ApiSecretKey::parse("").unwrap_err(), ApiSecretError::Empty);
    assert_eq!(
        ApiSecretKey::parse("sk-line\nbreak").unwrap_err(),
        ApiSecretError::ContainsWhitespaceOrControl
    );
    assert_eq!(
        ApiSecretKey::parse("sk with spaces").unwrap_err(),
        ApiSecretError::ContainsWhitespaceOrControl
    );

    let secret = ApiSecretKey::parse("sk_live_never_log_this_secret_999").unwrap();
    assert!(secret.matches("sk_live_never_log_this_secret_999"));
    assert!(!secret.matches("sk_live_other"));

    let debug_repr = format!("{secret:?}");
    assert_eq!(debug_repr, "ApiSecretKey([REDACTED])");
    assert!(!debug_repr.contains("never_log_this"));
}

struct RejectingVerifier;

impl ProfileVerifier for RejectingVerifier {
    fn verify(&self, _prepared: &PreparedVoiceProfile) -> Result<(), String> {
        Err("simulated endpoint health check failed".to_owned())
    }
}

#[test]
fn transactional_provider_hotswap_commits_valid_and_rolls_back_on_failure() {
    let env = MapEnvLookup::new()
        .with_var("MELLOS_TTS_KEY", "sk-tts-secret-alpha-001")
        .with_var("MELLOS_ASR_KEY", "sk-asr-secret-beta-002");

    let initial = PreparedVoiceProfile::prepare(default_voice_config(), &env, None).unwrap();
    let slot = VoiceProviderSlot::new(initial);
    assert!(matches!(
        slot.snapshot().tts_backend(),
        ActiveTtsBackend::WinRt
    ));

    // Step 1: Valid transactional hot-swap to HTTP TTS + ASR succeeds and redacts keys in Debug.
    let http_config = VoiceConfig {
        enabled: true,
        announce_policy: VoiceAnnouncePolicy::RedAndWatched,
        tts_provider: TtsProvider::Http,
        tts_http: Some(TtsHttpConfig {
            endpoint_url: NonEmptyText::parse("http://127.0.0.1:8880/v1/audio/speech").unwrap(),
            voice_id: Some(NonEmptyText::parse("alloy").unwrap()),
            api_key_env: Some(NonEmptyText::parse("MELLOS_TTS_KEY").unwrap()),
        }),
        asr_provider: AsrProvider::Http,
        asr_http: Some(AsrHttpConfig {
            endpoint_url: NonEmptyText::parse("http://127.0.0.1:8881/v1/audio/transcriptions")
                .unwrap(),
            model: Some(NonEmptyText::parse("whisper-1").unwrap()),
            api_key_env: Some(NonEmptyText::parse("MELLOS_ASR_KEY").unwrap()),
        }),
        ptt_hotkey: NonEmptyText::parse("Ctrl+Alt+Space").unwrap(),
    };

    let previous = slot.reload(http_config, &env, None).unwrap();
    assert!(matches!(previous.tts_backend(), ActiveTtsBackend::WinRt));

    let active = slot.snapshot();
    assert!(matches!(active.tts_backend(), ActiveTtsBackend::Http(_)));
    assert!(matches!(active.asr_backend(), ActiveAsrBackend::Http(_)));
    assert_eq!(active.hotkey().canonical_string(), "Ctrl+Alt+Space");

    let active_debug = format!("{active:?}");
    assert!(active_debug.contains("ApiSecretKey([REDACTED])"));
    assert!(!active_debug.contains("sk-tts-secret-alpha-001"));
    assert!(!active_debug.contains("sk-asr-secret-beta-002"));

    // Step 2: Missing API key env fails Verify -> previous HTTP profile stays intact.
    let bad_env_config = VoiceConfig {
        tts_provider: TtsProvider::Http,
        tts_http: Some(TtsHttpConfig {
            endpoint_url: NonEmptyText::parse("http://127.0.0.1:9999/tts").unwrap(),
            voice_id: None,
            api_key_env: Some(NonEmptyText::parse("NON_EXISTENT_VOICE_KEY").unwrap()),
        }),
        ..default_voice_config()
    };
    let err = slot.reload(bad_env_config, &env, None).unwrap_err();
    assert!(matches!(err, RemoteVoiceError::MissingApiKeyEnv { .. }));
    assert_eq!(
        slot.snapshot().hotkey().canonical_string(),
        "Ctrl+Alt+Space"
    );

    // Step 3: Bad URL scheme fails Verify -> previous profile stays intact.
    let bad_scheme_config = VoiceConfig {
        tts_provider: TtsProvider::Http,
        tts_http: Some(TtsHttpConfig {
            endpoint_url: NonEmptyText::parse("file:///etc/passwd").unwrap(),
            voice_id: None,
            api_key_env: None,
        }),
        ..default_voice_config()
    };
    let err = slot.reload(bad_scheme_config, &env, None).unwrap_err();
    assert!(matches!(err, RemoteVoiceError::UnsupportedUrlScheme { .. }));

    // Step 4: Verifier rejection during Prepare rolls back -> active profile remains unchanged.
    let err = slot
        .reload(default_voice_config(), &env, Some(&RejectingVerifier))
        .unwrap_err();
    assert!(matches!(err, RemoteVoiceError::VerificationFailed { .. }));
    assert!(matches!(
        slot.snapshot().tts_backend(),
        ActiveTtsBackend::Http(_)
    ));
}

#[tokio::test]
async fn remote_http_tts_and_asr_send_bearer_header_and_parse_responses() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server_task = tokio::spawn(async move {
        let mut seen_requests = Vec::new();
        for _ in 0..2 {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let n = socket.read(&mut buf).await.unwrap();
            let req_text = String::from_utf8_lossy(&buf[..n]).into_owned();
            let is_tts = req_text.starts_with("POST /tts ");
            seen_requests.push(req_text);

            if is_tts {
                let body = b"FAKE_MP3_AUDIO_BYTES";
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: audio/mpeg\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                socket.write_all(resp.as_bytes()).await.unwrap();
                socket.write_all(body).await.unwrap();
            } else {
                let body = r#"{"text":"Tell GameCore to pause the inventory patch"}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                socket.write_all(resp.as_bytes()).await.unwrap();
            }
        }
        seen_requests
    });

    let env = MapEnvLookup::new()
        .with_var("TEST_TTS_TOKEN", "tok_tts_loopback_secret")
        .with_var("TEST_ASR_TOKEN", "tok_asr_loopback_secret");

    let cfg = VoiceConfig {
        enabled: true,
        announce_policy: VoiceAnnouncePolicy::RedAndWatched,
        tts_provider: TtsProvider::Http,
        tts_http: Some(TtsHttpConfig {
            endpoint_url: NonEmptyText::parse(&format!("http://{addr}/tts")).unwrap(),
            voice_id: Some(NonEmptyText::parse("nova").unwrap()),
            api_key_env: Some(NonEmptyText::parse("TEST_TTS_TOKEN").unwrap()),
        }),
        asr_provider: AsrProvider::Http,
        asr_http: Some(AsrHttpConfig {
            endpoint_url: NonEmptyText::parse(&format!("http://{addr}/asr")).unwrap(),
            model: Some(NonEmptyText::parse("whisper-1").unwrap()),
            api_key_env: Some(NonEmptyText::parse("TEST_ASR_TOKEN").unwrap()),
        }),
        ptt_hotkey: NonEmptyText::parse("Alt+Space").unwrap(),
    };

    let profile = PreparedVoiceProfile::prepare(cfg, &env, None).unwrap();

    let audio = profile
        .synthesize_http(&NonEmptyText::parse("GameCore red alert").unwrap(), None)
        .await
        .unwrap();
    assert_eq!(audio.content_type, "audio/mpeg");
    assert_eq!(audio.bytes, b"FAKE_MP3_AUDIO_BYTES");

    let transcript = profile
        .transcribe_http(AudioUpload {
            filename: NonEmptyText::parse("voice.wav").unwrap(),
            mime_type: NonEmptyText::parse("audio/wav").unwrap(),
            bytes: vec![1, 2, 3, 4],
        })
        .await
        .unwrap();
    assert_eq!(
        transcript.as_str(),
        "Tell GameCore to pause the inventory patch"
    );

    let requests = server_task.await.unwrap();
    assert!(
        requests[0]
            .to_ascii_lowercase()
            .contains("authorization: bearer tok_tts_loopback_secret")
    );
    assert!(
        requests[1]
            .to_ascii_lowercase()
            .contains("authorization: bearer tok_asr_loopback_secret")
    );
}

#[test]
fn voice_router_matches_explicit_mentions_and_falls_back_cleanly() {
    let topology = build_sample_topology();
    let now = TimestampMs::from_epoch_ms(20_000);

    // Explicit display-name mention routes directly to GameCore, ignoring focused Rendering.
    let ctx = VoiceRoutingContext {
        focused_node: Some(NodeId::parse("source/rendering").unwrap()),
        last_announced_node: None,
        latest_red_node: None,
    };
    let plan = route_voice_transcript(
        &topology,
        "Tell GameCore to extract a generic attribute modifier",
        &ctx,
        now,
    )
    .unwrap();
    assert_eq!(
        plan.targets,
        vec![NodeId::parse("source/game-core").unwrap()]
    );
    assert_eq!(
        plan.reason,
        VoiceRouteReason::ExplicitMention {
            matched_tokens: vec!["GameCore".to_owned()]
        }
    );
    assert_eq!(plan.envelopes.len(), 1);
    assert_eq!(
        plan.envelopes[0].sender,
        SenderIdentity::boss(BossTrigger::VoiceCommand, None)
    );
    assert!(
        plan.envelopes[0]
            .format_rendered()
            .contains("FROM: BOSS (voice_command)")
    );

    // Multi-node mention preserves spoken order (Rendering then source/game-core).
    let multi = route_voice_transcript(
        &topology,
        "Ask Rendering and source/game-core to align the frame contract",
        &VoiceRoutingContext::default(),
        now,
    )
    .unwrap();
    assert_eq!(
        multi.targets,
        vec![
            NodeId::parse("source/rendering").unwrap(),
            NodeId::parse("source/game-core").unwrap(),
        ]
    );

    // Mentioning a Frozen node returns explicit error instead of silently misrouting.
    let frozen_err =
        route_voice_transcript(&topology, "Tell ThirdParty to upgrade zlib", &ctx, now)
            .unwrap_err();
    assert!(matches!(
        frozen_err,
        VoiceRouteError::MentionedNodeHasNoAgent { mode: "frozen", .. }
    ));

    // No explicit mention -> falls back to focused node.
    let focused_plan =
        route_voice_transcript(&topology, "Pause and summarize your diff", &ctx, now).unwrap();
    assert_eq!(
        focused_plan.targets,
        vec![NodeId::parse("source/rendering").unwrap()]
    );
    assert_eq!(focused_plan.reason, VoiceRouteReason::FocusedFallback);

    // No focused/last-announced -> falls back to latest Red node.
    let red_ctx = VoiceRoutingContext {
        focused_node: None,
        last_announced_node: None,
        latest_red_node: Some(NodeId::parse("source/game-core").unwrap()),
    };
    let red_plan = route_voice_transcript(&topology, "Approved, proceed", &red_ctx, now).unwrap();
    assert_eq!(
        red_plan.targets,
        vec![NodeId::parse("source/game-core").unwrap()]
    );
    assert_eq!(red_plan.reason, VoiceRouteReason::LatestRedFallback);
}

#[test]
fn voice_router_handles_bilingual_mentions_and_word_boundaries() {
    let topology = build_sample_topology();
    let now = TimestampMs::from_epoch_ms(21_000);
    let ctx = VoiceRoutingContext {
        focused_node: Some(NodeId::parse("source/rendering").unwrap()),
        last_announced_node: None,
        latest_red_node: None,
    };

    // Bilingual Chinese dictation mentioning an English display name routes cleanly, while
    // longer identifier substrings do not false-match.
    let zh_plan = route_voice_transcript(
        &topology,
        "让GameCore先别打特例补丁，抽干净通用属性修改器",
        &ctx,
        now,
    )
    .unwrap();
    assert_eq!(
        zh_plan.targets,
        vec![NodeId::parse("source/game-core").unwrap()]
    );
    assert!(matches!(
        zh_plan.reason,
        VoiceRouteReason::ExplicitMention { .. }
    ));

    let non_boundary = route_voice_transcript(
        &topology,
        "Do not confuse GameCoreTools with a node mention",
        &ctx,
        now,
    )
    .unwrap();
    assert_eq!(non_boundary.reason, VoiceRouteReason::FocusedFallback);
    assert_eq!(
        non_boundary.targets,
        vec![NodeId::parse("source/rendering").unwrap()]
    );
}

#[test]
fn hotkey_spec_parses_alt_space_and_rejects_malformed_shortcuts() {
    let default_key = HotkeySpec::default_ptt();
    assert_eq!(default_key.canonical_string(), "Alt+Space");
    assert_eq!(default_key.modifiers(), &[ModifierKey::Alt]);
    assert_eq!(default_key.primary_key(), "Space");

    let custom = HotkeySpec::parse("shift + ctrl + f9").unwrap();
    assert_eq!(custom.canonical_string(), "Ctrl+Shift+F9");

    assert_eq!(HotkeySpec::parse(""), Err(HotkeyError::Empty));
    assert!(matches!(
        HotkeySpec::parse("Alt+Alt+Space"),
        Err(HotkeyError::DuplicateModifier { .. })
    ));
    assert!(matches!(
        HotkeySpec::parse("Ctrl+Alt"),
        Err(HotkeyError::MissingPrimaryKey { .. })
    ));
    assert!(matches!(
        HotkeySpec::parse("Alt+A+B"),
        Err(HotkeyError::MultiplePrimaryKeys { .. })
    ));
}

struct RecordingSpeechBackend {
    spoken: Arc<Mutex<Vec<(String, usize)>>>,
}

impl SpeechBackend for RecordingSpeechBackend {
    fn backend_name(&self) -> &'static str {
        "mock-winrt"
    }

    fn speak_blocking(&mut self, request: SpeechRequest) -> Result<SpeakOutcome, TtsError> {
        self.spoken
            .lock()
            .unwrap()
            .push((request.text.as_str().to_owned(), request.voice_slot.0));
        Ok(SpeakOutcome {
            utterance_id: request.utterance_id,
            backend: self.backend_name(),
            voice_used: Some("Mock Voice".to_owned()),
        })
    }
}

#[test]
fn tts_worker_transfers_requests_by_value_and_executes_off_calling_thread() {
    let spoken = Arc::new(Mutex::new(Vec::new()));
    let backend = RecordingSpeechBackend {
        spoken: Arc::clone(&spoken),
    };
    let mut worker = WinRtTtsWorker::spawn_with_backend(backend).unwrap();

    let node_id = NodeId::parse("source/game-core").unwrap();
    let req = SpeechRequest::new(
        NonEmptyText::parse("utt_000001").unwrap(),
        NonEmptyText::parse("GameCore red alert: review boundary").unwrap(),
        VoiceSlotIndex::for_node(&node_id),
    );
    let ticket = worker.submit(req).unwrap();
    let outcome = ticket.wait_timeout(Duration::from_secs(3)).unwrap();
    assert_eq!(outcome.backend, "mock-winrt");
    assert_eq!(outcome.utterance_id.as_str(), "utt_000001");

    let recorded = spoken.lock().unwrap();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].0, "GameCore red alert: review boundary");
    assert_eq!(recorded[0].1, VoiceSlotIndex::for_node(&node_id).0);

    worker.shutdown();
    let after_shutdown = worker.submit(SpeechRequest::new(
        NonEmptyText::parse("utt_000002").unwrap(),
        NonEmptyText::parse("After shutdown").unwrap(),
        VoiceSlotIndex(0),
    ));
    assert!(matches!(after_shutdown, Err(TtsError::WorkerClosed)));
}
