use std::fmt;
use std::hint::black_box;
use std::sync::Mutex;

use axum::http::{HeaderMap, HeaderValue, header};
use mellos_core::data::node::NodeId;
use mellos_core::data::secret::{DaemonKey, SessionToken};
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::timestamp::TimestampMs;
use mellos_core::data::workspace::WorkspaceId;

use crate::api_error::ApiError;
use crate::id_gen::{generate_secret_hex_256, now_timestamp_ms};

pub const HEADER_MELLOS_KEY: &str = "x-mellos-key";
pub const WS_TICKET_TTL_MS: u64 = 30_000;

/// Strict loopback Origin whitelist.
#[must_use]
pub fn is_allowed_origin(raw: &str) -> bool {
    let origin = raw.trim();
    if matches!(
        origin,
        "tauri://localhost" | "https://tauri.localhost" | "http://tauri.localhost"
    ) {
        return true;
    }

    let port_str = origin
        .strip_prefix("http://localhost:")
        .or_else(|| origin.strip_prefix("http://127.0.0.1:"));

    let Some(port_part) = port_str else {
        return false;
    };

    if port_part.is_empty() || !port_part.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }

    matches!(port_part.parse::<u16>(), Ok(port) if port > 0)
}

/// Authenticated identity derived strictly from an in-memory bound `MELLOS_TOKEN`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentPrincipal {
    pub workspace_id: WorkspaceId,
    pub node_id: NodeId,
    /// Mellos's id for one agent process launch; unrelated to the agent's own conversation id.
    pub launch_id: NonEmptyText,
}

/// Single-use WebSocket ticket returned to callers once at issuance time.
///
/// Secret bytes stay private, are redacted in `Debug`, and are zeroized on `Drop`.
pub struct IssuedWsTicket {
    ticket_bytes: Vec<u8>,
    expires_at: TimestampMs,
}

impl IssuedWsTicket {
    /// Exposes the issued ticket strictly for serializing the one-time HTTP issuance response.
    #[must_use]
    pub fn expose_for_response(&self) -> &str {
        std::str::from_utf8(&self.ticket_bytes)
            .expect("generated ws ticket bytes are guaranteed valid UTF-8")
    }

    #[must_use]
    pub const fn expires_at(&self) -> TimestampMs {
        self.expires_at
    }
}

impl Drop for IssuedWsTicket {
    fn drop(&mut self) {
        self.ticket_bytes.fill(0);
        black_box(&self.ticket_bytes);
    }
}

impl fmt::Debug for IssuedWsTicket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IssuedWsTicket")
            .field("ticket_bytes", &"[REDACTED]")
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

struct StoredWsTicket {
    token: SessionToken,
    expires_at: TimestampMs,
}

/// Single-use 30-second WebSocket ticket store (never leaks tickets via `Debug`).
pub struct WsTicketStore {
    tickets: Mutex<Vec<StoredWsTicket>>,
}

impl fmt::Debug for WsTicketStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self
            .tickets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len();
        f.debug_struct("WsTicketStore")
            .field("active_tickets", &count)
            .finish()
    }
}

impl Default for WsTicketStore {
    fn default() -> Self {
        Self::new()
    }
}

impl WsTicketStore {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            tickets: Mutex::new(Vec::new()),
        }
    }

    /// Issues a single-use opaque ticket expiring in 30 seconds.
    pub fn issue(&self, now: TimestampMs) -> Result<IssuedWsTicket, std::io::Error> {
        let hex = generate_secret_hex_256()?;
        let raw_ticket = format!("wst_{hex}");
        let token = SessionToken::parse(&raw_ticket)
            .expect("generated 68-char ws ticket satisfies SessionToken invariants");
        let expires_at = now
            .checked_add_ms(WS_TICKET_TTL_MS)
            .unwrap_or_else(|| TimestampMs::from_epoch_ms(u64::MAX));

        let mut guard = self
            .tickets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.retain(|entry| !entry.expires_at.is_expired_at(now));
        guard.push(StoredWsTicket { token, expires_at });

        Ok(IssuedWsTicket {
            ticket_bytes: raw_ticket.into_bytes(),
            expires_at,
        })
    }

    /// Validates and atomically consumes a single-use ticket (constant-time match).
    #[must_use]
    pub fn consume(&self, presented: &str, now: TimestampMs) -> bool {
        let mut guard = self
            .tickets
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.retain(|entry| !entry.expires_at.is_expired_at(now));

        let mut matched_idx: Option<usize> = None;
        for (idx, entry) in guard.iter().enumerate() {
            if entry.token.matches(presented) {
                matched_idx = Some(idx);
            }
        }

        if let Some(idx) = matched_idx {
            guard.swap_remove(idx);
            true
        } else {
            false
        }
    }
}

