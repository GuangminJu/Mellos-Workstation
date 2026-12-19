use std::num::NonZeroU8;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use mellos_core::data::identity::{BossTrigger, SenderIdentity};
use mellos_core::data::node::{AgentKind, NodeId};
use mellos_core::data::paths::{RelDirPath, RelFilePath, RepoRoot};
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::thought::{
    NodeGateState, NodeRuntimeState, ParticipationMode, PulseColor, Thought, ThoughtCategory,
    ThoughtId, ThoughtLevel, ThoughtOption, ThoughtParams, ThoughtStatus,
};
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::tree::TreeTopology;
use mellos_core::data::waiver::{
    BossApprovalProof, WaiverError, WaiverId, WaiverRequest, WaiverRequestParams,
};
use mellos_core::data::work_order::{
    NewWorkOrderParams, OrderGroupId, OrderKind, OrderState, RejectionPayload, WorkOrder,
    WorkOrderId,
};
use mellos_core::parse::node_parser::parse_node_toml;
use mellos_core::rules::build_attribution::{
    AttributedDiagnostic, BuildDiagnostic, DiagnosticAttribution, DiagnosticSeverity,
};
use mellos_core::rules::pulse_routing::compute_tree_pulses;
use mellos_core::rules::work_order_transition::{WorkOrderEvent, transition_work_order};
use mellos_store::approvals::{
    ApprovalId, ApprovalRepository, ApprovalStatus, DirectoryDeleteApproval, WaiverRecordState,
};
use mellos_store::db::StoreConnection;
use mellos_store::error::StoreError;
use mellos_store::metrics_repo::{
    AntiDemoCategory, AntiDemoFindingRecord, AntiDemoSeverity, BuildRunKind, BuildRunRecord,
    BuildRunStatus, IllegalDependencyRecord, MetricSnapshotRecord, MetricsRepository,
    SandboxViolationRecord,
};
use mellos_store::migrations::CURRENT_SCHEMA_VERSION;
use mellos_store::sessions::{SessionKey, SessionRecord, SessionRepository};
use mellos_store::thoughts::{
    ConflictRulingAction, ConflictRulingRecord, ThoughtReplyRecord, ThoughtRepository,
};
use mellos_store::timeline::{
    DecisionTimelineEntry, TimelineEntryId, TimelineEventKind, TimelineRepository,
};
use mellos_store::work_orders::{NewHistoryEntry, WorkOrderRepository};
use mellos_store::workspaces::{WorkspaceId, WorkspaceRecord, WorkspaceRepository};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

struct TempDbFile {
    path: PathBuf,
}

impl TempDbFile {
    fn create(label: &str) -> Self {
        let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("mellos_store_{label}_{pid}_{id}.sqlite"));
        Self { path }
    }
}

impl Drop for TempDbFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let mut wal = self.path.as_os_str().to_os_string();
        wal.push("-wal");
        let _ = std::fs::remove_file(wal);
        let mut shm = self.path.as_os_str().to_os_string();
        shm.push("-shm");
        let _ = std::fs::remove_file(shm);
    }
}

fn sample_tree() -> TreeTopology {
    TreeTopology::build(vec![
        parse_node_toml(
            RelDirPath::root(),
            r#"
schema_version = 1
id = "root"
display_name = "AGame"
mode = "unit"
agent = "agy"
"#,
        )
        .unwrap(),
        parse_node_toml(
            RelDirPath::parse("Source").unwrap(),
            r#"
schema_version = 1
id = "source"
display_name = "Source"
mode = "unit"
agent = "claude"
"#,
        )
        .unwrap(),
        parse_node_toml(
            RelDirPath::parse("Source/GameCore").unwrap(),
            r#"
schema_version = 1
id = "source/game-core"
display_name = "GameCore"
mode = "unit"
agent = "agy"
"#,
        )
        .unwrap(),
    ])
    .unwrap()
}

