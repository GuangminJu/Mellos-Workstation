//! Hidden commands run by `agy`'s own `--settings` title command and `.agents/hooks.json`
//! hooks. Both talk to `mellosd` over the agent HTTP channel with short timeouts and fail open
//! (always exiting 0) so transient errors never disable `agy`'s title hook or block a turn.

use std::io::Read;
use std::time::{Duration, Instant};

use clap::ValueEnum;
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::credentials::DaemonRuntimePaths;
use crate::daemon_client::{AgentDaemonClient, AgentToolResponse};
use crate::tool_cmds::{ack_inbox_delivery, delivery_id_from_result};

pub const AGY_TITLE_TIMEOUT: Duration = Duration::from_secs(2);
pub const AGY_HOOK_TIMEOUT: Duration = Duration::from_secs(3);

const PROGRAM_ACTIVITY_TOOL: &str = "program_activity";
const AGY_HOOK_TOOL: &str = "agy_hook";
const AGY_TITLE_SOURCE: &str = "agy_title";

/// Hook event passed to `mellos agy-hook <pre-invocation|stop>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum AgyHookEvent {
    PreInvocation,
    Stop,
}

impl AgyHookEvent {
    #[must_use]
    pub const fn as_wire_str(self) -> &'static str {
        match self {
            Self::PreInvocation => "pre_invocation",
            Self::Stop => "stop",
        }
    }
}

/// Daemon activity state derived from `agy`'s official `title` JSON payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgyReportedActivity {
    Blocked,
    Failed,
    Working,
    AtInput,
}

impl AgyReportedActivity {
    #[must_use]
    pub const fn as_wire_str(self) -> &'static str {
        match self {
            Self::Blocked => "blocked",
            Self::Failed => "failed",
            Self::Working => "working",
            Self::AtInput => "at_input",
        }
    }
}

/// Parsed subset of `agy`'s `title` JSON payload ready to forward to `program_activity`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgyTitleReport {
    pub activity: AgyReportedActivity,
    pub conversation_id: Option<String>,
    pub transcript_path: Option<String>,
}

/// Request body sent to `POST /api/v1/agent/tool/agy_hook`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgyHookRequestPayload {
    pub event: &'static str,
    pub conversation_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transcript_path: Option<String>,
    pub termination_reason: Option<String>,
    pub continuation_active: Option<bool>,
    pub fully_idle: Option<bool>,
}

