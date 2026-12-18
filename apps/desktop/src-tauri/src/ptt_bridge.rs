use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

pub const DEFAULT_PTT_SHORTCUT: &str = "Alt+Space";
const PTT_EVENT_NAME: &str = "mellos://ptt-state";

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PttStateEvent {
    pub pressed: bool,
    pub shortcut: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutBindOutcome {
    pub bound: bool,
    pub shortcut: String,
    pub reason: Option<String>,
}

pub fn register_ptt_shortcut(app: &AppHandle, shortcut: &str) -> ShortcutBindOutcome {
    let trimmed = shortcut.trim();
    if trimmed.is_empty() {
        return ShortcutBindOutcome {
            bound: false,
            shortcut: String::new(),
            reason: Some("empty_shortcut".to_owned()),
        };
    }

    let _ = app.global_shortcut().unregister_all();
    let label = trimmed.to_owned();
    let label_for_event = label.clone();

    match app
        .global_shortcut()
        .on_shortcut(trimmed, move |handle, _shortcut, event| {
            let pressed = match event.state() {
                ShortcutState::Pressed => true,
                ShortcutState::Released => false,
            };
            let _ = handle.emit(
                PTT_EVENT_NAME,
                PttStateEvent {
                    pressed,
                    shortcut: label_for_event.clone(),
                },
            );
        }) {
        Ok(()) => ShortcutBindOutcome {
            bound: true,
            shortcut: label,
            reason: None,
        },
        Err(err) => ShortcutBindOutcome {
            bound: false,
            shortcut: label,
            reason: Some(err.to_string()),
        },
    }
}