fn seed_workspace(
    store: &StoreConnection,
    ws_id: &WorkspaceId,
    branch: &NonEmptyText,
    now: TimestampMs,
) {
    WorkspaceRepository::new(store.conn())
        .upsert(&WorkspaceRecord {
            id: ws_id.clone(),
            name: NonEmptyText::parse("AGame").unwrap(),
            repo_root: RepoRoot::parse(r"C:\Projects\AGame").unwrap(),
            active_branch: branch.clone(),
            participation_mode: ParticipationMode::Lead,
            emergency_brake_active: false,
            emergency_brake_reason: None,
            boss_familiarity: None,
            created_at: now,
            updated_at: now,
        })
        .unwrap();
}

fn seed_pre_crash_battlefield(path: &std::path::Path, ws_id: &WorkspaceId, t1: TimestampMs) {
    let branch_main = NonEmptyText::parse("main").unwrap();
    let branch_feat = NonEmptyText::parse("feat/modifiers").unwrap();
    let gc_node = NodeId::parse("source/game-core").unwrap();

    let store = StoreConnection::open(path).expect("open WAL db");
    assert_eq!(store.journal_mode().unwrap().to_lowercase(), "wal");
    assert_eq!(store.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);

    WorkspaceRepository::new(store.conn())
        .upsert(&WorkspaceRecord {
            id: ws_id.clone(),
            name: NonEmptyText::parse("AGame").unwrap(),
            repo_root: RepoRoot::parse(r"C:\Projects\AGame").unwrap(),
            active_branch: branch_main.clone(),
            participation_mode: ParticipationMode::Lead,
            emergency_brake_active: true,
            emergency_brake_reason: Some(NonEmptyText::parse("Reviewing contract churn").unwrap()),
            boss_familiarity: None,
            created_at: t1,
            updated_at: t1,
        })
        .unwrap();

    let sess_repo = SessionRepository::new(store.conn());
    sess_repo
        .upsert(&SessionRecord {
            key: SessionKey {
                workspace_id: ws_id.clone(),
                branch: branch_main.clone(),
                node_id: gc_node.clone(),
            },
            agent: AgentKind::Agy,
            session_id: Some(NonEmptyText::parse("conv_main_01").unwrap()),
            last_seen_commit: Some(NonEmptyText::parse("abc1234").unwrap()),
            base_commit: Some(NonEmptyText::parse("abc1234").unwrap()),
            handoff_summary: Some(
                NonEmptyText::parse("Objective: extract modifier table").unwrap(),
            ),
            runtime_state: NodeRuntimeState::Working,
            gate_state: NodeGateState::SoftPaused {
                thought_id: ThoughtId::parse("tht_red_01").unwrap(),
                reason: NonEmptyText::parse("Third special-case weapon slot patch").unwrap(),
            },
            crash_recovery_pending: false,
            updated_at: t1,
        })
        .unwrap();

    sess_repo
        .upsert(&SessionRecord {
            key: SessionKey {
                workspace_id: ws_id.clone(),
                branch: branch_feat,
                node_id: gc_node.clone(),
            },
            agent: AgentKind::Codex,
            session_id: Some(NonEmptyText::parse("codex_feat_99").unwrap()),
            last_seen_commit: Some(NonEmptyText::parse("def5678").unwrap()),
            base_commit: None,
            handoff_summary: None,
            runtime_state: NodeRuntimeState::Dormant,
            gate_state: NodeGateState::Open,
            crash_recovery_pending: false,
            updated_at: t1,
        })
        .unwrap();

    let red = Thought::new(ThoughtParams {
        id: ThoughtId::parse("tht_red_01").unwrap(),
        node_id: gc_node.clone(),
        level: ThoughtLevel::Red,
        category: ThoughtCategory::GeneralityErosion,
        summary: "Third special-case weapon slot patch erodes generality.".to_owned(),
        evidence: vec![RelFilePath::parse("Source/GameCore/Slot.cpp").unwrap()],
        options: vec![ThoughtOption {
            id: NonEmptyText::parse("opt_generic").unwrap(),
            label: NonEmptyText::parse("Extract generic modifier").unwrap(),
            tradeoff: NonEmptyText::parse("+1 round now, cleaner long term").unwrap(),
        }],
        related_order_id: None,
        status: ThoughtStatus::Open,
        created_at: t1,
    })
    .unwrap();
    ThoughtRepository::new(store.conn())
        .insert(ws_id, &branch_main, &red)
        .unwrap();

    // Pending waiver request survives reboot for War Room triage
    let pending_req = WaiverRequest::new(WaiverRequestParams {
        id: WaiverId::parse("wvr_pending_reboot").unwrap(),
        node_id: gc_node,
        rule: NonEmptyText::parse("contract_write").unwrap(),
        reason: NonEmptyText::parse("Temporary header migration").unwrap(),
        scope_files: vec![RelFilePath::parse("Source/Shared/Attr.h").unwrap()],
        expires_at: TimestampMs::from_epoch_ms(t1.as_epoch_ms() + 86_400_000),
        requested_at: t1,
    })
    .unwrap();
    ApprovalRepository::new(store.conn())
        .insert_waiver_request(ws_id, &pending_req)
        .unwrap();
}

