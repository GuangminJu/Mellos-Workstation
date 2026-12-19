use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Multipart, Path, Query, Request, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post, put};
use axum::{Json, Router};
use base64::Engine as _;
use mellos_core::data::identity::{BossTrigger, SenderIdentity};
use mellos_core::data::node::{AgentKind, NodeId};
use mellos_store::metrics_repo::BuildRunKind;
use mellos_store::workspaces::WorkspaceId;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api_error::ApiError;
use crate::approval_governance::{
    ApprovalsQuery, ApproveDeleteRequest, ApproveWaiverRequest, DeleteDirBossRequest,
    RejectReasonRequest, WaiversQuery,
};
use crate::boss_actions::{
    BossMessageRequest, CreateNodeRequest, EmergencyBrakeRequest, PromoteNodeRequest,
    PttTranscriptRequest, SetNodeModeRequest, TimelineQuery,
};
use crate::dto::{VoiceConfigDto, decode_node_param};
use crate::id_gen::now_timestamp_ms;
use crate::orchestrator::Orchestrator;
use crate::runtime_files::{DAEMON_VERSION, MAX_SCREENSHOT_BYTES, PROTOCOL_VERSION};
use crate::security::apply_cors_headers;
use crate::session_lifecycle::{
    HandoffNodeRequest, OpenPathRequest, SwitchAgentRequest, WakeNodeRequest,
};
use crate::thought_governance::{
    ReplyThoughtRequest, ResolveThoughtRequest, RuleConflictRequest, ThoughtsQuery,
};
use crate::work_order_governance::{
    CompleteOrderRequest, CreateOrderRequest, OrdersQuery, RespondOrderRequest,
};
use crate::ws_handlers::{ws_events_handler, ws_pty_handler};

/// Constructs the complete Axum router for `mellosd` covering every wire-protocol v1.0 route.
pub fn build_router(orch: Arc<Orchestrator>) -> Router {
    Router::new()
        .merge(health_and_ticket_routes())
        .merge(workspace_and_topology_routes())
        .merge(session_routes())
        .merge(thought_routes())
        .merge(order_and_waiver_routes())
        .merge(directory_approval_routes())
        .merge(build_metrics_and_timeline_routes())
        .merge(control_and_voice_routes())
        .merge(agent_bridge_routes())
        .merge(websocket_routes())
        .layer(middleware::from_fn_with_state(
            Arc::clone(&orch),
            origin_and_cors_middleware,
        ))
        .with_state(orch)
}

/// §3.1 Health & WS Ticket
fn health_and_ticket_routes() -> Router<Arc<Orchestrator>> {
    Router::new()
        .route("/api/v1/health", get(health_handler))
        .route("/api/v1/auth/ws-ticket", post(ws_ticket_handler))
        .route("/api/v1/daemon/stop", post(stop_daemon_handler))
        .route(
            "/api/v1/settings/language",
            get(get_language_handler).put(put_language_handler),
        )
}