struct BoundAgentToken {
    token: SessionToken,
    principal: AgentPrincipal,
}

/// In-memory registry binding each spawned agent's `MELLOS_TOKEN` to its workspace, unit and launch.
pub struct AgentTokenRegistry {
    entries: Mutex<Vec<BoundAgentToken>>,
}

impl fmt::Debug for AgentTokenRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len();
        f.debug_struct("AgentTokenRegistry")
            .field("active_tokens", &count)
            .finish()
    }
}

impl Default for AgentTokenRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentTokenRegistry {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: Mutex::new(Vec::new()),
        }
    }

    /// Generates and binds a fresh 256-bit `MELLOS_TOKEN` for an agent process.
    /// The returned raw string MUST ONLY be injected into the child process env (`SecretEnvVar`).
    pub fn issue(&self, principal: AgentPrincipal) -> Result<String, std::io::Error> {
        let hex = generate_secret_hex_256()?;
        let raw_token = format!("mtk_{hex}");
        let token = SessionToken::parse(&raw_token)
            .expect("generated 68-char token satisfies SessionToken invariants");

        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.retain(|entry| {
            !(entry.principal.workspace_id == principal.workspace_id
                && entry.principal.node_id == principal.node_id)
        });
        guard.push(BoundAgentToken { token, principal });
        Ok(raw_token)
    }

    /// Looks up a presented bearer token in constant time per active entry.
    #[must_use]
    pub fn authenticate(&self, presented: &str) -> Option<AgentPrincipal> {
        let guard = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut matched: Option<AgentPrincipal> = None;
        for entry in guard.iter() {
            if entry.token.matches(presented) {
                matched = Some(entry.principal.clone());
            }
        }
        matched
    }

    pub fn revoke_node(&self, workspace_id: &WorkspaceId, node_id: &NodeId) {
        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.retain(|entry| {
            !(entry.principal.workspace_id == *workspace_id && entry.principal.node_id == *node_id)
        });
    }

    pub fn revoke_launch(
        &self,
        workspace_id: &WorkspaceId,
        node_id: &NodeId,
        launch_id: &NonEmptyText,
    ) {
        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.retain(|entry| {
            !(entry.principal.workspace_id == *workspace_id
                && entry.principal.node_id == *node_id
                && entry.principal.launch_id == *launch_id)
        });
    }
}

/// Complete daemon authentication & channel-isolation boundary.
#[derive(Debug)]
pub struct DaemonAuth {
    daemon_key: DaemonKey,
    ws_tickets: WsTicketStore,
    agent_tokens: AgentTokenRegistry,
}

impl DaemonAuth {
    #[must_use]
    pub const fn new(daemon_key: DaemonKey) -> Self {
        Self {
            daemon_key,
            ws_tickets: WsTicketStore::new(),
            agent_tokens: AgentTokenRegistry::new(),
        }
    }

    #[must_use]
    pub const fn ws_tickets(&self) -> &WsTicketStore {
        &self.ws_tickets
    }

    #[must_use]
    pub const fn agent_tokens(&self) -> &AgentTokenRegistry {
        &self.agent_tokens
    }

    /// Validates the `Origin` header if present. Missing `Origin` is allowed for native CLI/tests.
    pub fn verify_origin(&self, headers: &HeaderMap) -> Result<Option<String>, ApiError> {
        let Some(raw) = headers.get(header::ORIGIN) else {
            return Ok(None);
        };
        let Ok(origin_str) = raw.to_str() else {
            return Err(ApiError::forbidden_origin("<non-utf8>"));
        };
        if is_allowed_origin(origin_str) {
            Ok(Some(origin_str.to_owned()))
        } else {
            Err(ApiError::forbidden_origin(origin_str))
        }
    }

    /// Enforces BOSS / Desktop UI / Management CLI channel (`X-Mellos-Key`).
    /// Rejects `Authorization: Bearer <MELLOS_TOKEN>` strictly with `403 Forbidden`.
    pub fn authenticate_boss(&self, headers: &HeaderMap) -> Result<(), ApiError> {
        let _ = self.verify_origin(headers)?;

        let has_bearer = extract_bearer_token(headers).is_some();
        let mellos_key = headers
            .get(HEADER_MELLOS_KEY)
            .and_then(|val| val.to_str().ok());

        if has_bearer && mellos_key.is_none() {
            return Err(ApiError::forbidden_channel(
                "agent MELLOS_TOKEN is forbidden on BOSS/UI management routes",
            ));
        }

        let Some(key) = mellos_key else {
            return Err(ApiError::unauthorized("missing X-Mellos-Key header"));
        };

        if !self.daemon_key.matches(key) {
            return Err(ApiError::unauthorized("invalid X-Mellos-Key"));
        }

        Ok(())
    }