#[test]
fn wal_mode_and_battlefield_reboot_restoration_preserve_pulse_sessions_waivers_and_brake() {
    let temp = TempDbFile::create("reboot");
    let ws_id = WorkspaceId::parse("ws_agame").unwrap();
    let branch_main = NonEmptyText::parse("main").unwrap();
    let branch_feat = NonEmptyText::parse("feat/modifiers").unwrap();
    let gc_node = NodeId::parse("source/game-core").unwrap();
    let t1 = TimestampMs::from_epoch_ms(1_766_114_500_000);
    let t2 = TimestampMs::from_epoch_ms(1_766_114_600_000);

    seed_pre_crash_battlefield(&temp.path, &ws_id, t1);

    let store = StoreConnection::open(&temp.path).expect("reopen WAL db");
    assert_eq!(store.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);

    let restored_ws = WorkspaceRepository::new(store.conn())
        .get(&ws_id)
        .unwrap()
        .expect("workspace restored");
    assert!(restored_ws.emergency_brake_active);
    assert_eq!(restored_ws.repo_root.as_str(), "C:/Projects/AGame");

    let sess_repo = SessionRepository::new(store.conn());
    assert_eq!(
        sess_repo
            .mark_orphaned_working_sessions_for_recovery(&ws_id, t2)
            .unwrap(),
        1
    );

    let main_session = sess_repo
        .get(&SessionKey {
            workspace_id: ws_id.clone(),
            branch: branch_main.clone(),
            node_id: gc_node.clone(),
        })
        .unwrap()
        .expect("main branch session restored");
    assert_eq!(main_session.runtime_state, NodeRuntimeState::Dormant);
    assert!(main_session.crash_recovery_pending);
    assert!(matches!(
        main_session.gate_state,
        NodeGateState::SoftPaused { .. }
    ));

    let feat_session = sess_repo
        .get(&SessionKey {
            workspace_id: ws_id.clone(),
            branch: branch_feat,
            node_id: gc_node.clone(),
        })
        .unwrap()
        .expect("feat branch session restored");
    assert_eq!(feat_session.agent, AgentKind::Codex);
    assert!(!feat_session.crash_recovery_pending);

    let active_thoughts = ThoughtRepository::new(store.conn())
        .list_active_for_pulse_recovery(&ws_id, &branch_main)
        .unwrap();
    let pulses = compute_tree_pulses(&sample_tree(), &active_thoughts);
    assert_eq!(pulses[&gc_node].own_color, PulseColor::Red);
    assert_eq!(
        pulses[&NodeId::parse("root").unwrap()].effective_color,
        PulseColor::Red
    );

    let pending_waivers = ApprovalRepository::new(store.conn())
        .list_pending_waivers(&ws_id)
        .unwrap();
    assert_eq!(pending_waivers.len(), 1);
    assert_eq!(pending_waivers[0].id().as_str(), "wvr_pending_reboot");
}

