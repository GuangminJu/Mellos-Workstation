use serde::Serialize;
use serde_json::{Value, json};

pub const GOVERNANCE_TOOL_NAMES: &[&str] = &[
    "share_thought",
    "resolve_thought",
    "report_status",
    "create_directory_unit",
    "request_delete_directory",
    "promote_leaf_to_manager",
    "open_work_order",
    "respond_work_order",
    "list_inbox",
    "complete_work_order",
    "request_waiver",
    "get_tree_topology",
    "run_build_test",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolDescriptor {
    pub name: &'static str,
    pub description: &'static str,
    pub input_schema: Value,
}

pub fn is_known_governance_tool(name: &str) -> bool {
    GOVERNANCE_TOOL_NAMES.contains(&name)
}

/// The governance tools an agent calls with `mellos tool <name> --json '<payload>'`, each with
/// the JSON schema of its payload.
#[allow(clippy::too_many_lines)]
pub fn all_tools() -> Vec<ToolDescriptor> {
    vec![
        ToolDescriptor {
            name: "share_thought",
            description: "Share a concise human-prose note, yellow hesitation, or red alert (<= 140 chars) with file evidence; linking related_order_id on red opens the Conflict Comparison Card.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "level": { "type": "string", "enum": ["note", "yellow", "red"] },
                    "category": {
                        "type": "string",
                        "enum": [
                            "generality_erosion",
                            "hardcode_or_demo_risk",
                            "boundary_leak",
                            "design_tradeoff",
                            "ambiguous_requirement",
                            "dependency_conflict",
                            "progress_note"
                        ]
                    },
                    "summary": { "type": "string", "minLength": 1, "maxLength": 140 },
                    "evidence": {
                        "type": "array",
                        "items": { "type": "string", "minLength": 1 },
                        "minItems": 1
                    },
                    "options": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": { "type": "string" },
                                "label": { "type": "string" },
                                "tradeoff": { "type": "string" }
                            },
                            "required": ["id", "label", "tradeoff"]
                        }
                    },
                    "related_order_id": { "type": "string" }
                },
                "required": ["level", "category", "summary", "evidence"]
            }),
        },
        ToolDescriptor {
            name: "resolve_thought",
            description: "Resolve an open thought after the concern has been addressed or ruled on. A thought that paused its author is resolved by a unit above the author or by the BOSS, not by the author.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "thought_id": { "type": "string", "minLength": 1 },
                    "resolution": { "type": "string", "minLength": 1 }
                },
                "required": ["thought_id", "resolution"]
            }),
        },
        ToolDescriptor {
            name: "report_status",
            description: "Report a brief status update (<= 200 chars) and runtime state hint.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "summary": { "type": "string", "minLength": 1, "maxLength": 200 },
                    "state_hint": {
                        "type": "string",
                        "enum": ["idle", "working", "waiting_peer", "blocked"]
                    }
                },
                "required": ["summary", "state_hint"]
            }),
        },
        ToolDescriptor {
            name: "create_directory_unit",
            description: "Create a child unit under `parent_node`, which must be your own node or a unit directly below you. `mode` is `unit` for an ordinary unit (it is a manager while it has child units and a leaf while it has none; that is never declared), or `contract`, `frozen` or `sandbox`.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "parent_node": { "type": "string", "minLength": 1 },
                    "name": { "type": "string", "minLength": 1 },
                    "mode": {
                        "type": "string",
                        "enum": ["unit", "contract", "frozen", "sandbox"]
                    },
                    "agent": { "type": "string" },
                    "mission": { "type": "string", "minLength": 1 },
                    "non_goals": { "type": "string", "minLength": 1 },
                    "allowed_deps": { "type": "array", "items": { "type": "string" } },
                    "expires_at": { "type": "string" }
                },
                "required": ["parent_node", "name", "mode", "mission", "non_goals"]
            }),
        },
        ToolDescriptor {
            name: "request_delete_directory",
            description: "Request deletion of a subdirectory you own or of a unit below you. Empty unmanaged directories delete immediately; non-empty or managed directories always require BOSS approval.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "target_rel_path": { "type": "string", "minLength": 1 },
                    "reason": { "type": "string", "minLength": 1 }
                },
                "required": ["target_rel_path", "reason"]
            }),
        },
        ToolDescriptor {
            name: "promote_leaf_to_manager",
            description: "Split a unit into several child units in one step: all are created or none. `target_node` must be your own node or a unit directly below you. Each child may declare `mode` (`unit` by default, or `contract`, `frozen`, `sandbox`).",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "target_node": { "type": "string", "minLength": 1 },
                    "child_specs": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "rel_subdir": { "type": "string", "minLength": 1 },
                                "display_name": { "type": "string", "minLength": 1 },
                                "agent": { "type": "string", "minLength": 1 },
                                "mission": { "type": "string", "minLength": 1 },
                                "allowed_deps": { "type": "array", "items": { "type": "string" } },
                                "mode": {
                                    "type": "string",
                                    "enum": ["unit", "contract", "frozen", "sandbox"]
                                },
                                "expires_at": { "type": "string" }
                            },
                            "required": ["rel_subdir", "display_name", "agent", "mission"]
                        }
                    }
                },
                "required": ["target_node", "child_specs"]
            }),
        },
        ToolDescriptor {
            name: "open_work_order",
            description: "Open a structured work order to a child or peer directory unit (optionally linked via group_id).",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "to_node": { "type": "string", "minLength": 1 },
                    "title": { "type": "string", "minLength": 1 },
                    "intent": { "type": "string", "minLength": 1 },
                    "acceptance_criteria": {
                        "type": "array",
                        "items": { "type": "string", "minLength": 1 },
                        "minItems": 1
                    },
                    "group_id": { "type": "string" }
                },
                "required": ["to_node", "title", "intent", "acceptance_criteria"]
            }),
        },
        ToolDescriptor {
            name: "respond_work_order",
            description: "Accept, counter, or formally reject a work order (reject requires non-empty violated_rule, alternative, and tradeoff).",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "order_id": { "type": "string", "minLength": 1 },
                    "action": { "type": "string", "enum": ["accept", "counter", "reject"] },
                    "reason": { "type": "string", "minLength": 1 },
                    "violated_rule": { "type": "string" },
                    "alternative": { "type": "string" },
                    "tradeoff": { "type": "string" }
                },
                "required": ["order_id", "action", "reason"]
            }),
        },
        ToolDescriptor {
            name: "list_inbox",
            description: "List assigned work orders, BOSS events, and conflict rulings for this directory unit.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "filter": {
                        "type": "string",
                        "enum": ["all", "orders", "boss_events", "conflict_rulings"]
                    }
                },
                "required": []
            }),
        },
        ToolDescriptor {
            name: "complete_work_order",
            description: "Submit a completed work order for Scope Gate + Sandbox isolation verification.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "order_id": { "type": "string", "minLength": 1 },
                    "summary": { "type": "string", "minLength": 1 },
                    "verification_notes": { "type": "string", "minLength": 1 }
                },
                "required": ["order_id", "summary", "verification_notes"]
            }),
        },
        ToolDescriptor {
            name: "request_waiver",
            description: "Request a time-bounded rule waiver requiring explicit BOSS approval.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "rule": { "type": "string", "minLength": 1 },
                    "reason": { "type": "string", "minLength": 1 },
                    "expires_at": { "type": "string", "minLength": 1 },
                    "scope_files": {
                        "type": "array",
                        "items": { "type": "string", "minLength": 1 },
                        "minItems": 1
                    }
                },
                "required": ["rule", "reason", "expires_at", "scope_files"]
            }),
        },
        ToolDescriptor {
            name: "get_tree_topology",
            description: "Inspect the current branch directory organization tree, five-mode boundaries, and active alerts.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "scope": { "type": "string", "enum": ["self", "subtree", "full"] }
                },
                "required": ["scope"]
            }),
        },
        ToolDescriptor {
            name: "run_build_test",
            description: "Submit a build/test run through mellosd's serialized singleflight runner with resolve_owner error attribution.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["build", "test", "build_and_test"] },
                    "wait": { "type": "boolean", "default": true }
                },
                "required": ["kind"]
            }),
        },
    ]
}