/// §3.2 Workspaces & Tree Topology
fn workspace_and_topology_routes() -> Router<Arc<Orchestrator>> {
    Router::new()
        .route("/api/v1/workspaces", get(list_workspaces_handler))
        .route("/api/v1/workspaces/open", post(open_workspace_handler))
        .route("/api/v1/workspaces/{id}/tree", get(get_tree_handler))
        .route(
            "/api/v1/workspaces/{id}/nodes/mode",
            post(set_node_mode_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/nodes/create",
            post(create_node_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/nodes/{node}/promote",
            post(promote_node_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/nodes/{node}/watch-voice",
            patch(watch_voice_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/reload",
            post(reload_workspace_handler),
        )
}

/// §3.3 Sessions, Right-Click Open, Handoff, Failover & Screenshots
fn session_routes() -> Router<Arc<Orchestrator>> {
    Router::new()
        .route("/api/v1/open", post(open_path_handler))
        .route(
            "/api/v1/workspaces/{id}/nodes/{node}/wake",
            post(wake_node_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/nodes/{node}/handoff",
            post(handoff_node_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/nodes/{node}/switch-agent",
            post(switch_agent_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/nodes/{node}/boss-message",
            post(boss_message_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/nodes/{node}/screenshot",
            post(screenshot_handler)
                .layer(DefaultBodyLimit::max(MAX_SCREENSHOT_BYTES + 1024 * 1024)),
        )
        .route(
            "/api/v1/workspaces/{id}/nodes/{node}/charter",
            get(node_charter_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/nodes/{node}/diff-gate",
            get(node_diff_gate_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/nodes/{node}/merge-worktree",
            post(merge_worktree_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/nodes/{node}/confirm-terminal-ready",
            post(confirm_terminal_ready_handler),
        )
}

/// §3.4 Thoughts, Pulse & Conflict Rulings
fn thought_routes() -> Router<Arc<Orchestrator>> {
    Router::new()
        .route(
            "/api/v1/workspaces/{id}/thoughts",
            get(list_thoughts_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/thoughts/{tid}/reply",
            post(reply_thought_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/thoughts/{tid}/resolve",
            post(resolve_thought_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/thoughts/{tid}/rule-conflict",
            post(rule_conflict_handler),
        )
}

/// §3.5 Work Orders, Linked Groups & Waivers
fn order_and_waiver_routes() -> Router<Arc<Orchestrator>> {
    Router::new()
        .route(
            "/api/v1/workspaces/{id}/orders",
            get(list_orders_handler).post(create_order_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/orders/{oid}/respond",
            post(respond_order_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/orders/{oid}/complete",
            post(complete_order_handler),
        )
        .route("/api/v1/workspaces/{id}/waivers", get(list_waivers_handler))
        .route(
            "/api/v1/workspaces/{id}/waivers/{wid}/approve",
            post(approve_waiver_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/waivers/{wid}/reject",
            post(reject_waiver_handler),
        )
}

/// §3.6 Directory Approvals
fn directory_approval_routes() -> Router<Arc<Orchestrator>> {
    Router::new()
        .route(
            "/api/v1/workspaces/{id}/approvals/directory-deletes",
            get(list_delete_approvals_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/nodes/{node}/delete-request",
            post(delete_request_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/approvals/directory-deletes/{aid}/approve",
            post(approve_delete_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/approvals/directory-deletes/{aid}/reject",
            post(reject_delete_handler),
        )
}

/// §3.7 Serialized Build/Test Runner, Metrics & Causal Timeline
fn build_metrics_and_timeline_routes() -> Router<Arc<Orchestrator>> {
    Router::new()
        .route(
            "/api/v1/workspaces/{id}/build-test",
            post(submit_build_test_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/build-test/{run_id}",
            get(get_build_test_handler),
        )
        .route("/api/v1/workspaces/{id}/metrics", get(get_metrics_handler))
        .route(
            "/api/v1/workspaces/{id}/timeline",
            get(get_timeline_handler),
        )
}

/// §3.8 Controls & Voice
fn control_and_voice_routes() -> Router<Arc<Orchestrator>> {
    Router::new()
        .route(
            "/api/v1/workspaces/{id}/participation-mode",
            put(participation_mode_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/boss-familiarity",
            put(boss_familiarity_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/emergency-brake",
            post(emergency_brake_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/voice-config",
            put(voice_config_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/voice/ptt-transcript",
            post(ptt_transcript_handler),
        )
}

/// §3.9 Agent Internal Bridge
fn agent_bridge_routes() -> Router<Arc<Orchestrator>> {
    Router::new().route("/api/v1/agent/tool/{name}", post(agent_tool_handler))
}

/// §4 WebSockets
fn websocket_routes() -> Router<Arc<Orchestrator>> {
    Router::new()
        .route("/ws/events", get(ws_events_handler))
        .route("/ws/pty/{pty_id}", get(ws_pty_handler))
}

async fn origin_and_cors_middleware(
    State(orch): State<Arc<Orchestrator>>,
    request: Request,
    next: Next,
) -> Response {
    let validated_origin = match orch.auth().verify_origin(request.headers()) {
        Ok(origin) => origin,
        Err(err) => return err.into_response(),
    };

    if request.method() == Method::OPTIONS {
        let mut resp = StatusCode::NO_CONTENT.into_response();
        apply_cors_headers(resp.headers_mut(), validated_origin.as_deref());
        return resp;
    }

    let mut response = next.run(request).await;
    apply_cors_headers(response.headers_mut(), validated_origin.as_deref());
    response
}

fn parse_ws_id(raw: &str) -> Result<WorkspaceId, ApiError> {
    WorkspaceId::parse(raw)
        .map_err(|err| ApiError::invalid_request(format!("invalid workspace_id: {err}")))
}

fn resolve_node_in_ws(
    orch: &Orchestrator,
    ws_id: &WorkspaceId,
    raw_node: &str,
) -> Result<NodeId, ApiError> {
    orch.with_workspace(ws_id, |ws| decode_node_param(raw_node, &ws.config.topology))
}

async fn health_handler() -> Json<Value> {
    Json(json!({
        "status": "ok",
        "protocol_version": PROTOCOL_VERSION,
        "daemon_version": DAEMON_VERSION,
    }))
}

async fn ws_ticket_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let issued = orch
        .auth()
        .ws_tickets()
        .issue(now_timestamp_ms())
        .map_err(|err| ApiError::internal(format!("failed issuing ws-ticket: {err}")))?;
    Ok(Json(json!({
        "ticket": issued.expose_for_response(),
        "expires_at": issued.expires_at(),
    })))
}

async fn stop_daemon_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    orch.request_stop();
    Ok(Json(json!({ "stopping": true })))
}

async fn get_language_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    Ok(Json(json!({ "language": orch.boss_language() })))
}

#[derive(serde::Deserialize)]
struct PutLanguageRequest {
    language: String,
}

async fn put_language_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Json(req): Json<PutLanguageRequest>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let language = mellos_core::data::language::BossLanguage::parse(&req.language)
        .map_err(|err| ApiError::invalid_request(err.to_string()))?;
    orch.set_boss_language(language)?;
    Ok(Json(json!({ "language": language })))
}

async fn list_workspaces_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let workspaces = orch.list_workspaces()?;
    Ok(Json(json!({ "workspaces": workspaces })))
}

#[derive(Deserialize)]
struct OpenWorkspaceBody {
    repo_root: String,
    #[serde(default)]
    initialize_if_missing: bool,
    default_agent: Option<String>,
}

async fn open_workspace_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Json(body): Json<OpenWorkspaceBody>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let default_agent = match body.default_agent {
        Some(raw) if !raw.trim().is_empty() => Some(AgentKind::parse(&raw).map_err(|err| {
            ApiError::invalid_request(format!("invalid default_agent '{raw}': {err}"))
        })?),
        _ => None,
    };
    let resp = orch.open_workspace(&body.repo_root, body.initialize_if_missing, default_agent)?;
    Ok(Json(json!(resp)))
}

async fn get_tree_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let snap = orch.get_tree_snapshot(&ws_id)?;
    Ok(Json(json!(snap)))
}

async fn set_node_mode_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<SetNodeModeRequest>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let resp = orch.set_node_mode(&ws_id, body)?;
    Ok(Json(json!(resp)))
}

async fn create_node_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<CreateNodeRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let resp = orch.create_node(&ws_id, body)?;
    Ok((StatusCode::CREATED, Json(json!(resp))))
}

async fn promote_node_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path((id, node)): Path<(String, String)>,
    Json(body): Json<PromoteNodeRequest>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let node_id = resolve_node_in_ws(&orch, &ws_id, &node)?;
    let boss = SenderIdentity::boss(BossTrigger::TriageApproval, None);
    let resp = orch.promote_node(&ws_id, &node_id, &boss, &body)?;
    Ok(Json(json!(resp)))
}

#[derive(Deserialize)]
struct WatchVoiceBody {
    watch_voice: bool,
}

async fn watch_voice_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path((id, node)): Path<(String, String)>,
    Json(body): Json<WatchVoiceBody>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let node_id = resolve_node_in_ws(&orch, &ws_id, &node)?;
    let resp = orch.set_watch_voice(&ws_id, &node_id, body.watch_voice)?;
    Ok(Json(json!(resp)))
}

async fn reload_workspace_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let resp = orch.reload_workspace(&ws_id)?;
    Ok(Json(json!(resp)))
}

async fn open_path_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Json(body): Json<OpenPathRequest>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let resp = orch.open_path(&body)?;
    Ok(Json(json!(resp)))
}

async fn wake_node_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path((id, node)): Path<(String, String)>,
    body: Option<Json<WakeNodeRequest>>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let node_id = resolve_node_in_ws(&orch, &ws_id, &node)?;
    let req = body.map_or_else(WakeNodeRequest::default, |Json(v)| v);
    let resp = orch.wake_node(&ws_id, &node_id, &req)?;
    Ok(Json(json!(resp)))
}

async fn handoff_node_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path((id, node)): Path<(String, String)>,
    body: Option<Json<HandoffNodeRequest>>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let node_id = resolve_node_in_ws(&orch, &ws_id, &node)?;
    let req = body.map_or_else(HandoffNodeRequest::default, |Json(v)| v);
    let resp = orch.handoff_node(&ws_id, &node_id, &req)?;
    Ok(Json(json!(resp)))
}

async fn switch_agent_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path((id, node)): Path<(String, String)>,
    Json(body): Json<SwitchAgentRequest>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let node_id = resolve_node_in_ws(&orch, &ws_id, &node)?;
    let resp = orch.switch_agent(&ws_id, &node_id, &body)?;
    Ok(Json(json!(resp)))
}

async fn boss_message_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path((id, node)): Path<(String, String)>,
    Json(body): Json<BossMessageRequest>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let node_id = resolve_node_in_ws(&orch, &ws_id, &node)?;
    let resp = orch.send_boss_message(&ws_id, &node_id, &body)?;
    Ok(Json(json!(resp)))
}

#[derive(Deserialize)]
struct ScreenshotJsonBody {
    mime_type: String,
    data_base64: String,
}

async fn screenshot_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path((id, node)): Path<(String, String)>,
    request: Request,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let node_id = resolve_node_in_ws(&orch, &ws_id, &node)?;

    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();

    let (mime_type, bytes) = if content_type.starts_with("multipart/form-data") {
        let mut multipart =
            <Multipart as axum::extract::FromRequest<Arc<Orchestrator>>>::from_request(
                request, &orch,
            )
            .await
            .map_err(|err| ApiError::invalid_request(format!("invalid multipart body: {err}")))?;
        let mut found_mime = "image/png".to_owned();
        let mut found_bytes = Vec::new();
        while let Some(field) = multipart
            .next_field()
            .await
            .map_err(|err| ApiError::invalid_request(format!("multipart read error: {err}")))?
        {
            if field.name() == Some("file") || found_bytes.is_empty() {
                if let Some(ct) = field.content_type() {
                    found_mime = ct.to_owned();
                }
                found_bytes = field
                    .bytes()
                    .await
                    .map_err(|err| {
                        ApiError::invalid_request(format!("multipart bytes error: {err}"))
                    })?
                    .to_vec();
            }
        }
        (found_mime, found_bytes)
    } else {
        let raw_bytes =
            <Bytes as axum::extract::FromRequest<Arc<Orchestrator>>>::from_request(request, &orch)
                .await
                .map_err(|err| {
                    ApiError::invalid_request(format!("invalid screenshot body: {err}"))
                })?;
        let parsed: ScreenshotJsonBody = serde_json::from_slice(&raw_bytes)
            .map_err(|err| ApiError::invalid_request(format!("invalid screenshot JSON: {err}")))?;
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(parsed.data_base64.trim())
            .map_err(|err| ApiError::invalid_request(format!("invalid base64 payload: {err}")))?;
        (parsed.mime_type, decoded)
    };

    let resp = orch.save_screenshot(&ws_id, &node_id, &mime_type, &bytes)?;
    Ok((StatusCode::CREATED, Json(json!(resp))))
}

async fn node_charter_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path((id, node)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let node_id = resolve_node_in_ws(&orch, &ws_id, &node)?;
    let resp = orch.get_node_charter(&ws_id, &node_id)?;
    Ok(Json(json!(resp)))
}

async fn node_diff_gate_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path((id, node)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let node_id = resolve_node_in_ws(&orch, &ws_id, &node)?;
    let resp = orch.get_node_diff_gate(&ws_id, &node_id)?;
    Ok(Json(json!(resp)))
}

async fn merge_worktree_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path((id, node)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let node_id = resolve_node_in_ws(&orch, &ws_id, &node)?;
    let resp = orch.merge_node_worktree(&ws_id, &node_id)?;
    Ok(Json(json!(resp)))
}

async fn confirm_terminal_ready_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path((id, node)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let node_id = resolve_node_in_ws(&orch, &ws_id, &node)?;
    let resp = orch.confirm_terminal_ready(&ws_id, &node_id)?;
    Ok(Json(json!(resp)))
}

async fn list_thoughts_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<ThoughtsQuery>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let resp = orch.list_thoughts(&ws_id, &query)?;
    Ok(Json(json!(resp)))
}

async fn reply_thought_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path((id, tid)): Path<(String, String)>,
    Json(body): Json<ReplyThoughtRequest>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let resp = orch.reply_thought(&ws_id, &tid, &body)?;
    Ok(Json(json!(resp)))
}

async fn resolve_thought_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path((id, tid)): Path<(String, String)>,
    Json(body): Json<ResolveThoughtRequest>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let resp = orch.resolve_thought_boss(&ws_id, &tid, &body)?;
    Ok(Json(json!(resp)))
}

async fn rule_conflict_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path((id, tid)): Path<(String, String)>,
    Json(body): Json<RuleConflictRequest>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let resp = orch.rule_conflict(&ws_id, &tid, body)?;
    Ok(Json(json!(resp)))
}

async fn list_orders_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<OrdersQuery>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let resp = orch.list_orders(&ws_id, &query)?;
    Ok(Json(json!(resp)))
}

async fn create_order_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<CreateOrderRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let (resp, _) = orch.create_order(&ws_id, body)?;
    Ok((StatusCode::CREATED, Json(json!(resp))))
}

async fn respond_order_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path((id, oid)): Path<(String, String)>,
    Json(body): Json<RespondOrderRequest>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let resp = orch.respond_order(&ws_id, &oid, None, &body)?;
    Ok(Json(json!(resp)))
}

