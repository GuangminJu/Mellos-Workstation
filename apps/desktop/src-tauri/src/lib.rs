mod daemon_config;
mod daemon_launcher;
mod ptt_bridge;
mod tray;
mod window_launch;

use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::daemon_config::DaemonConnectionPayload;
use crate::daemon_launcher::{DaemonLaunchReport, DEFAULT_DAEMON_LAUNCH_TIMEOUT};
use crate::ptt_bridge::{register_ptt_shortcut, ShortcutBindOutcome};
use crate::window_launch::{
    build_popup_label, build_popup_relative_url, parse_launch_args, FocusTargetEvent, LaunchIntent,
    NonEmptyId,
};

const FOCUS_EVENT_NAME: &str = "mellos://focus-target";

/// The target the app was started for. The focus event cannot carry it: at startup the main
/// window has no listener yet, so the window asks for it once it is ready.
struct InitialFocusTarget(std::sync::Mutex<Option<FocusTargetEvent>>);

#[tauri::command]
fn take_initial_focus_target(
    initial: tauri::State<'_, InitialFocusTarget>,
) -> Option<FocusTargetEvent> {
    initial
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
}

#[tauri::command]
async fn ensure_daemon_running() -> Result<DaemonLaunchReport, String> {
    tauri::async_runtime::spawn_blocking(|| {
        daemon_launcher::ensure_daemon_running(DEFAULT_DAEMON_LAUNCH_TIMEOUT)
    })
    .await
    .map_err(|err| err.to_string())
}

#[tauri::command]
async fn read_daemon_connection() -> Result<DaemonConnectionPayload, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let _ = daemon_launcher::ensure_daemon_running(DEFAULT_DAEMON_LAUNCH_TIMEOUT);
        daemon_config::read_daemon_connection()
    })
    .await
    .map_err(|err| err.to_string())
}

#[tauri::command]
fn open_popup_window(
    app: AppHandle,
    workspace: String,
    node: String,
    clicked_path: Option<String>,
) -> Result<(), String> {
    let ws = NonEmptyId::parse(&workspace).ok_or_else(|| "invalid workspace id".to_owned())?;
    let nd = NonEmptyId::parse(&node).ok_or_else(|| "invalid node id".to_owned())?;
    let clicked = clicked_path.and_then(|value| NonEmptyId::parse(&value));
    ensure_popup_window(&app, &ws, &nd, clicked.as_ref())
}

#[tauri::command]
fn set_window_always_on_top(window: tauri::WebviewWindow, enabled: bool) -> Result<(), String> {
    window
        .set_always_on_top(enabled)
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn focus_main_window(
    app: AppHandle,
    workspace: Option<String>,
    node: Option<String>,
    clicked_path: Option<String>,
) -> Result<(), String> {
    let ws = workspace.and_then(|value| NonEmptyId::parse(&value));
    let nd = node.and_then(|value| NonEmptyId::parse(&value));
    let clicked = clicked_path.and_then(|value| NonEmptyId::parse(&value));
    activate_main_window(&app, ws, nd, clicked)
}

#[tauri::command]
fn bind_ptt_shortcut(app: AppHandle, shortcut: String) -> ShortcutBindOutcome {
    register_ptt_shortcut(&app, &shortcut)
}

fn ensure_popup_window(
    app: &AppHandle,
    workspace: &NonEmptyId,
    node: &NonEmptyId,
    clicked_path: Option<&NonEmptyId>,
) -> Result<(), String> {
    let label = build_popup_label(workspace, node);
    if let Some(existing) = app.get_webview_window(&label) {
        let _ = existing.unminimize();
        let _ = existing.show();
        let _ = existing.set_focus();
        return Ok(());
    }

    let url = build_popup_relative_url(workspace, node, clicked_path);
    let title = format!("Mellos · {}", node.as_str());
    WebviewWindowBuilder::new(app, label, WebviewUrl::App(url.into()))
        .title(title)
        .inner_size(880.0, 600.0)
        .min_inner_size(640.0, 420.0)
        .always_on_top(true)
        .resizable(true)
        .build()
        .map_err(|err| err.to_string())?;
    Ok(())
}

fn activate_main_window(
    app: &AppHandle,
    workspace: Option<NonEmptyId>,
    node: Option<NonEmptyId>,
    clicked_path: Option<NonEmptyId>,
) -> Result<(), String> {
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.unminimize();
        let _ = main.show();
        let _ = main.set_focus();
    }
    if workspace.is_some() || node.is_some() || clicked_path.is_some() {
        let _ = app.emit(
            FOCUS_EVENT_NAME,
            FocusTargetEvent {
                workspace: workspace.map(|id| id.as_str().to_owned()),
                node: node.map(|id| id.as_str().to_owned()),
                clicked_path: clicked_path.map(|id| id.as_str().to_owned()),
            },
        );
    }
    Ok(())
}

fn apply_launch_intent(app: &AppHandle, intent: LaunchIntent) {
    match intent {
        LaunchIntent::OpenPopup {
            workspace,
            node,
            clicked_path,
        } => {
            let _ = ensure_popup_window(app, &workspace, &node, clicked_path.as_ref());
        }
        LaunchIntent::FocusMain {
            workspace,
            node,
            clicked_path,
        } => {
            let _ = activate_main_window(app, workspace, node, clicked_path);
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            let intent = parse_launch_args(argv);
            apply_launch_intent(app, intent);
        }))
        .on_window_event(|window, event| {
            // Agents keep working in the daemon after the window is gone, so closing the main
            // window only hides it: the tray icon stays as the way back in and the way to quit.
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "main" {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .setup(|app| {
            tray::install(app)?;
            let handle = app.handle();
            let mut initial_focus = None;
            match parse_launch_args(std::env::args()) {
                LaunchIntent::OpenPopup {
                    workspace,
                    node,
                    clicked_path,
                } => {
                    let _ = ensure_popup_window(handle, &workspace, &node, clicked_path.as_ref());
                    if let Some(main) = handle.get_webview_window("main") {
                        let _ = main.hide();
                    }
                }
                LaunchIntent::FocusMain {
                    workspace,
                    node,
                    clicked_path,
                } => {
                    initial_focus = Some(FocusTargetEvent {
                        workspace: workspace.map(|id| id.as_str().to_owned()),
                        node: node.map(|id| id.as_str().to_owned()),
                        clicked_path: clicked_path.map(|id| id.as_str().to_owned()),
                    });
                }
            }
            app.manage(InitialFocusTarget(std::sync::Mutex::new(initial_focus)));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            ensure_daemon_running,
            read_daemon_connection,
            open_popup_window,
            set_window_always_on_top,
            focus_main_window,
            take_initial_focus_target,
            bind_ptt_shortcut
        ])
        .run(tauri::generate_context!())
        .expect("error while running Mellos Workstation desktop shell");
}