    /// Enforces Managed Agent channel (`Authorization: Bearer <MELLOS_TOKEN>`).
    /// Rejects `X-Mellos-Key` strictly with `403 Forbidden` so agents cannot bypass token binding.
    pub fn authenticate_agent(&self, headers: &HeaderMap) -> Result<AgentPrincipal, ApiError> {
        let _ = self.verify_origin(headers)?;

        if headers.contains_key(HEADER_MELLOS_KEY) {
            return Err(ApiError::forbidden_channel(
                "X-Mellos-Key is forbidden on /api/v1/agent/* routes; use bound MELLOS_TOKEN",
            ));
        }

        let Some(bearer) = extract_bearer_token(headers) else {
            return Err(ApiError::unauthorized(
                "missing Authorization: Bearer <MELLOS_TOKEN> header",
            ));
        };

        self.agent_tokens
            .authenticate(bearer)
            .ok_or_else(|| ApiError::unauthorized("unknown or revoked MELLOS_TOKEN"))
    }

    /// Enforces WebSocket upgrade auth (`?ticket=<single_use>` or `X-Mellos-Key` header + Origin).
    pub fn authenticate_ws(
        &self,
        headers: &HeaderMap,
        ticket_query: Option<&str>,
    ) -> Result<(), ApiError> {
        let _ = self.verify_origin(headers)?;

        if extract_bearer_token(headers).is_some() {
            return Err(ApiError::forbidden_channel(
                "agent MELLOS_TOKEN is forbidden on WebSocket streams",
            ));
        }

        if let Some(ticket) = ticket_query {
            let now = now_timestamp_ms();
            if self.ws_tickets.consume(ticket, now) {
                return Ok(());
            }
            return Err(ApiError::unauthorized(
                "invalid, expired, or already-used ws-ticket",
            ));
        }

        if let Some(key) = headers
            .get(HEADER_MELLOS_KEY)
            .and_then(|val| val.to_str().ok())
            && self.daemon_key.matches(key)
        {
            return Ok(());
        }

        Err(ApiError::unauthorized(
            "WebSocket connection requires valid ?ticket=<ws-ticket> or X-Mellos-Key header",
        ))
    }
}

/// Applies strict CORS headers echoing ONLY the validated whitelisted origin (never `*`).
pub fn apply_cors_headers(headers: &mut HeaderMap, validated_origin: Option<&str>) {
    if let Some(origin) = validated_origin
        && let Ok(val) = HeaderValue::from_str(origin)
    {
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, val);
        headers.insert(header::VARY, HeaderValue::from_static("Origin"));
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_static("GET, POST, PUT, PATCH, DELETE, OPTIONS"),
        );
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_HEADERS,
            HeaderValue::from_static("Content-Type, X-Mellos-Key, Authorization"),
        );
    }
}