async fn complete_order_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path((id, oid)): Path<(String, String)>,
    Json(body): Json<CompleteOrderRequest>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let resp = orch.complete_order(&ws_id, &oid, None, body).await?;
    Ok(Json(json!(resp)))
}

async fn list_waivers_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<WaiversQuery>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let resp = orch.list_waivers(&ws_id, &query)?;
    Ok(Json(json!(resp)))
}

async fn approve_waiver_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path((id, wid)): Path<(String, String)>,
    Json(body): Json<ApproveWaiverRequest>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let resp = orch.approve_waiver(&ws_id, &wid, body)?;
    Ok(Json(json!(resp)))
}

async fn reject_waiver_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path((id, wid)): Path<(String, String)>,
    Json(body): Json<RejectReasonRequest>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let resp = orch.reject_waiver(&ws_id, &wid, &body)?;
    Ok(Json(json!(resp)))
}

async fn list_delete_approvals_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<ApprovalsQuery>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let resp = orch.list_delete_approvals(&ws_id, &query)?;
    Ok(Json(json!(resp)))
}

async fn delete_request_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path((id, node)): Path<(String, String)>,
    Json(body): Json<DeleteDirBossRequest>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let node_id = resolve_node_in_ws(&orch, &ws_id, &node)?;
    let resp = orch.request_delete_dir_boss(&ws_id, &node_id, &body)?;
    Ok(Json(json!(resp)))
}

