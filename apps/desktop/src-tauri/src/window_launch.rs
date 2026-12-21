use serde::Serialize;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NonEmptyId(String);

impl NonEmptyId {
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        if trimmed.contains('\0') || trimmed.contains('\r') || trimmed.contains('\n') {
            return None;
        }
        Some(Self(trimmed.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LaunchIntent {
    /// Show a project's own window, or every open project when none is named.
    OpenProject {
        workspace: Option<NonEmptyId>,
        node: Option<NonEmptyId>,
        clicked_path: Option<NonEmptyId>,
    },
    OpenPopup {
        workspace: NonEmptyId,
        node: NonEmptyId,
        clicked_path: Option<NonEmptyId>,
    },
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FocusTargetEvent {
    pub workspace: Option<String>,
    pub node: Option<String>,
    pub clicked_path: Option<String>,
}

pub fn parse_launch_args<I, S>(args: I) -> LaunchIntent
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut is_popup = false;
    let mut workspace: Option<NonEmptyId> = None;
    let mut node: Option<NonEmptyId> = None;
    let mut clicked_path: Option<NonEmptyId> = None;

    let mut iter = args.into_iter().skip(1);
    while let Some(arg) = iter.next() {
        let value = arg.as_ref();
        match value {
            "--popup" => is_popup = true,
            "--workspace" => {
                if let Some(next) = iter.next() {
                    workspace = NonEmptyId::parse(next.as_ref());
                }
            }
            "--node" => {
                if let Some(next) = iter.next() {
                    node = NonEmptyId::parse(next.as_ref());
                }
            }
            "--clicked-path" => {
                if let Some(next) = iter.next() {
                    clicked_path = NonEmptyId::parse(next.as_ref());
                }
            }
            _ => {
                if let Some(rest) = value.strip_prefix("--workspace=") {
                    workspace = NonEmptyId::parse(rest);
                } else if let Some(rest) = value.strip_prefix("--node=") {
                    node = NonEmptyId::parse(rest);
                } else if let Some(rest) = value.strip_prefix("--clicked-path=") {
                    clicked_path = NonEmptyId::parse(rest);
                }
            }
        }
    }

    if is_popup {
        if let (Some(ws), Some(nd)) = (workspace.clone(), node.clone()) {
            return LaunchIntent::OpenPopup {
                workspace: ws,
                node: nd,
                clicked_path,
            };
        }
    }

    LaunchIntent::OpenProject {
        workspace,
        node,
        clicked_path,
    }
}

const PROJECT_LABEL_PREFIX: &str = "project-";

pub fn build_project_label(workspace: &NonEmptyId) -> String {
    format!("{PROJECT_LABEL_PREFIX}{}", hex_encode(workspace.as_str()))
}

pub fn is_project_label(label: &str) -> bool {
    label.starts_with(PROJECT_LABEL_PREFIX)
}

pub fn build_project_relative_url(
    workspace: &NonEmptyId,
    node: Option<&NonEmptyId>,
    clicked_path: Option<&NonEmptyId>,
) -> String {
    let mut url = format!(
        "index.html?workspace={}",
        percent_encode_query(workspace.as_str())
    );
    if let Some(node) = node {
        url.push_str(&format!("&node={}", percent_encode_query(node.as_str())));
    }
    if let Some(path) = clicked_path {
        url.push_str(&format!(
            "&clicked_path={}",
            percent_encode_query(path.as_str())
        ));
    }
    url
}

/// Hex keeps the label injective within Tauri's label alphabet; `-` never occurs inside a hex run.
pub fn build_popup_label(workspace: &NonEmptyId, node: &NonEmptyId) -> String {
    format!(
        "popup-{}-{}",
        hex_encode(workspace.as_str()),
        hex_encode(node.as_str())
    )
}

fn hex_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for byte in input.bytes() {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

pub fn build_popup_relative_url(
    workspace: &NonEmptyId,
    node: &NonEmptyId,
    clicked_path: Option<&NonEmptyId>,
) -> String {
    let base = format!(
        "index.html?mode=popup&workspace={}&node={}",
        percent_encode_query(workspace.as_str()),
        percent_encode_query(node.as_str()),
    );
    match clicked_path {
        Some(path) => format!(
            "{base}&clicked_path={}",
            percent_encode_query(path.as_str())
        ),
        None => base,
    }
}

fn percent_encode_query(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_popup_launch_args_with_clicked_path() {
        let intent = parse_launch_args([
            "mellos-desktop.exe",
            "--popup",
            "--workspace",
            "ws_agame",
            "--node",
            "source/game-core",
            "--clicked-path",
            "Source/GameCore/Combat",
        ]);
        assert_eq!(
            intent,
            LaunchIntent::OpenPopup {
                workspace: NonEmptyId::parse("ws_agame").unwrap(),
                node: NonEmptyId::parse("source/game-core").unwrap(),
                clicked_path: Some(NonEmptyId::parse("Source/GameCore/Combat").unwrap()),
            }
        );
    }

    #[test]
    fn popup_url_encodes_slashes_and_clicked_path() {
        let ws = NonEmptyId::parse("ws_agame").unwrap();
        let node = NonEmptyId::parse("source/game-core").unwrap();
        let clicked = NonEmptyId::parse("Source/GameCore/Combat").unwrap();
        assert_eq!(
            build_popup_relative_url(&ws, &node, Some(&clicked)),
            "index.html?mode=popup&workspace=ws_agame&node=source%2Fgame-core&clicked_path=Source%2FGameCore%2FCombat"
        );
        assert_eq!(
            build_popup_label(&ws, &node),
            "popup-77735f6167616d65-736f757263652f67616d652d636f7265"
        );
    }

    #[test]
    fn popup_labels_differ_for_ids_that_sanitising_would_merge() {
        let ws = NonEmptyId::parse("ws").unwrap();
        let slash = NonEmptyId::parse("a/b").unwrap();
        let underscore = NonEmptyId::parse("a_b").unwrap();
        let cjk_one = NonEmptyId::parse("战斗").unwrap();
        let cjk_two = NonEmptyId::parse("系统").unwrap();
        assert_ne!(
            build_popup_label(&ws, &slash),
            build_popup_label(&ws, &underscore)
        );
        assert_ne!(
            build_popup_label(&ws, &cjk_one),
            build_popup_label(&ws, &cjk_two)
        );
    }
}
