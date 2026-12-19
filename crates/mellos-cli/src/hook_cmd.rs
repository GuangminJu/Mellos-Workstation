use mellos_adapters::adapter::{
    HookVerdict, RenderedHookOutput, evaluate_bare_run_passthrough, render_hook_output,
};
use mellos_adapters::capabilities::HookDecisionFormat;
use mellos_core::data::node::{AgentKind, NodeId};
use mellos_core::data::text::NonEmptyText;

use crate::credentials::DaemonRuntimePaths;
use crate::daemon_client::{AgentDaemonClient, AgentHookRequest, AgentHookResponse};

/// Canonical hook event names sent to `POST /api/v1/agent/hook`.
pub fn normalize_hook_event(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "pretooluse" | "pre_tool_use" | "before_tool" => "pre_tool_use".to_owned(),
        "posttooluse" | "post_tool_use" | "after_tool" => "post_tool_use".to_owned(),
        "userpromptsubmit" | "user_prompt_submit" => "user_prompt_submit".to_owned(),
        "stop" | "session_stop" => "stop".to_owned(),
        other if !other.is_empty() => other.to_owned(),
        _ => "pre_tool_use".to_owned(),
    }
}

/// Resolves the verified hook wire/exit format for each agent CLI.
pub fn hook_format_for_agent(agent: &str) -> HookDecisionFormat {
    match AgentKind::parse(agent) {
        Ok(AgentKind::Agy) => HookDecisionFormat::AgyExit0Json,
        Ok(AgentKind::Claude | AgentKind::Codex | AgentKind::Custom(_)) | Err(_) => {
            HookDecisionFormat::Exit2OrJson
        }
    }
}

/// Boundary parser normalizing raw hook stdin JSON across `agy`, `codex`, `claude`, and `generic`.
pub fn parse_hook_stdin_request(
    agent: &str,
    event_override: Option<&str>,
    stdin_raw: &str,
) -> AgentHookRequest {
    let raw_payload = if stdin_raw.trim().is_empty() {
        serde_json::json!({})
    } else {
        serde_json::from_str::<serde_json::Value>(stdin_raw)
            .unwrap_or_else(|_| serde_json::json!({ "raw_text": stdin_raw }))
    };

    let inferred_event = event_override
        .map(str::to_owned)
        .or_else(|| {
            raw_payload
                .get("event")
                .or_else(|| raw_payload.get("hook_event_name"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "pre_tool_use".to_owned());

    let tool_name = raw_payload
        .get("tool_name")
        .or_else(|| raw_payload.get("tool"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);

    let mut target_paths = Vec::new();
    collect_path_fields(&raw_payload, &mut target_paths);
    if let Some(tool_input) = raw_payload.get("tool_input") {
        collect_path_fields(tool_input, &mut target_paths);
    }

    let tool_input = raw_payload.get("tool_input").unwrap_or(&raw_payload);

    let command_line = raw_payload
        .get("command_line")
        .or_else(|| tool_input.get("command"))
        .or_else(|| tool_input.get("CommandLine"))
        .or_else(|| tool_input.get("cmd"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);

    AgentHookRequest {
        agent: agent.trim().to_ascii_lowercase(),
        event: normalize_hook_event(&inferred_event),
        tool_name,
        target_paths,
        command_line,
        raw_payload,
    }
}

fn collect_path_fields(obj: &serde_json::Value, out: &mut Vec<String>) {
    const SINGLE_KEYS: &[&str] = &[
        "file_path",
        "path",
        "target_file",
        "TargetFile",
        "target_path",
        "AbsolutePath",
        "directory",
    ];
    const ARRAY_KEYS: &[&str] = &["target_paths", "paths", "files"];
    for key in SINGLE_KEYS {
        if let Some(val) = obj.get(*key).and_then(serde_json::Value::as_str)
            && !val.trim().is_empty()
            && !out.iter().any(|existing| existing == val)
        {
            out.push(val.to_owned());
        }
    }

    for key in ARRAY_KEYS {
        if let Some(items) = obj.get(*key).and_then(serde_json::Value::as_array) {
            for item in items {
                if let Some(val) = item.as_str()
                    && !val.trim().is_empty()
                    && !out.iter().any(|existing| existing == val)
                {
                    out.push(val.to_owned());
                }
            }
        }
    }
}

/// Converts a daemon `AgentHookResponse` into the adapter-specific `HookVerdict`.
pub fn response_to_verdict(resp: &AgentHookResponse) -> HookVerdict {
    if resp.decision.eq_ignore_ascii_case("deny") {
        let reason_raw = resp
            .reason
            .as_deref()
            .unwrap_or("Blocked by Mellos directory boundary policy");
        let reason = NonEmptyText::parse(reason_raw)
            .unwrap_or_else(|_| NonEmptyText::parse("Blocked by Mellos").expect("static fallback"));
        let suggested_tool = resp
            .suggested_action
            .as_ref()
            .and_then(|act| NonEmptyText::parse(&act.tool).ok());
        let suggested_to_node = resp
            .suggested_action
            .as_ref()
            .and_then(|act| act.to_node.as_deref())
            .and_then(|raw| NodeId::parse(raw).ok());
        HookVerdict::Deny {
            reason,
            suggested_tool,
            suggested_to_node,
        }
    } else {
        HookVerdict::Allow {
            prompt_prefix: resp.prompt_prefix.clone(),
        }
    }
}

/// Executes `mellos hook --agent <agent> [--event <event>]` with zero-pollution bare-run bypass.
///
/// When `mellos_token_env` is absent or empty, returns allow in sub-millisecond time with zero
/// network or filesystem I/O. When present, forwards to `POST /api/v1/agent/hook` and fails closed
/// if the daemon is unreachable.
pub async fn run_hook_command(
    agent: &str,
    event_override: Option<&str>,
    stdin_raw: &str,
    mellos_token_env: Option<&str>,
    daemon_url_env: Option<&str>,
    paths: &DaemonRuntimePaths,
) -> RenderedHookOutput {
    if let Some(passthrough) = evaluate_bare_run_passthrough(mellos_token_env) {
        return passthrough;
    }

    let format = hook_format_for_agent(agent);
    let token_raw = mellos_token_env.unwrap_or_default();

    let client = match AgentDaemonClient::from_env_or_discovery(daemon_url_env, token_raw, paths) {
        Ok(client) => client,
        Err(err) => {
            let reason = NonEmptyText::parse(&format!(
                "Mellos managed hook configuration invalid: {err}"
            ))
            .unwrap_or_else(|_| {
                NonEmptyText::parse("Mellos managed hook configuration invalid")
                    .expect("static fallback")
            });
            return render_hook_output(
                format,
                &HookVerdict::Deny {
                    reason,
                    suggested_tool: None,
                    suggested_to_node: None,
                },
            );
        }
    };

    let request = parse_hook_stdin_request(agent, event_override, stdin_raw);
    match client.evaluate_hook(&request).await {
        Ok(resp) => {
            let verdict = response_to_verdict(&resp);
            render_hook_output(format, &verdict)
        }
        Err(err) => {
            let reason = NonEmptyText::parse(&format!(
                "Mellos daemon unreachable during managed hook check: {err}"
            ))
            .unwrap_or_else(|_| {
                NonEmptyText::parse("Mellos daemon unreachable").expect("static fallback")
            });
            render_hook_output(
                format,
                &HookVerdict::Deny {
                    reason,
                    suggested_tool: None,
                    suggested_to_node: None,
                },
            )
        }
    }
}