async fn approve_delete_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path((id, aid)): Path<(String, String)>,
    body: Option<Json<ApproveDeleteRequest>>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let req = body.map_or_else(ApproveDeleteRequest::default, |Json(v)| v);
    let resp = orch.approve_delete_dir(&ws_id, &aid, &req)?;
    Ok(Json(json!(resp)))
}

async fn reject_delete_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path((id, aid)): Path<(String, String)>,
    Json(body): Json<RejectReasonRequest>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let resp = orch.reject_delete_dir(&ws_id, &aid, &body)?;
    Ok(Json(json!(resp)))
}

#[derive(Deserialize)]
struct BuildTestBody {
    kind: String,
    requested_by_node: String,
    command_override: Option<String>,
}

async fn submit_build_test_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<BuildTestBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let kind = BuildRunKind::parse(&body.kind)
        .ok_or_else(|| ApiError::invalid_request(format!("invalid build kind '{}'", body.kind)))?;
    let node_id = NodeId::parse(&body.requested_by_node)
        .map_err(|err| ApiError::invalid_request(format!("invalid requested_by_node: {err}")))?;
    let spec = orch.build_job_spec_for(&ws_id, &node_id, kind, body.command_override)?;
    let sub = orch.build_runner().submit(spec);
    Ok((StatusCode::ACCEPTED, Json(json!(sub))))
}

