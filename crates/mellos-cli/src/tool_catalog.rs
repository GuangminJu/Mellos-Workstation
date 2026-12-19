use serde::Serialize;
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolDescriptor {
    pub name: &'static str,
    /// How an agent runs the tool from its shell.
    pub command: &'static str,
    pub description: &'static str,
    pub input_schema: Value,
}

/// The tools an agent has, each with the JSON schema of what the daemon takes for it.
pub fn all_tools() -> Vec<ToolDescriptor> {
    vec![
        ToolDescriptor {
            name: "tell_superior",
            command: "mellos tell-superior --body <text>",
            description: "Send a question or a result to your superior. The root unit has no superior and asks the BOSS in its terminal instead.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "body": { "type": "string", "minLength": 1 }
                },
                "required": ["body"]
            }),
        },
        ToolDescriptor {
            name: "tell_subordinate",
            command: "mellos tell-subordinate --to <unit> --body <text>",
            description: "Send a plan or an assignment to one of your direct subordinates.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "to": { "type": "string", "minLength": 1 },
                    "body": { "type": "string", "minLength": 1 }
                },
                "required": ["to", "body"]
            }),
        },
        ToolDescriptor {
            name: "tell_peer",
            command: "mellos tell-peer --to <unit> --body <text>",
            description: "Tell a unit under the same superior something it should know now.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "to": { "type": "string", "minLength": 1 },
                    "body": { "type": "string", "minLength": 1 }
                },
                "required": ["to", "body"]
            }),
        },
        ToolDescriptor {
            name: "report_status",
            command: "mellos report-status --summary <text> --state working|waiting",
            description: "Record what you are doing now, whenever it changes. The BOSS reads it on your unit.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "summary": { "type": "string", "minLength": 1, "maxLength": 200 },
                    "state": { "type": "string", "enum": ["working", "waiting"] }
                },
                "required": ["summary", "state"]
            }),
        },
        ToolDescriptor {
            name: "create_unit",
            command: "mellos create-unit --rel-dir <dir> --display-name <name> --agent <agent> --mission <text>",
            description: "Make a directory inside your own unit a new unit that reports to you; the directory is created when it does not exist. rel_dir is relative to the repository root.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "rel_dir": { "type": "string", "minLength": 1 },
                    "display_name": { "type": "string", "minLength": 1 },
                    "agent": { "type": "string", "minLength": 1 },
                    "mission": { "type": "string" }
                },
                "required": ["rel_dir", "display_name", "agent", "mission"]
            }),
        },
        ToolDescriptor {
            name: "get_tree",
            command: "mellos get-tree",
            description: "Show every unit with its superior, its subordinates, its directory and what it last reported.",
            input_schema: json!({ "type": "object", "properties": {} }),
        },
    ]
}
