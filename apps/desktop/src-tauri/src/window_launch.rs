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
    FocusMain {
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

    LaunchIntent::FocusMain {
        workspace,
        node,
        clicked_path,
    }
}

pub fn build_popup_label(workspace: &NonEmptyId, node: &NonEmptyId) -> String {
    let raw = format!("popup-{}-{}", workspace.as_str(), node.as_str());
    let mut sanitized = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            sanitized.push(ch);
        } else {
            sanitized.push('_');
        }
    }
    sanitized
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
        Some(path) => format!("{base}&clicked_path={}", percent_encode_query(path.as_str())),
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
        assert_eq!(build_popup_label(&ws, &node), "popup-ws_agame-source_game-core");
    }
}
