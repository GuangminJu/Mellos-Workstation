use std::sync::Arc;

use serde::Serialize;
use serde_json::Value;

use crate::api_error::{ApiError, ApiErrorCode};
use crate::orchestrator::Orchestrator;
use crate::security::AgentPrincipal;

#[derive(Debug, Clone, Serialize)]
pub struct AgentToolResponse {
    pub ok: bool,
    pub tool: String,
    pub result: Value,
}

impl Orchestrator {
    /// Dispatches one of the 13 isomorphic governance tools (`POST /api/v1/agent/tool/:name`).
    pub async fn dispatch_agent_tool(
        self: &Arc<Self>,
        principal: &AgentPrincipal,
        tool_name: &str,
        payload: Value,
    ) -> Result<AgentToolResponse, ApiError> {
        let result = match tool_name {
            "share_thought" => self.tool_share_thought(principal, payload)?,
            "resolve_thought" => self.tool_resolve_thought(principal, payload)?,
            "report_status" => self.tool_report_status(principal, payload)?,
            "create_directory_unit" => self.tool_create_directory_unit(principal, payload)?,
            "request_delete_directory" => self.tool_request_delete_directory(principal, payload)?,
            "promote_leaf_to_manager" => self.tool_promote_leaf_to_manager(principal, payload)?,
            "open_work_order" => self.tool_open_work_order(principal, payload)?,
            "respond_work_order" => self.tool_respond_work_order(principal, payload)?,
            "list_inbox" => self.tool_list_inbox(principal, payload)?,
            "complete_work_order" => self.tool_complete_work_order(principal, payload).await?,
            "request_waiver" => self.tool_request_waiver(principal, payload)?,
            "get_tree_topology" => self.tool_get_tree_topology(principal, payload)?,
            "run_build_test" => self.tool_run_build_test(principal, payload).await?,
            unknown => {
                return Err(ApiError::not_found(
                    ApiErrorCode::InvalidRequest,
                    format!("unknown agent tool '{unknown}'"),
                ));
            }
        };

        Ok(AgentToolResponse {
            ok: true,
            tool: tool_name.to_owned(),
            result,
        })
    }
}
