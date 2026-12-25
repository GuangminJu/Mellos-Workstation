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
    [
        message_tools(),
        subordinate_terminal_tools(),
        own_unit_tools(),
    ]
    .concat()
}

fn message_tools() -> Vec<ToolDescriptor> {
    vec![
        ToolDescriptor {
            name: "inbox",
            command: "mellos inbox",
            description: "Print the messages that wait for you and take them out of your inbox. Run it when a `[MELLOS]` line in your terminal says messages are waiting.",
            input_schema: json!({ "type": "object", "properties": {} }),
        },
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
    ]
}

fn subordinate_terminal_tools() -> Vec<ToolDescriptor> {
    vec![
        ToolDescriptor {
            name: "read_screen",
            command: "mellos read-screen --to <unit>",
            description: "Show the text on the terminal screen of one of your direct subordinates, and whether it still waits to be started.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "to": { "type": "string", "minLength": 1 }
                },
                "required": ["to"]
            }),
        },
        ToolDescriptor {
            name: "press_keys",
            command: "mellos press-keys --to <unit> --keys <key>...",
            description: "Press keys in the terminal of one of your direct subordinates, to answer a screen that waits for a choice or give its program a command. Each item is enter, esc, tab, space, up, down, left, right, or text to type (letters, digits, punctuation marks and spaces).",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "to": { "type": "string", "minLength": 1 },
                    "keys": { "type": "array", "items": { "type": "string", "minLength": 1 }, "minItems": 1 }
                },
                "required": ["to", "keys"]
            }),
        },
        ToolDescriptor {
            name: "confirm_started",
            command: "mellos confirm-started --to <unit>",
            description: "Say that a direct subordinate is past its start-up screens and shows its agent's input line, so that it is told to collect what waits for it.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "to": { "type": "string", "minLength": 1 }
                },
                "required": ["to"]
            }),
        },
    ]
}

fn own_unit_tools() -> Vec<ToolDescriptor> {
    vec![
        ToolDescriptor {
            name: "report_status",
            command: "mellos report-status --summary <text>",
            description: "Record what you are doing now, whenever it changes. The BOSS reads it on your unit.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "summary": { "type": "string", "minLength": 1, "maxLength": 200 }
                },
                "required": ["summary"]
            }),
        },
        ToolDescriptor {
            name: "create_unit",
            command: "mellos create-unit --rel-dir <dir> --display-name <name> --agent <agent> [--model <model>] --mission <text>",
            description: "Make a directory inside your own unit a new unit that reports to you; the directory is created when it does not exist. rel_dir is relative to the repository root.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "rel_dir": { "type": "string", "minLength": 1 },
                    "display_name": { "type": "string", "minLength": 1 },
                    "agent": { "type": "string", "minLength": 1 },
                    "model": { "type": ["string", "null"] },
                    "mission": { "type": "string" }
                },
                "required": ["rel_dir", "display_name", "agent", "mission"]
            }),
        },
        ToolDescriptor {
            name: "set_agent",
            command: "mellos set-agent --to <unit> --agent <agent>",
            description: "Change which agent runs one of your direct subordinates. One that is running is restarted with the new agent in a new conversation.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "to": { "type": "string", "minLength": 1 },
                    "agent": { "type": "string", "minLength": 1 }
                },
                "required": ["to", "agent"]
            }),
        },
        ToolDescriptor {
            name: "set_model",
            command: "mellos set-model --to <unit> (--model <model> | --clear)",
            description: "Change which model runs one of your direct subordinates (or clear it to use the agent CLI's default). One that is running is restarted in the same conversation without touching any other unit's global settings.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "to": { "type": "string", "minLength": 1 },
                    "model": { "type": ["string", "null"] }
                },
                "required": ["to"]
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