fn extract_bearer_token(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
    let token = raw
        .strip_prefix("Bearer ")
        .or_else(|| raw.strip_prefix("bearer "))?;
    let trimmed = token.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_whitelist_accepts_tauri_and_loopback_ports_only() {
        assert!(is_allowed_origin("tauri://localhost"));
        assert!(is_allowed_origin("https://tauri.localhost"));
        assert!(is_allowed_origin("http://tauri.localhost"));
        assert!(is_allowed_origin("http://localhost:1420"));
        assert!(is_allowed_origin("http://localhost:5173"));
        assert!(is_allowed_origin("http://127.0.0.1:47890"));

        assert!(!is_allowed_origin("*"));
        assert!(!is_allowed_origin("https://evil.example"));
        assert!(!is_allowed_origin("http://localhost.evil.example:1420"));
        assert!(!is_allowed_origin("http://127.0.0.1:0"));
        assert!(!is_allowed_origin("http://localhost:1420/path"));
        assert!(!is_allowed_origin("http://localhost"));
        assert!(!is_allowed_origin("https://127.0.0.1:1420"));
    }

    #[test]
    fn ws_ticket_is_single_use_and_expires_after_30s() {
        let store = WsTicketStore::new();
        let t0 = TimestampMs::from_epoch_ms(1_766_114_500_000);
        let issued = store.issue(t0).expect("issue ticket");

        assert!(store.consume(
            issued.expose_for_response(),
            TimestampMs::from_epoch_ms(t0.as_epoch_ms() + 1_000),
        ));
        assert!(!store.consume(
            issued.expose_for_response(),
            TimestampMs::from_epoch_ms(t0.as_epoch_ms() + 1_001),
        ));
        let dbg = format!("{issued:?}");
        assert!(!dbg.contains(issued.expose_for_response()));
        assert!(dbg.contains("[REDACTED]"));

        let expired_ticket = store.issue(t0).expect("issue second ticket");
        assert!(!store.consume(
            expired_ticket.expose_for_response(),
            TimestampMs::from_epoch_ms(t0.as_epoch_ms() + WS_TICKET_TTL_MS),
        ));
    }

    #[test]
    fn cross_channel_credentials_return_403_forbidden() {
        let key = DaemonKey::parse("0123456789abcdef0123456789abcdef").expect("key");
        let auth = DaemonAuth::new(key);

        let principal = AgentPrincipal {
            workspace_id: WorkspaceId::parse("ws_test_1234").expect("ws"),
            node_id: NodeId::parse("source/game-core").expect("node"),
            launch_id: NonEmptyText::parse("sess_1").expect("sess"),
        };
        let agent_token = auth
            .agent_tokens()
            .issue(principal.clone())
            .expect("issue agent token");

        let mut agent_headers = HeaderMap::new();
        agent_headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {agent_token}")).expect("hdr"),
        );

        let boss_err = auth
            .authenticate_boss(&agent_headers)
            .expect_err("agent token must be forbidden on BOSS routes");
        assert_eq!(boss_err.status, axum::http::StatusCode::FORBIDDEN);
        assert_eq!(
            auth.authenticate_agent(&agent_headers)
                .expect("valid agent"),
            principal
        );

        let mut boss_headers = HeaderMap::new();
        boss_headers.insert(
            HEADER_MELLOS_KEY,
            HeaderValue::from_static("0123456789abcdef0123456789abcdef"),
        );
        let agent_err = auth
            .authenticate_agent(&boss_headers)
            .expect_err("daemon key must be forbidden on agent routes");
        assert_eq!(agent_err.status, axum::http::StatusCode::FORBIDDEN);
        auth.authenticate_boss(&boss_headers).expect("valid boss");
    }

    #[test]
    fn revoke_launch_preserves_newer_launch_and_unrelated_tokens() {
        let registry = AgentTokenRegistry::new();
        let ws1 = WorkspaceId::parse("ws_test_1").expect("ws1");
        let ws2 = WorkspaceId::parse("ws_test_2").expect("ws2");
        let node1 = NodeId::parse("root").expect("node1");
        let node2 = NodeId::parse("child").expect("node2");
        let launch1 = NonEmptyText::parse("launch_1").expect("launch1");
        let launch2 = NonEmptyText::parse("launch_2").expect("launch2");

        let old_principal = AgentPrincipal {
            workspace_id: ws1.clone(),
            node_id: node1.clone(),
            launch_id: launch1.clone(),
        };
        let new_principal = AgentPrincipal {
            workspace_id: ws1.clone(),
            node_id: node1.clone(),
            launch_id: launch2.clone(),
        };
        let sibling_principal = AgentPrincipal {
            workspace_id: ws1.clone(),
            node_id: node2.clone(),
            launch_id: launch1.clone(),
        };
        let other_ws_principal = AgentPrincipal {
            workspace_id: ws2.clone(),
            node_id: node1.clone(),
            launch_id: launch1.clone(),
        };

        let old_token = registry.issue(old_principal).expect("issue old");
        let new_token = registry.issue(new_principal.clone()).expect("issue new");
        let sibling_token = registry
            .issue(sibling_principal.clone())
            .expect("issue sibling");
        let other_ws_token = registry
            .issue(other_ws_principal.clone())
            .expect("issue other ws");

        assert!(registry.authenticate(&old_token).is_none());
        assert_eq!(
            registry.authenticate(&new_token),
            Some(new_principal.clone())
        );

        // Revoking the older launch must NOT revoke the newer launch token or other nodes/workspaces.
        registry.revoke_launch(&ws1, &node1, &launch1);
        assert_eq!(registry.authenticate(&new_token), Some(new_principal));
        assert_eq!(
            registry.authenticate(&sibling_token),
            Some(sibling_principal.clone())
        );
        assert_eq!(
            registry.authenticate(&other_ws_token),
            Some(other_ws_principal.clone())
        );

        // Revoking the active launch removes only that exact launch.
        registry.revoke_launch(&ws1, &node1, &launch2);
        assert!(registry.authenticate(&new_token).is_none());
        assert_eq!(
            registry.authenticate(&sibling_token),
            Some(sibling_principal)
        );
        assert_eq!(
            registry.authenticate(&other_ws_token),
            Some(other_ws_principal)
        );
    }
}