async fn get_build_test_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path((id, run_id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let status = orch.build_runner().get_run(&ws_id, &run_id)?;
    Ok(Json(json!(status)))
}

#[derive(Default, Deserialize)]
struct MetricsQuery {
    node_id: Option<String>,
}

async fn get_metrics_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<MetricsQuery>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let filter_node = match query.node_id {
        Some(raw) if !raw.trim().is_empty() => Some(
            NodeId::parse(&raw)
                .map_err(|err| ApiError::invalid_request(format!("invalid node_id: {err}")))?,
        ),
        _ => None,
    };
    let resp = orch.get_workspace_metrics(&ws_id, filter_node.as_ref())?;
    Ok(Json(json!(resp)))
}

async fn get_timeline_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<TimelineQuery>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let resp = orch.list_timeline(&ws_id, &query)?;
    Ok(Json(json!(resp)))
}

#[derive(Deserialize)]
struct ParticipationModeBody {
    mode: String,
}

async fn participation_mode_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<ParticipationModeBody>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let mode = orch.set_participation_mode(&ws_id, &body.mode)?;
    Ok(Json(json!({
        "workspace_id": ws_id,
        "participation_mode": mode,
    })))
}

#[derive(Deserialize)]
struct BossFamiliarityBody {
    percent: Option<i64>,
}

