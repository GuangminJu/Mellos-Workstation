use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use base64::Engine as _;
use mellos_core::data::language::BossLanguage;
use mellos_core::data::node::{AgentKind, CodexAppListing, ModelName, NodeId};
use mellos_core::data::ticket::{TicketActor, TicketId};
use mellos_core::data::workspace::WorkspaceId;
use mellos_core::rules::unit_files::UnitText;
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
use crate::tickets::{
    AddTicketCommentRequest, CreateTicketRequest, ListTicketsOptions, UpdateTicketRequest,
    parse_optional_status,
};
use crate::unit_creation::{CreateAuditorRequest, NewUnitRequest};
use crate::unit_replies::{DEFAULT_REPLIES_LIMIT, TranslateTextsRequest};
use crate::workspace_docs::TranslateDocumentRequest;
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
            "/api/v1/workspaces/{id}/auditor",
            post(create_auditor_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/emergency-brake",
            put(emergency_brake_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/messages",
            get(list_messages_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/translate",
            post(translate_texts_handler),
        )
        .route("/api/v1/workspaces/{id}/docs", get(list_docs_handler))
        .route(
            "/api/v1/workspaces/{id}/translate-document",
            post(translate_document_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/tickets",
            get(list_tickets_handler).post(create_ticket_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/tickets/{ticket}",
            get(get_ticket_handler).patch(update_ticket_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/tickets/{ticket}/comments",
            post(add_ticket_comment_handler),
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
            "/api/v1/workspaces/{id}/nodes/{node}/agent",
            put(unit_agent_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/nodes/{node}/model",
            put(unit_model_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/nodes/{node}/codex-app-listing",
            put(unit_codex_app_listing_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/nodes/{node}/charter",
            get(node_charter_handler).put(set_node_charter_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/nodes/{node}/instructions",
            put(set_node_instructions_handler),
        )
        .route(
            "/api/v1/workspaces/{id}/nodes/{node}/replies",
            get(node_replies_handler),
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

#[derive(Default, Deserialize)]
struct StopDaemonBody {
    #[serde(default)]
    preserve_sessions: bool,
}

async fn stop_daemon_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    body: Option<Json<StopDaemonBody>>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let preserve_sessions = body.is_some_and(|Json(req)| req.preserve_sessions);
    if preserve_sessions {
        orch.request_restart_stop();
    } else {
        orch.request_stop();
    }
    Ok(Json(json!({
        "stopping": true,
        "preserve_sessions": preserve_sessions,
    })))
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
}

async fn open_workspace_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Json(body): Json<OpenWorkspaceBody>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let resp = orch.open_workspace(&body.repo_root)?;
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

async fn create_auditor_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<CreateAuditorRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let node_id = orch.create_auditor(&ws_id, &body)?;
    Ok((StatusCode::CREATED, Json(json!({ "node_id": node_id }))))
}

async fn open_path_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Json(body): Json<OpenPathRequest>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let resp = orch.open_path(&body).await?;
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
    let resp = orch.wake_node(&ws_id, &node_id, &req).await?;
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
    let resp = orch.send_boss_message(&ws_id, &node_id, &body).await?;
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

#[derive(Deserialize)]
struct NodeCharterBody {
    charter_md: String,
}

async fn set_node_charter_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path((id, node)): Path<(String, String)>,
    Json(body): Json<NodeCharterBody>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let node_id = resolve_node_in_ws(&orch, &ws_id, &node)?;
    orch.set_unit_text(&ws_id, &node_id, UnitText::Charter, &body.charter_md)?;
    Ok(Json(json!(orch.get_node_charter(&ws_id, &node_id)?)))
}

#[derive(Deserialize)]
struct NodeInstructionsBody {
    instructions_md: String,
}

async fn set_node_instructions_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path((id, node)): Path<(String, String)>,
    Json(body): Json<NodeInstructionsBody>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let node_id = resolve_node_in_ws(&orch, &ws_id, &node)?;
    orch.set_unit_text(
        &ws_id,
        &node_id,
        UnitText::Instructions,
        &body.instructions_md,
    )?;
    Ok(Json(json!(orch.get_node_charter(&ws_id, &node_id)?)))
}

#[derive(Deserialize)]
struct UnitAgentBody {
    agent: String,
}

async fn unit_agent_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path((id, node)): Path<(String, String)>,
    Json(body): Json<UnitAgentBody>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let node_id = resolve_node_in_ws(&orch, &ws_id, &node)?;
    let agent = AgentKind::parse(&body.agent).map_err(|err| {
        ApiError::invalid_request(format!("invalid agent '{}': {err}", body.agent))
    })?;
    orch.set_unit_agent(&ws_id, &node_id, agent).await?;
    Ok(Json(json!({ "node_id": node_id })))
}

#[derive(Deserialize)]
struct UnitModelBody {
    #[serde(default)]
    model: Option<String>,
}

async fn unit_model_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path((id, node)): Path<(String, String)>,
    Json(body): Json<UnitModelBody>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let node_id = resolve_node_in_ws(&orch, &ws_id, &node)?;
    let model = body
        .model
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| {
            ModelName::parse(value)
                .map_err(|err| ApiError::invalid_request(format!("invalid model '{value}': {err}")))
        })
        .transpose()?;
    orch.set_unit_model(&ws_id, &node_id, model.clone()).await?;
    Ok(Json(json!({ "node_id": node_id, "model": model })))
}

#[derive(Deserialize)]
struct UnitCodexAppListingBody {
    listed: bool,
}

async fn unit_codex_app_listing_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path((id, node)): Path<(String, String)>,
    Json(body): Json<UnitCodexAppListingBody>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let node_id = resolve_node_in_ws(&orch, &ws_id, &node)?;
    let listing = if body.listed {
        CodexAppListing::Listed
    } else {
        CodexAppListing::Unlisted
    };
    orch.set_unit_codex_app_listing(&ws_id, &node_id, listing)?;
    Ok(Json(json!({ "node_id": node_id })))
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

async fn translate_texts_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<TranslateTextsRequest>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let resp = orch.translate_texts(&ws_id, &body).await?;
    Ok(Json(json!(resp)))
}

async fn list_docs_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let files = orch.list_workspace_docs(&ws_id)?;
    Ok(Json(json!({ "files": files })))
}

async fn translate_document_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<TranslateDocumentRequest>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let resp = orch.translate_document(&ws_id, &body)?;
    Ok(Json(json!(resp)))
}

