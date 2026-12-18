use serde::Serialize;

use crate::registry_menu::ExecutablePath;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IdeKind {
    VsCode,
    JetBrainsRider,
    VisualStudio,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SnippetFormat {
    Json,
    Xml,
    Markdown,
}

/// Ready-to-copy IDE external-tool configuration targeting `mellos open "<dir>" --popup`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IdeSnippet {
    pub ide: IdeKind,
    pub title: String,
    pub target_file_hint: String,
    pub format: SnippetFormat,
    pub content: String,
}

/// Generates a VS Code `.vscode/tasks.json` snippet opening the active file's directory in `--popup`.
pub fn generate_vscode_snippet(executable: &ExecutablePath) -> IdeSnippet {
    let payload = serde_json::json!({
        "version": "2.0.0",
        "tasks": [
            {
                "label": "Mellos: Open Current Folder (Popup)",
                "type": "process",
                "command": executable.as_str(),
                "args": ["open", "${fileDirname}", "--popup"],
                "problemMatcher": [],
                "presentation": {
                    "reveal": "never",
                    "panel": "shared",
                    "close": true
                }
            },
            {
                "label": "Mellos: Open Workspace Root (Popup)",
                "type": "process",
                "command": executable.as_str(),
                "args": ["open", "${workspaceFolder}", "--popup"],
                "problemMatcher": [],
                "presentation": {
                    "reveal": "never",
                    "panel": "shared",
                    "close": true
                }
            }
        ]
    });

    let content =
        serde_json::to_string_pretty(&payload).expect("static JSON serialization never fails");

    IdeSnippet {
        ide: IdeKind::VsCode,
        title: "VS Code Tasks Configuration".to_owned(),
        target_file_hint: ".vscode/tasks.json (or User Tasks)".to_owned(),
        format: SnippetFormat::Json,
        content,
    }
}

/// Generates a JetBrains Rider External Tool XML definition calling `mellos open "$FileDir$" --popup`.
pub fn generate_rider_snippet(executable: &ExecutablePath) -> IdeSnippet {
    let escaped_exe = escape_xml_attr(executable.as_str());
    let content = format!(
        r#"<toolSet name="Mellos Workstation">
  <tool name="Open in Mellos Popup" description="Attach to the live Mellos directory agent" showInMainMenu="true" showInEditor="true" showInProject="true" showInSearchPopup="true" disabled="false" useConsole="false" showConsoleOnStdOut="false" showConsoleOnStdErr="false" synchronizeAfterRun="false">
    <exec>
      <option name="COMMAND" value="{escaped_exe}" />
      <option name="PARAMETERS" value="open &quot;$FileDir$&quot; --popup" />
      <option name="WORKING_DIRECTORY" value="$ProjectFileDir$" />
    </exec>
  </tool>
</toolSet>"#
    );

    IdeSnippet {
        ide: IdeKind::JetBrainsRider,
        title: "JetBrains Rider External Tool".to_owned(),
        target_file_hint: "Settings -> Tools -> External Tools (or tools/Mellos Workstation.xml)"
            .to_owned(),
        format: SnippetFormat::Xml,
        content,
    }
}

/// Generates a Visual Studio External Tool configuration calling `mellos open "$(ItemDir)" --popup`.
pub fn generate_visual_studio_snippet(executable: &ExecutablePath) -> IdeSnippet {
    let exe = executable.as_str();
    let content = format!(
        r#"### Visual Studio External Tool (`Tools -> External Tools... -> Add`)
- **Title**: `Open in Mellos &Popup`
- **Command**: `{exe}`
- **Arguments**: `open "$(ItemDir)" --popup`
- **Initial directory**: `$(SolutionDir)`
- **Use Output window**: Unchecked

Command line preview:
```text
"{exe}" open "$(ItemDir)" --popup
```"#
    );

    IdeSnippet {
        ide: IdeKind::VisualStudio,
        title: "Visual Studio External Tool".to_owned(),
        target_file_hint: "Tools -> External Tools...".to_owned(),
        format: SnippetFormat::Markdown,
        content,
    }
}

/// Generates external-tool snippets for all supported IDEs (VS Code, JetBrains Rider, Visual Studio).
pub fn generate_all_ide_snippets(executable: &ExecutablePath) -> Vec<IdeSnippet> {
    vec![
        generate_vscode_snippet(executable),
        generate_rider_snippet(executable),
        generate_visual_studio_snippet(executable),
    ]
}

fn escape_xml_attr(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}