async fn boss_familiarity_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<BossFamiliarityBody>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let familiarity = body
        .percent
        .map(mellos_core::data::boss_profile::BossFamiliarity::from_percent)
        .transpose()
        .map_err(|err| ApiError::invalid_request(err.to_string()))?;
    orch.set_boss_familiarity(&ws_id, familiarity)?;
    Ok(Json(json!({
        "workspace_id": ws_id,
        "boss_familiarity": familiarity,
    })))
}

async fn emergency_brake_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<EmergencyBrakeRequest>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let resp = orch.set_emergency_brake(&ws_id, &body)?;
    Ok(Json(json!(resp)))
}

async fn voice_config_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<VoiceConfigDto>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let updated = orch.update_voice_config(&ws_id, body)?;
    Ok(Json(json!({ "voice_config": updated })))
}

async fn ptt_transcript_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<PttTranscriptRequest>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let resp = orch.deliver_ptt_transcript(&ws_id, &body)?;
    Ok(Json(json!(resp)))
}

async fn agent_tool_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path(tool_name): Path<String>,
    Json(payload): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let principal = orch.auth().authenticate_agent(&headers)?;
    let resp = orch
        .dispatch_agent_tool(&principal, &tool_name, payload)
        .await?;
    Ok(Json(json!(resp)))
}
