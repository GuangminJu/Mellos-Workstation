use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};

use crate::daemon_client::AgentDaemonClient;
use crate::mcp_catalog::{all_mcp_tools, is_known_governance_tool};

pub const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

const JSONRPC_PARSE_ERROR: i32 = -32700;
const JSONRPC_INVALID_REQUEST: i32 = -32600;
const JSONRPC_METHOD_NOT_FOUND: i32 = -32601;
const JSONRPC_INVALID_PARAMS: i32 = -32602;

#[derive(Debug, Error)]
pub enum McpServerError {
    #[error("stdio read error: {source}")]
    ReadIo {
        #[source]
        source: std::io::Error,
    },
    #[error("stdio write error: {source}")]
    WriteIo {
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    jsonrpc: String,
    #[serde(default)]
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Serialize)]
struct JsonRpcResponse {
    jsonrpc: &'static str,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<JsonRpcErrorBody>,
}

#[derive(Debug, Serialize)]
struct JsonRpcErrorBody {
    code: i32,
    message: String,
}

impl JsonRpcResponse {
    fn ok(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: Some(result),
            error: None,
        }
    }

    fn err(id: Value, code: i32, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: None,
            error: Some(JsonRpcErrorBody {
                code,
                message: message.into(),
            }),
        }
    }
}

#[derive(Debug, Deserialize)]
struct ToolCallParams {
    name: String,
    #[serde(default)]
    arguments: Value,
}

/// Runs the newline-delimited JSON-RPC 2.0 MCP server loop over arbitrary async streams
/// (stdin/stdout in production, in-memory duplex streams in tests).
pub async fn run_mcp_stdio_loop<R, W>(
    mut reader: R,
    mut writer: W,
    client: &AgentDaemonClient,
) -> Result<(), McpServerError>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut line = String::new();
    loop {
        line.clear();
        let bytes_read = reader
            .read_line(&mut line)
            .await
            .map_err(|source| McpServerError::ReadIo { source })?;
        if bytes_read == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        if let Some(response) = handle_jsonrpc_line(trimmed, client).await {
            let encoded = serde_json::to_string(&response).expect("JSON-RPC response serializes");
            writer
                .write_all(encoded.as_bytes())
                .await
                .map_err(|source| McpServerError::WriteIo { source })?;
            writer
                .write_all(b"\n")
                .await
                .map_err(|source| McpServerError::WriteIo { source })?;
            writer
                .flush()
                .await
                .map_err(|source| McpServerError::WriteIo { source })?;
        }
    }
    Ok(())
}

async fn handle_jsonrpc_line(raw: &str, client: &AgentDaemonClient) -> Option<JsonRpcResponse> {
    let request: JsonRpcRequest = match serde_json::from_str(raw) {
        Ok(req) => req,
        Err(err) => {
            return Some(JsonRpcResponse::err(
                Value::Null,
                JSONRPC_PARSE_ERROR,
                format!("Parse error: {err}"),
            ));
        }
    };

    if request.jsonrpc != "2.0" {
        return Some(JsonRpcResponse::err(
            request.id.unwrap_or(Value::Null),
            JSONRPC_INVALID_REQUEST,
            "Invalid Request: jsonrpc must be \"2.0\"",
        ));
    }

    // Notifications omit `id` and MUST NOT emit a response.
    let id = request.id?;

    let response = match request.method.as_str() {
        "initialize" => JsonRpcResponse::ok(
            id,
            json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {
                    "tools": {
                        "listChanged": false
                    }
                },
                "serverInfo": {
                    "name": "mellos-mcp",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }),
        ),
        "ping" => JsonRpcResponse::ok(id, json!({})),
        "tools/list" => {
            let tools = all_mcp_tools();
            JsonRpcResponse::ok(id, json!({ "tools": tools }))
        }
        "tools/call" => handle_tool_call(id, request.params, client).await,
        other => JsonRpcResponse::err(
            id,
            JSONRPC_METHOD_NOT_FOUND,
            format!("Method not found: '{other}'"),
        ),
    };

    Some(response)
}

async fn handle_tool_call(
    id: Value,
    params: Value,
    client: &AgentDaemonClient,
) -> JsonRpcResponse {
    let parsed: ToolCallParams = match serde_json::from_value(params) {
        Ok(val) => val,
        Err(err) => {
            return JsonRpcResponse::err(
                id,
                JSONRPC_INVALID_PARAMS,
                format!("Invalid tools/call params: {err}"),
            );
        }
    };

    if !is_known_governance_tool(&parsed.name) {
        return JsonRpcResponse::err(
            id,
            JSONRPC_INVALID_PARAMS,
            format!("Unknown governance tool '{}'", parsed.name),
        );
    }

    let args = if parsed.arguments.is_null() {
        json!({})
    } else if parsed.arguments.is_object() {
        parsed.arguments
    } else {
        return JsonRpcResponse::err(
            id,
            JSONRPC_INVALID_PARAMS,
            "Tool arguments must be a JSON object",
        );
    };

    match client.call_tool(&parsed.name, &args).await {
        Ok(resp) => {
            let rendered = serde_json::to_string_pretty(&resp.result)
                .unwrap_or_else(|_| resp.result.to_string());
            JsonRpcResponse::ok(
                id,
                json!({
                    "content": [
                        {
                            "type": "text",
                            "text": rendered
                        }
                    ],
                    "isError": !resp.ok
                }),
            )
        }
        Err(err) => JsonRpcResponse::ok(
            id,
            json!({
                "content": [
                    {
                        "type": "text",
                        "text": err.to_string()
                    }
                ],
                "isError": true
            }),
        ),
    }
}