#[test]
fn work_orders_linked_groups_and_history_round_trip() {
    let store = StoreConnection::open_in_memory().expect("in-memory store");
    let ws_id = WorkspaceId::parse("ws_agame").unwrap();
    let branch = NonEmptyText::parse("main").unwrap();
    let source = NodeId::parse("source").unwrap();
    let game_core = NodeId::parse("source/game-core").unwrap();
    let rendering = NodeId::parse("source/rendering").unwrap();
    let t0 = TimestampMs::from_epoch_ms(10_000);
    let t1 = TimestampMs::from_epoch_ms(20_000);

    seed_workspace(&store, &ws_id, &branch, t0);

    let order_repo = WorkOrderRepository::new(store.conn());
    let group_id = OrderGroupId::parse("grp_contract_v2").unwrap();
    let ord1 = WorkOrder::open(NewWorkOrderParams {
        id: WorkOrderId::parse("ord_01").unwrap(),
        group_id: Some(group_id.clone()),
        kind: OrderKind::Delegation,
        from_node: source.clone(),
        to_node: game_core.clone(),
        title: NonEmptyText::parse("Adopt AttributeSet v2").unwrap(),
        intent: NonEmptyText::parse("Migrate damage formulas").unwrap(),
        acceptance_criteria: vec![NonEmptyText::parse("All unit tests pass").unwrap()],
        created_at: t0,
    })
    .unwrap();
    let ord2 = WorkOrder::open(NewWorkOrderParams {
        id: WorkOrderId::parse("ord_02").unwrap(),
        group_id: Some(group_id.clone()),
        kind: OrderKind::Delegation,
        from_node: source,
        to_node: rendering,
        title: NonEmptyText::parse("Render AttributeSet v2 HUD").unwrap(),
        intent: NonEmptyText::parse("Update stat bars").unwrap(),
        acceptance_criteria: vec![NonEmptyText::parse("Zero deprecated calls").unwrap()],
        created_at: t0,
    })
    .unwrap();

    order_repo.insert(&ws_id, &branch, &ord1).unwrap();
    order_repo.insert(&ws_id, &branch, &ord2).unwrap();

    let rejected = transition_work_order(
        &ord1,
        WorkOrderEvent::Reject {
            by: game_core,
            payload: RejectionPayload::parse(
                "CHARTER §4 generality erosion",
                "Extract AttributeModifier",
                "+1 round, prevents duplication",
            )
            .unwrap(),
            at: t1,
        },
        NonZeroU8::new(3).unwrap(),
    )
    .unwrap();
    order_repo.update(&rejected.updated).unwrap();
    order_repo
        .append_history(&NewHistoryEntry {
            workspace_id: ws_id.clone(),
            order_id: ord1.id().clone(),
            event_kind: NonEmptyText::parse("reject").unwrap(),
            actor_label: NonEmptyText::parse("source/game-core").unwrap(),
            detail: NonEmptyText::parse("CHARTER §4 generality erosion").unwrap(),
            round_count: 0,
            created_at: t1,
        })
        .unwrap();

    let grouped = order_repo.list_by_group(&ws_id, &group_id).unwrap();
    assert_eq!(grouped.len(), 2);
    assert!(matches!(grouped[0].state(), OrderState::Rejected { .. }));
    assert_eq!(order_repo.list_history(ord1.id()).unwrap().len(), 1);
}

