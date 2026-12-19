use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use base64::Engine as _;
use mellos_core::data::boss_profile::BossFamiliarity;
use mellos_core::data::language::BossLanguage;
use mellos_core::data::node::{AgentKind, NodeId};
use mellos_store::workspaces::WorkspaceId;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api_error::ApiError;
use crate::boss_actions::{BossMessageRequest, EmergencyBrakeRequest};
use crate::dto::decode_node_param;
use crate::id_gen::now_timestamp_ms;
use crate::open_path::OpenPathRequest;
use crate::orchestrator::Orchestrator;
use crate::runtime_files::{DAEMON_VERSION, MAX_SCREENSHOT_BYTES, PROTOCOL_VERSION};
use crate::security::apply_cors_headers;
use crate::session_lifecycle::WakeNodeRequest;
use crate::unit_creation::NewUnitRequest;
use crate::ws_handlers::{ws_events_handler, ws_pty_handler};

const DEFAULT_MESSAGE_LIMIT: u32 = 100;
const MAX_MESSAGE_LIMIT: u32 = 500;

pub fn build_router(orch: Arc<Orchestrator>) -> Router {
    Router::new()
        .merge(daemon_routes())
        .merge(workspace_routes())
        .merge(node_routes())
        .route("/api/v1/agent/tool/{name}", post(agent_tool_handler))
        .route("/ws/events", get(ws_events_handler))
        .route("/ws/pty/{pty_id}", get(ws_pty_handler))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&orch),
            origin_and_cors_middleware,
        ))
        .with_state(orch)
}

fn daemon_routes() -> Router<Arc<Orchestrator>> {
    Router::new()
        .route("/api/v1/health", get(health_handler))
        .route("/api/v1/auth/ws-ticket", post(ws_ticket_handler))
        .route("/api/v1/daemon/stop", post(stop_daemon_handler))
        .route("/api/v1/open", post(open_path_handler))
        .route(
            "/api/v1/settings/language",
            get(get_language_handler).put(put_language_handler),
        )
}

fn workspace_routes() -> Router<Arc<Orchestrator>> {
    Router::new()
        .route("/api/v1/workspaces", get(list_workspaces_handler))
        .route("/api/v1/workspaces/open", post(open_workspace_handler))
        .route("/api/v1/workspaces/{id}/tree", get(get_tree_handler))
        .route(
            "/api/v1/workspaces/{id}/boss-familiarity",
            put(boss_familiarity_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/emergency-brake",
            put(emergency_brake_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/messages",
            get(list_messages_handler),
        )
}

fn node_routes() -> Router<Arc<Orchestrator>> {
    Router::new()
        .route(
            "/api/v1/workspaces/{id}/nodes/create",
            post(create_node_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/nodes/{node}/wake",
            post(wake_node_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/nodes/{node}/boss-message",
            post(boss_message_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/nodes/{node}/screenshot",
            // Base64 makes the body a third larger than the image.
            post(screenshot_handler).layer(DefaultBodyLimit::max(MAX_SCREENSHOT_BYTES * 2)),
        )
        .route(
            "/api/v1/workspaces/{id}/nodes/{node}/confirm-terminal-ready",
            post(confirm_terminal_ready_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/nodes/{node}/charter",
            get(node_charter_handler),
        )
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

#[derive(Deserialize)]
struct PutLanguageRequest {
    language: String,
}

async fn put_language_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Json(req): Json<PutLanguageRequest>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let language = BossLanguage::parse(&req.language)
        .map_err(|err| ApiError::invalid_request(err.to_string()))?;
    orch.set_boss_language(language)?;
    Ok(Json(json!({ "language": language })))
}

async fn list_workspaces_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    Ok(Json(json!({ "workspaces": orch.list_workspaces() })))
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

#[derive(Deserialize)]
struct CreateNodeBody {
    parent_node_id: String,
    #[serde(flatten)]
    unit: NewUnitRequest,
}

async fn create_node_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<CreateNodeBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let superior = resolve_node_in_ws(&orch, &ws_id, &body.parent_node_id)?;
    let node_id = orch.create_unit(&ws_id, &superior, &body.unit)?;
    Ok((StatusCode::CREATED, Json(json!({ "node_id": node_id }))))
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
struct ScreenshotBody {
    mime_type: String,
    data_base64: String,
}

async fn screenshot_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path((id, node)): Path<(String, String)>,
    Json(body): Json<ScreenshotBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let node_id = resolve_node_in_ws(&orch, &ws_id, &node)?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(body.data_base64.trim())
        .map_err(|err| ApiError::invalid_request(format!("invalid base64 payload: {err}")))?;
    let resp = orch.save_screenshot(&ws_id, &node_id, &body.mime_type, &bytes)?;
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

#[derive(Deserialize)]
struct MessagesQuery {
    node: Option<String>,
    limit: Option<u32>,
}

async fn list_messages_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<MessagesQuery>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let node_id = query
        .node
        .as_deref()
        .map(|node| resolve_node_in_ws(&orch, &ws_id, node))
        .transpose()?;
    let limit = query
        .limit
        .unwrap_or(DEFAULT_MESSAGE_LIMIT)
        .min(MAX_MESSAGE_LIMIT);
    let messages = orch.list_messages(&ws_id, node_id.as_ref(), limit)?;
    Ok(Json(json!({ "messages": messages })))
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
        .map(BossFamiliarity::from_percent)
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

async fn agent_tool_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path(tool_name): Path<String>,
    Json(payload): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let principal = orch.auth().authenticate_agent(&headers)?;
    let resp = orch.dispatch_agent_tool(&principal, &tool_name, payload)?;
    Ok(Json(json!(resp)))
}
