use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiErrorCode {
    Unauthorized,
    ForbiddenOrigin,
    WorkspaceNotFound,
    NodeNotFound,
    PtyNotFound,
    InvalidRequest,
    TopologyValidationFailed,
    ConcurrencyCapReached,
    AgentUnavailable,
    InternalError,
}

impl ApiErrorCode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unauthorized => "UNAUTHORIZED",
            Self::ForbiddenOrigin => "FORBIDDEN_ORIGIN",
            Self::WorkspaceNotFound => "WORKSPACE_NOT_FOUND",
            Self::NodeNotFound => "NODE_NOT_FOUND",
            Self::PtyNotFound => "PTY_NOT_FOUND",
            Self::InvalidRequest => "INVALID_REQUEST",
            Self::TopologyValidationFailed => "TOPOLOGY_VALIDATION_FAILED",
            Self::ConcurrencyCapReached => "CONCURRENCY_CAP_REACHED",
            Self::AgentUnavailable => "AGENT_UNAVAILABLE",
            Self::InternalError => "INTERNAL_ERROR",
        }
    }
}

/// Uniform HTTP error envelope returned for every non-2xx daemon response.
#[derive(Debug, Clone)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: ApiErrorCode,
    pub message: String,
    pub details: Value,
}

#[derive(Serialize)]
struct ErrorEnvelope<'a> {
    error: ErrorBody<'a>,
}

#[derive(Serialize)]
struct ErrorBody<'a> {
    code: &'static str,
    message: &'a str,
    details: &'a Value,
}

impl ApiError {
    #[must_use]
    pub fn new(
        status: StatusCode,
        code: ApiErrorCode,
        message: impl Into<String>,
        details: Value,
    ) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            details,
        }
    }

    #[must_use]
    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            ApiErrorCode::Unauthorized,
            message,
            json!({}),
        )
    }

    #[must_use]
    pub fn forbidden_channel(message: impl Into<String>) -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            ApiErrorCode::Unauthorized,
            message,
            json!({}),
        )
    }

    #[must_use]
    pub fn forbidden_origin(origin: &str) -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            ApiErrorCode::ForbiddenOrigin,
            format!("origin '{origin}' is not permitted by mellosd loopback whitelist"),
            json!({ "origin": origin }),
        )
    }

    #[must_use]
    pub fn invalid_request(message: impl Into<String>) -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            ApiErrorCode::InvalidRequest,
            message,
            json!({}),
        )
    }

    #[must_use]
    pub fn not_found(code: ApiErrorCode, message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, code, message, json!({}))
    }

    #[must_use]
    pub fn unprocessable(code: ApiErrorCode, message: impl Into<String>, details: Value) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, code, message, details)
    }

    #[must_use]
    pub fn conflict(code: ApiErrorCode, message: impl Into<String>, details: Value) -> Self {
        Self::new(StatusCode::CONFLICT, code, message, details)
    }

    #[must_use]
    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            ApiErrorCode::InternalError,
            message,
            json!({}),
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = ErrorEnvelope {
            error: ErrorBody {
                code: self.code.as_str(),
                message: &self.message,
                details: &self.details,
            },
        };
        (self.status, Json(body)).into_response()
    }
}

impl From<mellos_store::error::StoreError> for ApiError {
    fn from(err: mellos_store::error::StoreError) -> Self {
        Self::internal(format!("persistence error: {err}"))
    }
}