fn non_empty_trimmed(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn parse_json_object(raw: &str) -> Option<Map<String, Value>> {
    let trimmed = raw.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return None;
    }
    match serde_json::from_str::<Value>(trimmed).ok()? {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

fn any_subagent_waiting(obj: &Map<String, Value>) -> bool {
    obj.get("subagents")
        .and_then(Value::as_array)
        .is_some_and(|items| {
            items
                .iter()
                .any(|item| item.get("status").and_then(Value::as_str) == Some("waiting"))
        })
}

/// Parses `agy`'s `title` JSON payload and maps it to a daemon activity state.
///
/// Unknown or missing fields are ignored; returns `None` when the payload is unreadable or has an
/// unknown/missing `agent_state` with no blocking condition.
#[must_use]
pub fn parse_agy_title_report(raw: &str) -> Option<AgyTitleReport> {
    let obj = parse_json_object(raw)?;
    let agent_state = obj.get("agent_state").and_then(Value::as_str);
    let confirmation_pending = obj
        .get("tool_confirmation_pending")
        .and_then(Value::as_bool)
        == Some(true);

    let activity =
        if confirmation_pending || agent_state == Some("reviewing") || any_subagent_waiting(&obj) {
            AgyReportedActivity::Blocked
        } else {
            match agent_state? {
                "error" => AgyReportedActivity::Failed,
                "working" | "tool_use" | "initializing" | "authenticating" => {
                    AgyReportedActivity::Working
                }
                "idle" => AgyReportedActivity::AtInput,
                _ => return None,
            }
        };

    let conversation_id = non_empty_trimmed(obj.get("conversation_id").and_then(Value::as_str));
    let transcript_path = non_empty_trimmed(obj.get("transcript_path").and_then(Value::as_str));
    Some(AgyTitleReport {
        activity,
        conversation_id,
        transcript_path,
    })
}

/// Builds the JSON payload sent to `POST /api/v1/agent/tool/program_activity`.
#[must_use]
pub fn build_agy_title_payload(report: &AgyTitleReport) -> Value {
    let mut map = Map::new();
    map.insert(
        "activity".to_owned(),
        Value::String(report.activity.as_wire_str().to_owned()),
    );
    map.insert(
        "source".to_owned(),
        Value::String(AGY_TITLE_SOURCE.to_owned()),
    );
    if let Some(conversation_id) = &report.conversation_id {
        map.insert(
            "conversation_id".to_owned(),
            Value::String(conversation_id.clone()),
        );
    }
    if let Some(transcript_path) = &report.transcript_path {
        map.insert(
            "transcript_path".to_owned(),
            Value::String(transcript_path.clone()),
        );
    }
    Value::Object(map)
}

/// Formats the single-line window title printed by `mellos report-agy-state`.
#[must_use]
pub fn format_window_title(module_id: Option<&str>) -> String {
    match non_empty_trimmed(module_id) {
        Some(id) => {
            let single_line: String = id
                .chars()
                .map(|ch| if ch == '\r' || ch == '\n' { ' ' } else { ch })
                .collect();
            format!("Mellos · {single_line}")
        }
        None => "Mellos".to_owned(),
    }
}

/// Parses `agy`'s `PreInvocation` / `Stop` hook JSON payload into the daemon tool request body.
#[must_use]
pub fn parse_agy_hook_request(event: AgyHookEvent, raw: &str) -> Option<AgyHookRequestPayload> {
    let obj = parse_json_object(raw)?;
    Some(AgyHookRequestPayload {
        event: event.as_wire_str(),
        conversation_id: non_empty_trimmed(obj.get("conversationId").and_then(Value::as_str)),
        transcript_path: non_empty_trimmed(obj.get("transcriptPath").and_then(Value::as_str)),
        termination_reason: non_empty_trimmed(obj.get("terminationReason").and_then(Value::as_str)),
        continuation_active: obj.get("continuationActive").and_then(Value::as_bool),
        fully_idle: obj.get("fullyIdle").and_then(Value::as_bool),
    })
}

fn format_delivered_messages(messages: &[&str]) -> String {
    let joined = messages.join("\n\n");
    format!(
        "The following Mellos message(s) have already been collected from your inbox. \
         Act on them directly; do not run `mellos inbox` for these messages.\n\n{joined}"
    )
}

/// Formats the strict camelCase JSON output expected by `agy`'s `PreInvocation` / `Stop` hooks.
#[must_use]
pub fn format_agy_hook_output(event: AgyHookEvent, response: &AgentToolResponse) -> String {
    if !response.ok {
        return "{}".to_owned();
    }
    let messages: Vec<&str> = response.result["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|msg| !msg.trim().is_empty())
        .collect();
    if messages.is_empty() {
        return "{}".to_owned();
    }

    let text = format_delivered_messages(&messages);
    let output = match event {
        AgyHookEvent::PreInvocation => json!({
            "injectSteps": [
                {
                    "systemMessage": {
                        "systemMessage": text
                    }
                }
            ]
        }),
        AgyHookEvent::Stop => json!({
            "decision": "continue",
            "reason": text
        }),
    };
    serde_json::to_string(&output).unwrap_or_else(|_| "{}".to_owned())
}

/// Reports `agy`'s title state if parseable and returns the window title line. Never fails.
pub async fn report_agy_state_with_client(
    client: Option<&AgentDaemonClient>,
    stdin_raw: &str,
    module_id: Option<&str>,
    timeout: Duration,
) -> String {
    if let (Some(client), Some(report)) = (client, parse_agy_title_report(stdin_raw)) {
        let payload = build_agy_title_payload(&report);
        let _ = client
            .call_tool(PROGRAM_ACTIVITY_TOOL, &payload, Some(timeout))
            .await;
    }
    format_window_title(module_id)
}

/// Handles an `agy` `PreInvocation` or `Stop` hook invocation and returns strict JSON. Never fails.
pub async fn run_agy_hook_with_client(
    client: Option<&AgentDaemonClient>,
    event: AgyHookEvent,
    stdin_raw: &str,
    timeout: Duration,
) -> String {
    let Some(client) = client else {
        return "{}".to_owned();
    };
    let Some(request) = parse_agy_hook_request(event, stdin_raw) else {
        return "{}".to_owned();
    };
    let Ok(payload) = serde_json::to_value(&request) else {
        return "{}".to_owned();
    };
    let started = Instant::now();
    match client
        .call_tool(AGY_HOOK_TOOL, &payload, Some(timeout))
        .await
    {
        Ok(resp) => {
            let rendered = format_agy_hook_output(event, &resp);
            if resp.ok
                && let Some(delivery_id) = delivery_id_from_result(&resp.result)
            {
                let remaining = timeout
                    .saturating_sub(started.elapsed())
                    .max(Duration::from_millis(200).min(timeout));
                let _ = ack_inbox_delivery(client, delivery_id, remaining).await;
            }
            rendered
        }
        Err(_) => "{}".to_owned(),
    }
}

fn read_stdin_lossy() -> String {
    let mut buf = String::new();
    let _ = std::io::stdin().read_to_string(&mut buf);
    buf
}

fn try_load_agent_client(paths: &DaemonRuntimePaths) -> Option<AgentDaemonClient> {
    let token = std::env::var("MELLOS_TOKEN").ok()?;
    let daemon_url = std::env::var("MELLOS_DAEMON_URL").ok();
    AgentDaemonClient::from_env_or_discovery(daemon_url.as_deref(), &token, paths).ok()
}

/// Entrypoint for `mellos report-agy-state`. Always exits 0.
pub async fn run_report_agy_state(paths: Option<&DaemonRuntimePaths>) -> i32 {
    let stdin_raw = read_stdin_lossy();
    let module_id = std::env::var("MELLOS_MODULE_ID").ok();
    let client = paths.and_then(try_load_agent_client);
    let title = report_agy_state_with_client(
        client.as_ref(),
        &stdin_raw,
        module_id.as_deref(),
        AGY_TITLE_TIMEOUT,
    )
    .await;
    println!("{title}");
    0
}

/// Entrypoint for `mellos agy-hook <pre-invocation|stop>`. Always exits 0.
pub async fn run_agy_hook(paths: Option<&DaemonRuntimePaths>, event: AgyHookEvent) -> i32 {
    let stdin_raw = read_stdin_lossy();
    let client = paths.and_then(try_load_agent_client);
    let rendered =
        run_agy_hook_with_client(client.as_ref(), event, &stdin_raw, AGY_HOOK_TIMEOUT).await;
    println!("{rendered}");
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_state_mapping_covers_every_branch_and_priority() {
        // tool_confirmation_pending overrides working/idle/error
        let blocked_confirm = parse_agy_title_report(
            r#"{"agent_state":"working","tool_confirmation_pending":true,"conversation_id":"conv-1","transcript_path":" C:/agy/transcript_full.jsonl ","unknown_field":42}"#,
        )
        .unwrap();
        assert_eq!(blocked_confirm.activity, AgyReportedActivity::Blocked);
        assert_eq!(blocked_confirm.conversation_id.as_deref(), Some("conv-1"));
        assert_eq!(
            blocked_confirm.transcript_path.as_deref(),
            Some("C:/agy/transcript_full.jsonl")
        );

        // reviewing -> blocked
        let blocked_review = parse_agy_title_report(
            r#"{"agent_state":"reviewing","conversation_id":"   ","transcript_path":"  "}"#,
        )
        .unwrap();
        assert_eq!(blocked_review.activity, AgyReportedActivity::Blocked);
        assert_eq!(blocked_review.conversation_id, None);
        assert_eq!(blocked_review.transcript_path, None);

        // subagent waiting -> blocked even when parent is idle
        let blocked_subagent = parse_agy_title_report(
            r#"{"agent_state":"idle","subagents":[{"id":"s1","status":"running"},{"id":"s2","status":"waiting","extra":true}]}"#,
        )
        .unwrap();
        assert_eq!(blocked_subagent.activity, AgyReportedActivity::Blocked);

        // error -> failed
        let failed = parse_agy_title_report(r#"{"agent_state":"error"}"#).unwrap();
        assert_eq!(failed.activity, AgyReportedActivity::Failed);

        // working / tool_use / initializing / authenticating -> working
        for state in ["working", "tool_use", "initializing", "authenticating"] {
            let parsed = parse_agy_title_report(&format!(r#"{{"agent_state":"{state}"}}"#))
                .expect("mapped working state");
            assert_eq!(parsed.activity, AgyReportedActivity::Working, "{state}");
        }

        // idle -> at_input
        let idle = parse_agy_title_report(r#"{"agent_state":"idle","subagents":[]}"#).unwrap();
        assert_eq!(idle.activity, AgyReportedActivity::AtInput);

        // unknown / missing / malformed -> None (skip reporting)
        assert_eq!(parse_agy_title_report(r#"{"agent_state":"mystery"}"#), None);
        assert_eq!(parse_agy_title_report(r#"{"conversation_id":"c1"}"#), None);
        assert_eq!(parse_agy_title_report("not json"), None);
        assert_eq!(parse_agy_title_report(""), None);
    }

    #[test]
    fn title_payload_omits_empty_optional_fields_and_formats_title() {
        let with_ids = build_agy_title_payload(&AgyTitleReport {
            activity: AgyReportedActivity::Working,
            conversation_id: Some("conv-abc".to_owned()),
            transcript_path: Some("C:/agy/transcript_full.jsonl".to_owned()),
        });
        assert_eq!(
            with_ids,
            json!({
                "activity": "working",
                "source": "agy_title",
                "conversation_id": "conv-abc",
                "transcript_path": "C:/agy/transcript_full.jsonl"
            })
        );

        let without_optionals = build_agy_title_payload(&AgyTitleReport {
            activity: AgyReportedActivity::AtInput,
            conversation_id: None,
            transcript_path: None,
        });
        assert_eq!(
            without_optionals,
            json!({
                "activity": "at_input",
                "source": "agy_title"
            })
        );
        assert!(without_optionals.get("conversation_id").is_none());
        assert!(without_optionals.get("transcript_path").is_none());

        assert_eq!(
            format_window_title(Some("crates/mellos-cli")),
            "Mellos · crates/mellos-cli"
        );
        assert_eq!(format_window_title(Some("  ")), "Mellos");
        assert_eq!(format_window_title(None), "Mellos");
    }

    #[test]
    fn hook_request_parsing_tolerates_unknown_and_missing_fields() {
        let req = parse_agy_hook_request(
            AgyHookEvent::Stop,
            "\u{feff}{\"conversationId\":\"conv-9\",\"transcriptPath\":\" C:/agy/transcript_full.jsonl \",\"terminationReason\":\"end_turn\",\"continuationActive\":false,\"executionNum\":3,\"fullyIdle\":true,\"error\":null,\"futureField\":{\"nested\":1}}",
        )
        .unwrap();
        assert_eq!(
            req,
            AgyHookRequestPayload {
                event: "stop",
                conversation_id: Some("conv-9".to_owned()),
                transcript_path: Some("C:/agy/transcript_full.jsonl".to_owned()),
                termination_reason: Some("end_turn".to_owned()),
                continuation_active: Some(false),
                fully_idle: Some(true),
            }
        );

        let minimal =
            parse_agy_hook_request(AgyHookEvent::PreInvocation, r#"{"transcriptPath":"   "}"#)
                .unwrap();
        assert_eq!(
            minimal,
            AgyHookRequestPayload {
                event: "pre_invocation",
                conversation_id: None,
                transcript_path: None,
                termination_reason: None,
                continuation_active: None,
                fully_idle: None,
            }
        );
        let serialized = serde_json::to_value(&minimal).unwrap();
        assert!(serialized.get("transcript_path").is_none());

        assert_eq!(
            parse_agy_hook_request(AgyHookEvent::PreInvocation, "invalid"),
            None
        );
    }

    #[test]
    fn hook_output_formats_strict_camel_case_json_or_empty_object() {
        let with_messages = AgentToolResponse {
            ok: true,
            tool: "agy_hook".to_owned(),
            result: json!({ "messages": ["[MELLOS MESSAGE | FROM: root]\n> hello", "second"] }),
        };

        let pre = format_agy_hook_output(AgyHookEvent::PreInvocation, &with_messages);
        let pre_val: Value = serde_json::from_str(&pre).unwrap();
        let injected = pre_val["injectSteps"][0]["systemMessage"]["systemMessage"]
            .as_str()
            .expect("injectSteps[0].systemMessage.systemMessage");
        assert!(injected.contains("already been collected from your inbox"));
        assert!(injected.contains("do not run `mellos inbox`"));
        assert!(injected.contains("[MELLOS MESSAGE | FROM: root]\n> hello\n\nsecond"));
        assert_eq!(pre_val.as_object().unwrap().len(), 1);

        let stop = format_agy_hook_output(AgyHookEvent::Stop, &with_messages);
        let stop_val: Value = serde_json::from_str(&stop).unwrap();
        assert_eq!(stop_val["decision"], "continue");
        let reason = stop_val["reason"].as_str().expect("reason");
        assert!(reason.contains("already been collected from your inbox"));
        assert!(reason.contains("do not run `mellos inbox`"));
        assert!(reason.contains("second"));
        assert_eq!(stop_val.as_object().unwrap().len(), 2);

        let empty = AgentToolResponse {
            ok: true,
            tool: "agy_hook".to_owned(),
            result: json!({ "messages": [] }),
        };
        assert_eq!(
            format_agy_hook_output(AgyHookEvent::PreInvocation, &empty),
            "{}"
        );
        assert_eq!(format_agy_hook_output(AgyHookEvent::Stop, &empty), "{}");

        let failed = AgentToolResponse {
            ok: false,
            tool: "agy_hook".to_owned(),
            result: json!({ "messages": ["should ignore"] }),
        };
        assert_eq!(format_agy_hook_output(AgyHookEvent::Stop, &failed), "{}");
    }

    async fn spawn_sequence_http_server(
        responses: Vec<(&'static str, String, Duration)>,
    ) -> (String, tokio::task::JoinHandle<Vec<String>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let handle = tokio::spawn(async move {
            let mut captured = Vec::new();
            for (status, body, delay) in responses {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 8192];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                captured.push(String::from_utf8_lossy(&buf[..n]).into_owned());
                if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }
                let raw = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(raw.as_bytes()).await;
                let _ = stream.shutdown().await;
            }
            captured
        });
        (format!("http://127.0.0.1:{}", addr.port()), handle)
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn run_agy_hook_with_client_sends_inbox_ack_and_fails_open_on_timeout_or_error() {
        use mellos_core::data::daemon_location::LoopbackDaemonUrl;

        use crate::credentials::RedactedSessionToken;

        // 1. Happy path: agy_hook returns delivery_id + messages -> client sends inbox_ack.
        let (url, handle) = spawn_sequence_http_server(vec![
            (
                "200 OK",
                json!({
                    "ok": true,
                    "tool": "agy_hook",
                    "result": {
                        "delivery_id": "dlv_hook_01",
                        "messages": ["[MELLOS MESSAGE | FROM: root]\n> ship it"]
                    }
                })
                .to_string(),
                Duration::ZERO,
            ),
            (
                "200 OK",
                json!({
                    "ok": true,
                    "tool": "inbox_ack",
                    "result": { "acknowledged": true }
                })
                .to_string(),
                Duration::ZERO,
            ),
        ])
        .await;
        let client = AgentDaemonClient::new(
            LoopbackDaemonUrl::parse(&url).unwrap(),
            RedactedSessionToken::parse("tok_hook_ack_01").unwrap(),
        )
        .unwrap();

        let rendered = run_agy_hook_with_client(
            Some(&client),
            AgyHookEvent::Stop,
            r#"{"conversationId":"conv-1","terminationReason":"NO_TOOL_CALL"}"#,
            Duration::from_secs(2),
        )
        .await;
        let requests = handle.await.unwrap();
        assert_eq!(requests.len(), 2);
        assert!(requests[0].contains("POST /api/v1/agent/tool/agy_hook"));
        assert!(requests[1].contains("POST /api/v1/agent/tool/inbox_ack"));
        let ack_body: Value =
            serde_json::from_str(requests[1].split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(ack_body, json!({ "delivery_id": "dlv_hook_01" }));

        let parsed: Value = serde_json::from_str(&rendered).unwrap();
        assert_eq!(parsed["decision"], "continue");
        assert!(parsed["reason"].as_str().unwrap().contains("ship it"));

        // 2. Fail-open when inbox_ack itself errors: formatted hook JSON is still returned.
        let (ack_err_url, ack_err_handle) = spawn_sequence_http_server(vec![
            (
                "200 OK",
                json!({
                    "ok": true,
                    "tool": "agy_hook",
                    "result": {
                        "delivery_id": "dlv_hook_02",
                        "messages": ["keep going"]
                    }
                })
                .to_string(),
                Duration::ZERO,
            ),
            (
                "500 Internal Server Error",
                r#"{"error":{"code":"INTERNAL","message":"sqlite busy"}}"#.to_owned(),
                Duration::ZERO,
            ),
        ])
        .await;
        let ack_err_client = AgentDaemonClient::new(
            LoopbackDaemonUrl::parse(&ack_err_url).unwrap(),
            RedactedSessionToken::parse("tok_hook_ack_02").unwrap(),
        )
        .unwrap();
        let ack_err_rendered = run_agy_hook_with_client(
            Some(&ack_err_client),
            AgyHookEvent::PreInvocation,
            r#"{"conversationId":"conv-1"}"#,
            Duration::from_secs(2),
        )
        .await;
        let _ = ack_err_handle.await.unwrap();
        let ack_err_val: Value = serde_json::from_str(&ack_err_rendered).unwrap();
        assert!(
            ack_err_val["injectSteps"][0]["systemMessage"]["systemMessage"]
                .as_str()
                .unwrap()
                .contains("keep going")
        );

        // 3. Timeout on agy_hook fails open with "{}".
        let (slow_url, slow_handle) = spawn_sequence_http_server(vec![(
            "200 OK",
            json!({
                "ok": true,
                "tool": "agy_hook",
                "result": { "delivery_id": "dlv_slow", "messages": ["late"] }
            })
            .to_string(),
            Duration::from_millis(400),
        )])
        .await;
        let slow_client = AgentDaemonClient::new(
            LoopbackDaemonUrl::parse(&slow_url).unwrap(),
            RedactedSessionToken::parse("tok_hook_ack_03").unwrap(),
        )
        .unwrap();
        let timed_out = run_agy_hook_with_client(
            Some(&slow_client),
            AgyHookEvent::Stop,
            r#"{"conversationId":"conv-1"}"#,
            Duration::from_millis(80),
        )
        .await;
        assert_eq!(timed_out, "{}");
        let _ = slow_handle.await;

        // 4. HTTP error on agy_hook fails open with "{}".
        let (err_url, err_handle) = spawn_sequence_http_server(vec![(
            "503 Service Unavailable",
            r#"{"error":{"code":"UNAVAILABLE","message":"busy"}}"#.to_owned(),
            Duration::ZERO,
        )])
        .await;
        let err_client = AgentDaemonClient::new(
            LoopbackDaemonUrl::parse(&err_url).unwrap(),
            RedactedSessionToken::parse("tok_hook_ack_04").unwrap(),
        )
        .unwrap();
        let err_rendered = run_agy_hook_with_client(
            Some(&err_client),
            AgyHookEvent::Stop,
            r#"{"conversationId":"conv-1"}"#,
            Duration::from_secs(2),
        )
        .await;
        let _ = err_handle.await.unwrap();
        assert_eq!(err_rendered, "{}");
    }
}