#[test]
fn thought_replies_and_conflict_rulings_round_trip() {
    let store = StoreConnection::open_in_memory().expect("in-memory store");
    let ws_id = WorkspaceId::parse("ws_agame").unwrap();
    let branch = NonEmptyText::parse("main").unwrap();
    let source = NodeId::parse("source").unwrap();
    let game_core = NodeId::parse("source/game-core").unwrap();
    let t1 = TimestampMs::from_epoch_ms(20_000);
    let t2 = TimestampMs::from_epoch_ms(30_000);

    seed_workspace(&store, &ws_id, &branch, t1);

    let thought_repo = ThoughtRepository::new(store.conn());
    let thought = Thought::new(ThoughtParams {
        id: ThoughtId::parse("tht_conflict").unwrap(),
        node_id: game_core.clone(),
        level: ThoughtLevel::Red,
        category: ThoughtCategory::GeneralityErosion,
        summary: "Order #1 conflicts with generic modifier invariant.".to_owned(),
        evidence: vec![RelFilePath::parse("Source/GameCore/Damage.cpp").unwrap()],
        options: vec![],
        related_order_id: Some(WorkOrderId::parse("ord_01").unwrap()),
        status: ThoughtStatus::Open,
        created_at: t1,
    })
    .unwrap();
    thought_repo.insert(&ws_id, &branch, &thought).unwrap();
    thought_repo
        .add_reply(&ThoughtReplyRecord {
            id: NonEmptyText::parse("rep_01").unwrap(),
            workspace_id: ws_id.clone(),
            thought_id: thought.id().clone(),
            sender_role: NonEmptyText::parse("boss").unwrap(),
            message: NonEmptyText::parse("Extract generic modifier; agreed.").unwrap(),
            attachment_ids: vec![NonEmptyText::parse("att_01").unwrap()],
            created_at: t2,
        })
        .unwrap();
    thought_repo
        .record_conflict_ruling(&ConflictRulingRecord {
            id: NonEmptyText::parse("rul_01").unwrap(),
            workspace_id: ws_id.clone(),
            branch: branch.clone(),
            thought_id: thought.id().clone(),
            work_order_id: Some(WorkOrderId::parse("ord_01").unwrap()),
            action: ConflictRulingAction::OverrideParent,
            ruling: NonEmptyText::parse("Override parent order; grant 1 round.").unwrap(),
            notified_nodes: vec![source, game_core],
            created_at: t2,
        })
        .unwrap();
    assert_eq!(thought_repo.list_replies(thought.id()).unwrap().len(), 1);
    assert_eq!(
        thought_repo
            .list_conflict_rulings(&ws_id, &branch)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn directory_delete_approvals_round_trip() {
    let store = StoreConnection::open_in_memory().expect("in-memory store");
    let ws_id = WorkspaceId::parse("ws_agame").unwrap();
    let branch = NonEmptyText::parse("main").unwrap();
    let source = NodeId::parse("source").unwrap();
    let t0 = TimestampMs::from_epoch_ms(10_000);
    let t1 = TimestampMs::from_epoch_ms(20_000);
    let t2 = TimestampMs::from_epoch_ms(30_000);

    seed_workspace(&store, &ws_id, &branch, t0);
    let approval_repo = ApprovalRepository::new(store.conn());

    let apr_id = ApprovalId::parse("apr_01").unwrap();
    approval_repo
        .insert_delete_approval(&DirectoryDeleteApproval {
            id: apr_id.clone(),
            workspace_id: ws_id.clone(),
            requested_by_node: source,
            target_rel_path: RelDirPath::parse("Source/OldModule").unwrap(),
            target_node_id: Some(NodeId::parse("source/old-module").unwrap()),
            is_non_empty: true,
            is_managed: true,
            file_count: 12,
            reason: NonEmptyText::parse("Replaced by GameCore").unwrap(),
            status: ApprovalStatus::PendingBoss,
            decision_note: None,
            decided_at: None,
            created_at: t1,
        })
        .unwrap();
    assert_eq!(
        approval_repo
            .list_pending_delete_approvals(&ws_id)
            .unwrap()
            .len(),
        1
    );
    approval_repo
        .decide_delete_approval(
            &apr_id,
            ApprovalStatus::Approved,
            Some(&NonEmptyText::parse("Confirmed unused").unwrap()),
            t2,
        )
        .unwrap();
    assert_eq!(
        approval_repo
            .list_pending_delete_approvals(&ws_id)
            .unwrap()
            .len(),
        0
    );
}

#[test]
fn pending_approved_and_rejected_waiver_lifecycle_enforces_boss_authority() {
    let store = StoreConnection::open_in_memory().expect("in-memory store");
    let ws_id = WorkspaceId::parse("ws_agame").unwrap();
    let branch = NonEmptyText::parse("main").unwrap();
    let source = NodeId::parse("source").unwrap();
    let game_core = NodeId::parse("source/game-core").unwrap();
    let t0 = TimestampMs::from_epoch_ms(10_000);
    let t1 = TimestampMs::from_epoch_ms(20_000);
    let t2 = TimestampMs::from_epoch_ms(30_000);
    let expires = TimestampMs::from_epoch_ms(90_000);

    seed_workspace(&store, &ws_id, &branch, t0);
    let approval_repo = ApprovalRepository::new(store.conn());

    let wvr1_id = WaiverId::parse("wvr_01").unwrap();
    let req1 = WaiverRequest::new(WaiverRequestParams {
        id: wvr1_id.clone(),
        node_id: game_core.clone(),
        rule: NonEmptyText::parse("contract_write").unwrap(),
        reason: NonEmptyText::parse("Add v2 field").unwrap(),
        scope_files: vec![RelFilePath::parse("Source/Shared/Attr.h").unwrap()],
        expires_at: expires,
        requested_at: t0,
    })
    .unwrap();
    approval_repo.insert_waiver_request(&ws_id, &req1).unwrap();
    assert_eq!(approval_repo.list_pending_waivers(&ws_id).unwrap().len(), 1);
    assert_eq!(
        approval_repo.list_active_waivers(&ws_id, t1).unwrap().len(),
        0
    );

    let boss = SenderIdentity::boss(BossTrigger::TriageApproval, None);
    let proof = BossApprovalProof::issue_by_boss(
        &boss,
        NonEmptyText::parse("Temporary shared header bridge").unwrap(),
        t1,
    )
    .unwrap();
    let approved = approval_repo.approve_waiver(&wvr1_id, proof, None).unwrap();
    assert_eq!(approved.id(), &wvr1_id);
    assert_eq!(approval_repo.list_pending_waivers(&ws_id).unwrap().len(), 0);
    assert_eq!(
        approval_repo.list_active_waivers(&ws_id, t2).unwrap().len(),
        1
    );
    assert_eq!(
        approval_repo
            .list_active_waivers(&ws_id, expires)
            .unwrap()
            .len(),
        0
    );

    let wvr2_id = WaiverId::parse("wvr_02").unwrap();
    let req2 = WaiverRequest::new(WaiverRequestParams {
        id: wvr2_id.clone(),
        node_id: game_core,
        rule: NonEmptyText::parse("frozen_write").unwrap(),
        reason: NonEmptyText::parse("Patch vendor header").unwrap(),
        scope_files: vec![RelFilePath::parse("ThirdParty/vendor.h").unwrap()],
        expires_at: expires,
        requested_at: t0,
    })
    .unwrap();
    approval_repo.insert_waiver_request(&ws_id, &req2).unwrap();

    let manager_sender = SenderIdentity::manager(source);
    assert!(matches!(
        approval_repo.reject_waiver(
            &wvr2_id,
            &manager_sender,
            &NonEmptyText::parse("no").unwrap(),
            t2
        ),
        Err(StoreError::WaiverInvariant(
            WaiverError::BossAuthorityRequired
        ))
    ));
    approval_repo
        .reject_waiver(
            &wvr2_id,
            &boss,
            &NonEmptyText::parse("Fix boundary instead of waiving").unwrap(),
            t2,
        )
        .unwrap();
    let rejected_rec = approval_repo.get_waiver(&wvr2_id).unwrap().unwrap();
    assert!(matches!(
        rejected_rec.state,
        WaiverRecordState::Rejected { .. }
    ));
    assert_eq!(approval_repo.list_all_waivers(&ws_id).unwrap().len(), 2);
}

#[test]
fn causal_timeline_and_negative_timestamp_corruption_detection() {
    let store = StoreConnection::open_in_memory().expect("in-memory store");
    let ws_id = WorkspaceId::parse("ws_agame").unwrap();
    let branch = NonEmptyText::parse("main").unwrap();
    let game_core = NodeId::parse("source/game-core").unwrap();
    let t1 = TimestampMs::from_epoch_ms(20_000);
    let t2 = TimestampMs::from_epoch_ms(30_000);

    seed_workspace(&store, &ws_id, &branch, t1);

    let timeline_repo = TimelineRepository::new(store.conn());
    let tl_id = TimelineEntryId::parse("tl_01").unwrap();
    let tht_id = ThoughtId::parse("tht_conflict").unwrap();
    timeline_repo
        .append(&DecisionTimelineEntry {
            id: tl_id.clone(),
            workspace_id: ws_id.clone(),
            branch,
            node_id: game_core,
            kind: TimelineEventKind::ConflictRuled,
            summary: NonEmptyText::parse("BOSS ruled to extract generic modifier").unwrap(),
            thought_id: Some(tht_id.clone()),
            work_order_id: Some(WorkOrderId::parse("ord_01").unwrap()),
            group_id: Some(OrderGroupId::parse("grp_contract_v2").unwrap()),
            waiver_id: None,
            commit_hash: None,
            actor_label: NonEmptyText::parse("BOSS").unwrap(),
            created_at: t2,
        })
        .unwrap();
    timeline_repo
        .attach_commit_hash(&tl_id, &NonEmptyText::parse("9f8e7d6c").unwrap())
        .unwrap();
    assert_eq!(
        timeline_repo.list_by_thought(&ws_id, &tht_id).unwrap()[0]
            .commit_hash
            .as_ref()
            .map(NonEmptyText::as_str),
        Some("9f8e7d6c")
    );

    store
        .conn()
        .execute(
            "UPDATE workspaces SET updated_at_ms = -5 WHERE id = ?1",
            [ws_id.as_str()],
        )
        .unwrap();
    assert!(matches!(
        WorkspaceRepository::new(store.conn()).get(&ws_id),
        Err(StoreError::CorruptRecord {
            table: "workspaces",
            column: "updated_at_ms",
            ..
        })
    ));
}

#[test]
fn typed_metric_snapshots_and_build_run_diagnostics_round_trip() {
    let store = StoreConnection::open_in_memory().expect("in-memory store");
    let ws_id = WorkspaceId::parse("ws_agame").unwrap();
    let branch = NonEmptyText::parse("main").unwrap();
    let game_core = NodeId::parse("source/game-core").unwrap();
    let shared = NodeId::parse("source/shared").unwrap();
    let sandbox = NodeId::parse("prototypes").unwrap();
    let t1 = TimestampMs::from_epoch_ms(20_000);
    let t2 = TimestampMs::from_epoch_ms(30_000);

    seed_workspace(&store, &ws_id, &branch, t1);

    let metrics_repo = MetricsRepository::new(store.conn());
    metrics_repo
        .insert_snapshot(&MetricSnapshotRecord {
            id: NonEmptyText::parse("met_01").unwrap(),
            workspace_id: ws_id.clone(),
            branch: branch.clone(),
            node_id: game_core.clone(),
            orders_7d: 5,
            red_alerts_7d: 1,
            rejections_7d: 1,
            boundary_blocks_7d: 0,
            expired_waivers: 0,
            max_function_lines_delta: 8,
            max_nesting_delta: 0,
            short_function_ratio: 0.12,
            todo_hack_demo_delta: 0,
            illegal_deps: vec![IllegalDependencyRecord {
                from_node: game_core.clone(),
                to_node: NodeId::parse("source/rendering").unwrap(),
                file_path: RelFilePath::parse("Source/GameCore/Slot.cpp").unwrap(),
                detail: NonEmptyText::parse("Forbidden #include of Rendering").unwrap(),
            }],
            sandbox_violations: vec![SandboxViolationRecord {
                source_file: RelFilePath::parse("Source/GameCore/Slot.cpp").unwrap(),
                referenced_sandbox: sandbox,
                referenced_path: RelFilePath::parse("Prototypes/Test.h").unwrap(),
            }],
            anti_demo_findings: vec![AntiDemoFindingRecord {
                severity: AntiDemoSeverity::Warning,
                category: AntiDemoCategory::HardcodeBranch,
                rel_path: RelFilePath::parse("Source/GameCore/Slot.cpp").unwrap(),
                line: Some(88),
                summary: NonEmptyText::parse("Hardcoded item ID 4002").unwrap(),
                reviewer_agent: AgentKind::Codex,
            }],
            captured_at: t2,
        })
        .unwrap();
    let latest = metrics_repo
        .latest_snapshot(&ws_id, &game_core)
        .unwrap()
        .unwrap();
    assert_eq!(latest.illegal_deps.len(), 1);
    assert_eq!(latest.sandbox_violations.len(), 1);
    assert_eq!(
        latest.anti_demo_findings[0].category,
        AntiDemoCategory::HardcodeBranch
    );

    metrics_repo
        .insert_build_run(&BuildRunRecord {
            id: NonEmptyText::parse("bld_01").unwrap(),
            workspace_id: ws_id.clone(),
            branch,
            requested_by_node: game_core,
            kind: BuildRunKind::BuildAndTest,
            command: NonEmptyText::parse("cargo test --workspace").unwrap(),
            status: BuildRunStatus::Failed,
            exit_code: Some(1),
            duration_ms: Some(3250),
            self_error_count: 0,
            contract_breakage_count: 1,
            cross_node_error_count: 0,
            sandbox_leak_count: 0,
            diagnostics: vec![AttributedDiagnostic {
                diagnostic: BuildDiagnostic {
                    file: RelFilePath::parse("Source/Shared/Attr.h").unwrap(),
                    line: Some(14),
                    column: Some(5),
                    severity: DiagnosticSeverity::Error,
                    message: NonEmptyText::parse("ABI signature mismatch").unwrap(),
                },
                owner_node: shared.clone(),
                attribution: DiagnosticAttribution::ContractBreakage {
                    contract_node: shared,
                },
            }],
            started_at: t1,
            finished_at: Some(t2),
        })
        .unwrap();
    let runs = metrics_repo.list_build_runs(&ws_id).unwrap();
    assert_eq!(runs[0].diagnostics.len(), 1);
    assert!(matches!(
        runs[0].diagnostics[0].attribution,
        DiagnosticAttribution::ContractBreakage { .. }
    ));
}

#[test]
fn latest_launched_branch_tracks_most_recent_launched_session_across_branches() {
    let store = StoreConnection::open_in_memory().expect("in-memory store");
    let ws_id = WorkspaceId::parse("ws_agame").unwrap();
    let main_branch = NonEmptyText::parse("main").unwrap();
    let feat_branch = NonEmptyText::parse("feat/combat").unwrap();
    let game_core = NodeId::parse("source/game-core").unwrap();
    let t1 = TimestampMs::from_epoch_ms(10_000);
    let t2 = TimestampMs::from_epoch_ms(20_000);

    seed_workspace(&store, &ws_id, &main_branch, t1);
    let session_repo = SessionRepository::new(store.conn());

    // Dormant row with no session_id is ignored.
    session_repo
        .upsert(&SessionRecord {
            key: SessionKey {
                workspace_id: ws_id.clone(),
                branch: main_branch.clone(),
                node_id: game_core.clone(),
            },
            agent: AgentKind::Agy,
            session_id: None,
            last_seen_commit: None,
            base_commit: None,
            handoff_summary: None,
            runtime_state: NodeRuntimeState::Dormant,
            gate_state: NodeGateState::Open,
            crash_recovery_pending: false,
            updated_at: t1,
        })
        .unwrap();
    assert_eq!(
        session_repo
            .latest_launched_branch_for_node(&ws_id, &game_core)
            .unwrap(),
        None
    );

    // Launch on main at t1, then launch on feat/combat at t2 -> returns feat/combat.
    session_repo
        .upsert(&SessionRecord {
            key: SessionKey {
                workspace_id: ws_id.clone(),
                branch: main_branch,
                node_id: game_core.clone(),
            },
            agent: AgentKind::Agy,
            session_id: Some(NonEmptyText::parse("launch_main").unwrap()),
            last_seen_commit: None,
            base_commit: None,
            handoff_summary: None,
            runtime_state: NodeRuntimeState::Dormant,
            gate_state: NodeGateState::Open,
            crash_recovery_pending: false,
            updated_at: t1,
        })
        .unwrap();
    session_repo
        .upsert(&SessionRecord {
            key: SessionKey {
                workspace_id: ws_id.clone(),
                branch: feat_branch.clone(),
                node_id: game_core.clone(),
            },
            agent: AgentKind::Agy,
            session_id: Some(NonEmptyText::parse("launch_feat").unwrap()),
            last_seen_commit: None,
            base_commit: None,
            handoff_summary: None,
            runtime_state: NodeRuntimeState::Dormant,
            gate_state: NodeGateState::Open,
            crash_recovery_pending: false,
            updated_at: t2,
        })
        .unwrap();

    assert_eq!(
        session_repo
            .latest_launched_branch_for_node(&ws_id, &game_core)
            .unwrap(),
        Some(feat_branch)
    );
}