#[derive(Deserialize)]
struct RepliesQuery {
    limit: Option<usize>,
    #[serde(default)]
    translate: bool,
}

async fn node_replies_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path((id, node)): Path<(String, String)>,
    Query(query): Query<RepliesQuery>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let node_id = resolve_node_in_ws(&orch, &ws_id, &node)?;
    let limit = query.limit.unwrap_or(DEFAULT_REPLIES_LIMIT);
    let resp = orch.get_node_replies(&ws_id, &node_id, limit, query.translate)?;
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

#[derive(Deserialize)]
struct TicketsQuery {
    assignee: Option<String>,
    status: Option<String>,
    parent_id: Option<String>,
}

async fn list_tickets_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<TicketsQuery>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let assignee = query
        .assignee
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|node| resolve_node_in_ws(&orch, &ws_id, node))
        .transpose()?;
    let status = parse_optional_status(query.status.as_deref())?;
    let parent_id = query
        .parent_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|raw| {
            TicketId::parse(raw).map_err(|err| {
                ApiError::invalid_request(format!("invalid parent_id '{raw}': {err}"))
            })
        })
        .transpose()?;
    let tickets = orch.list_tickets(
        &ws_id,
        &ListTicketsOptions {
            assignee,
            status,
            parent_id,
        },
    )?;
    Ok(Json(json!({ "tickets": tickets })))
}

async fn create_ticket_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<CreateTicketRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let ticket = orch.create_ticket(&ws_id, &TicketActor::Boss, &body)?;
    Ok((StatusCode::CREATED, Json(json!({ "ticket": ticket }))))
}

async fn get_ticket_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path((id, ticket)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let detail = orch.get_ticket_detail(&ws_id, &ticket)?;
    Ok(Json(json!(detail)))
}

async fn update_ticket_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path((id, ticket)): Path<(String, String)>,
    Json(body): Json<UpdateTicketRequest>,
) -> Result<Json<Value>, ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let updated = orch.update_ticket(&ws_id, &TicketActor::Boss, &ticket, &body)?;
    Ok(Json(json!({ "ticket": updated })))
}

async fn add_ticket_comment_handler(
    State(orch): State<Arc<Orchestrator>>,
    headers: HeaderMap,
    Path((id, ticket)): Path<(String, String)>,
    Json(body): Json<AddTicketCommentRequest>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    orch.auth().authenticate_boss(&headers)?;
    let ws_id = parse_ws_id(&id)?;
    let (comment, ticket_dto) =
        orch.add_ticket_comment(&ws_id, &TicketActor::Boss, &ticket, &body.body)?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "comment": comment, "ticket": ticket_dto })),
    ))
}
