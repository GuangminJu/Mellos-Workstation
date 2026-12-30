mod daemon_config;
mod daemon_launcher;
mod daemon_stop;
mod open_windows;
mod process_wait;
#[cfg(windows)]
mod taskbar_identity;
mod tray;
mod web_page;
mod window_launch;

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::Serialize;
use tauri::utils::config::Color;
use tauri::{
    AppHandle, Emitter, Manager, Theme, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    WindowEvent,
};

use crate::daemon_config::DaemonConnectionPayload;
use crate::daemon_launcher::DEFAULT_DAEMON_LAUNCH_TIMEOUT;
use crate::open_windows::OpenWindowStore;
use crate::tray::TrayLanguage;
use crate::web_page::WebAddress;
use crate::window_launch::{
    build_popup_label, build_popup_relative_url, build_project_label, build_project_relative_url,
    is_project_label, parse_launch_args, parse_project_label, FocusTargetEvent, LaunchIntent,
    NonEmptyId,
};

const FOCUS_EVENT_NAME: &str = "mellos://focus-target";
const LANGUAGE_CHANGED_EVENT_NAME: &str = "mellos://language-changed";

/// The window that finds the open projects and opens a window for each; it stays, empty, only
/// when there is none.
const LAUNCHER_LABEL: &str = "main";

/// If the hidden launcher has neither opened a project nor shown itself by then, bring it forward
/// so a stalled frontend boot is never invisible.
const LAUNCHER_REVEAL_FALLBACK: Duration = Duration::from_secs(6);

struct LauncherRestoreMode {
    restore_only: AtomicBool,
}

impl LauncherRestoreMode {
    fn new() -> Self {
        Self {
            restore_only: AtomicBool::new(false),
        }
    }

    fn set(&self, restore_only: bool) {
        self.restore_only.store(restore_only, Ordering::SeqCst);
    }

    fn is_restore_only(&self) -> bool {
        self.restore_only.load(Ordering::SeqCst)
    }

    fn take(&self) -> bool {
        self.restore_only.swap(false, Ordering::SeqCst)
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LanguageChangedEvent {
    language: String,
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
fn sync_ui_language(app: AppHandle, language: String) -> Result<(), String> {
    let parsed = TrayLanguage::parse(&language)
        .ok_or_else(|| format!("unsupported language: {language}"))?;
    tray::set_language(&app, parsed);
    Ok(())
}

#[tauri::command]
fn change_ui_language(
    app: AppHandle,
    caller: WebviewWindow,
    language: String,
) -> Result<(), String> {
    let parsed = TrayLanguage::parse(&language)
        .ok_or_else(|| format!("unsupported language: {language}"))?;
    tray::set_language(&app, parsed);
    let caller_label = caller.label();
    let payload = LanguageChangedEvent { language };
    for (label, _) in app.webview_windows() {
        if label != caller_label {
            let _ = app.emit_to(label.as_str(), LANGUAGE_CHANGED_EVENT_NAME, payload.clone());
        }
    }
    Ok(())
}

#[tauri::command]
async fn open_popup_window(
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

/// Not async, so it runs on the main thread, where COM is set up as the shell needs it.
#[tauri::command]
fn open_web_page(address: String) -> Result<(), String> {
    web_page::open(&WebAddress::parse(&address)?)
}

fn ensure_popup_window(
    app: &AppHandle,
    workspace: &NonEmptyId,
    node: &NonEmptyId,
    clicked_path: Option<&NonEmptyId>,
) -> Result<(), String> {
    let label = build_popup_label(workspace, node);
    if let Some(existing) = app.get_webview_window(&label) {
        bring_forward(&existing);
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
        .decorations(false)
        .theme(Some(Theme::Dark))
        .background_color(Color(0x0c, 0x0e, 0x12, 0xff))
        .build()
        .map_err(|err| err.to_string())?;
    Ok(())
}

#[tauri::command]
async fn open_project_window(
    app: AppHandle,
    workspace: String,
    node: Option<String>,
    clicked_path: Option<String>,
) -> Result<(), String> {
    let ws = NonEmptyId::parse(&workspace).ok_or_else(|| "invalid workspace id".to_owned())?;
    let nd = node.and_then(|value| NonEmptyId::parse(&value));
    let clicked = clicked_path.and_then(|value| NonEmptyId::parse(&value));
    ensure_project_window(&app, &ws, nd.as_ref(), clicked.as_ref())
}

/// Called by the launcher window when `mellosd` cannot be reached so the user sees the
/// connection error instead of an invisible window; never modifies the saved open-windows set.
#[tauri::command]
fn reveal_launcher(app: AppHandle, launcher: WebviewWindow) {
    if let Some(mode) = app.try_state::<LauncherRestoreMode>() {
        mode.set(false);
    }
    bring_forward(&launcher);
}

/// Called by the launcher window with the projects the daemon knows about. Only the project
/// windows that were open before restart are reopened; closed projects stay closed.
#[tauri::command]
async fn open_project_windows(
    app: AppHandle,
    launcher: WebviewWindow,
    workspaces: Vec<String>,
    active_workspaces: Option<Vec<String>>,
) -> Result<(), String> {
    let restore_only = app
        .try_state::<LauncherRestoreMode>()
        .is_some_and(|mode| mode.take());
    let available: Vec<NonEmptyId> = workspaces
        .iter()
        .filter_map(|workspace| NonEmptyId::parse(workspace))
        .collect();
    if available.is_empty() {
        if restore_only {
            let _ = launcher.destroy();
        } else {
            bring_forward(&launcher);
        }
        return Ok(());
    }

    let active_fallback: Vec<NonEmptyId> = active_workspaces
        .unwrap_or_default()
        .iter()
        .filter_map(|workspace| NonEmptyId::parse(workspace))
        .collect();

    let plan = app
        .state::<OpenWindowStore>()
        .plan_restore(&available, &active_fallback);
    if plan.to_open.is_empty() {
        if restore_only && plan.had_saved_state {
            // The user had explicitly closed every window before the update: stay quietly in tray.
            let _ = launcher.destroy();
        } else {
            bring_forward(&launcher);
        }
        return Ok(());
    }

    let failures: Vec<String> = plan
        .to_open
        .iter()
        .filter_map(|workspace| open_one_project_window(&app, workspace, None, None).err())
        .collect();
    if failures.is_empty() {
        let _ = launcher.destroy();
        Ok(())
    } else {
        bring_forward(&launcher);
        Err(failures.join("; "))
    }
}

fn bring_forward(window: &WebviewWindow) {
    let _ = window.unminimize();
    let _ = window.show();
    let _ = window.set_focus();
}

fn main_window_builder<'a>(
    app: &'a AppHandle,
    label: &str,
    url: String,
) -> WebviewWindowBuilder<'a, tauri::Wry, AppHandle> {
    WebviewWindowBuilder::new(app, label, WebviewUrl::App(url.into()))
        .title("Mellos Workstation")
        .inner_size(1480.0, 920.0)
        .min_inner_size(1024.0, 640.0)
        .resizable(true)
        .decorations(false)
        .theme(Some(Theme::Dark))
        .background_color(Color(0x0c, 0x0e, 0x12, 0xff))
        .visible(false)
}

/// Shows the window of `workspace`, making it when the project has none yet. A project has
/// one window, with a taskbar button of its own.
fn open_one_project_window(
    app: &AppHandle,
    workspace: &NonEmptyId,
    node: Option<&NonEmptyId>,
    clicked_path: Option<&NonEmptyId>,
) -> Result<(), String> {
    let label = build_project_label(workspace);
    if let Some(existing) = app.get_webview_window(&label) {
        bring_forward(&existing);
        if node.is_some() || clicked_path.is_some() {
            let _ = app.emit_to(
                label.as_str(),
                FOCUS_EVENT_NAME,
                FocusTargetEvent {
                    workspace: Some(workspace.as_str().to_owned()),
                    node: node.map(|id| id.as_str().to_owned()),
                    clicked_path: clicked_path.map(|id| id.as_str().to_owned()),
                },
            );
        }
        return Ok(());
    }

    let url = build_project_relative_url(workspace, node, clicked_path);
    let window = main_window_builder(app, &label, url)
        .build()
        .map_err(|err| err.to_string())?;
    if let Err(reason) = own_taskbar_button(&window, workspace) {
        tray::show_taskbar_problem(app, workspace.as_str(), &reason);
    }
    app.state::<OpenWindowStore>().record_opened(workspace);
    bring_forward(&window);
    Ok(())
}

fn ensure_project_window(
    app: &AppHandle,
    workspace: &NonEmptyId,
    node: Option<&NonEmptyId>,
    clicked_path: Option<&NonEmptyId>,
) -> Result<(), String> {
    open_one_project_window(app, workspace, node, clicked_path)?;
    if let Some(launcher) = app.get_webview_window(LAUNCHER_LABEL) {
        let _ = launcher.destroy();
    }
    Ok(())
}

#[cfg(windows)]
fn own_taskbar_button(window: &WebviewWindow, workspace: &NonEmptyId) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|err| err.to_string())?;
    taskbar_identity::set(
        window,
        &taskbar_identity::TaskbarIdentity {
            id: &format!("dev.mellos.workstation.{}", workspace.as_str()),
            display_name: "Mellos Workstation",
            relaunch_command: &format!(
                "\"{}\" --workspace \"{}\"",
                exe.display(),
                workspace.as_str()
            ),
            icon_resource: &format!("{},0", exe.display()),
        },
    )
}

#[cfg(not(windows))]
fn own_taskbar_button(_window: &WebviewWindow, _workspace: &NonEmptyId) -> Result<(), String> {
    Ok(())
}

/// Brings every open project window forward; when none is open, starts the hidden launcher to
/// restore only the previously-open project windows (or show the workspace picker if none).
fn show_open_projects(app: &AppHandle, restore_only: bool) -> Result<(), String> {
    let projects: Vec<WebviewWindow> = app
        .webview_windows()
        .into_iter()
        .filter(|(label, _)| is_project_label(label))
        .map(|(_, window)| window)
        .collect();
    if !projects.is_empty() {
        projects.iter().for_each(bring_forward);
        return Ok(());
    }
    app.state::<LauncherRestoreMode>().set(restore_only);
    if let Some(launcher) = app.get_webview_window(LAUNCHER_LABEL) {
        if !restore_only {
            bring_forward(&launcher);
        }
        return Ok(());
    }
    main_window_builder(app, LAUNCHER_LABEL, "index.html".to_owned())
        .build()
        .map_err(|err| err.to_string())?;
    if !restore_only {
        schedule_launcher_reveal_fallback(app.clone());
    }
    Ok(())
}

fn schedule_launcher_reveal_fallback(app: AppHandle) {
    std::thread::spawn(move || {
        std::thread::sleep(LAUNCHER_REVEAL_FALLBACK);
        if app
            .try_state::<LauncherRestoreMode>()
            .is_some_and(|mode| mode.is_restore_only())
        {
            return;
        }
        if let Some(launcher) = app.get_webview_window(LAUNCHER_LABEL) {
            if !launcher.is_visible().unwrap_or(true) {
                bring_forward(&launcher);
            }
        }
    });
}

/// Opens windows for something that happened in a handler of the app's own message loop.
/// A window made right there deadlocks on Windows: making it waits for that same loop. From
/// another thread the request is queued to the loop instead.
fn open_from_handler(
    app: &AppHandle,
    open: impl FnOnce(&AppHandle) -> Result<(), String> + Send + 'static,
) {
    let app = app.clone();
    std::thread::spawn(move || {
        let opened = open(&app);
        tray::show_problem(&app, opened);
    });
}

/// From the tray: the windows of the open projects.
pub(crate) fn show_open_projects_from_handler(app: &AppHandle) {
    open_from_handler(app, |app| show_open_projects(app, false));
}

fn apply_launch_intent(app: &AppHandle, intent: LaunchIntent) -> Result<(), String> {
    match intent {
        LaunchIntent::OpenPopup {
            workspace,
            node,
            clicked_path,
        } => ensure_popup_window(app, &workspace, &node, clicked_path.as_ref()),
        LaunchIntent::OpenProject {
            workspace: Some(workspace),
            node,
            clicked_path,
            ..
        } => ensure_project_window(app, &workspace, node.as_ref(), clicked_path.as_ref()),
        LaunchIntent::OpenProject {
            workspace: None,
            restore_only,
            ..
        } => show_open_projects(app, restore_only),
    }
}

#[cfg(windows)]
fn sync_webview_window_position(window: &tauri::Window) {
    if let Some(webview_window) = window.app_handle().get_webview_window(window.label()) {
        let target = webview_window.clone();
        // Run after the current Win32 focus/size message settles so WebView2's TSF IME
        // coordinator refreshes its screen-space origin without re-entering WM_SETFOCUS.
        let _ = webview_window.run_on_main_thread(move || {
            let _ = target.with_webview(|webview| unsafe {
                let _ = webview.controller().NotifyParentWindowPositionChanged();
            });
        });
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    if let Some(previous_pid) = window_launch::parse_wait_pid_arg(std::env::args()) {
        let _ = process_wait::wait_for_pid_exit(previous_pid, Duration::from_secs(15));
    }
    tauri::Builder::default()
        .manage(OpenWindowStore::load_default())
        .manage(LauncherRestoreMode::new())
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            open_from_handler(app, move |app| {
                apply_launch_intent(app, parse_launch_args(argv))
            });
        }))
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { .. } = event {
                if !tray::is_shutting_down() {
                    if let Some(workspace_id) = parse_project_label(window.label()) {
                        window
                            .app_handle()
                            .state::<OpenWindowStore>()
                            .record_closed(&workspace_id);
                    }
                }
            }
            #[cfg(windows)]
            if matches!(
                event,
                WindowEvent::Focused(true)
                    | WindowEvent::Resized(_)
                    | WindowEvent::ScaleFactorChanged { .. }
            ) {
                sync_webview_window_position(window);
            }
        })
        .setup(|app| {
            tray::install(app)?;
            let opened = apply_launch_intent(app.handle(), parse_launch_args(std::env::args()));
            tray::show_problem(app.handle(), opened);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            read_daemon_connection,
            sync_ui_language,
            change_ui_language,
            open_popup_window,
            set_window_always_on_top,
            open_web_page,
            open_project_window,
            open_project_windows,
            reveal_launcher
        ])
        .build(tauri::generate_context!())
        .expect("error while building Mellos Workstation desktop shell")
        .run(|_app, event| {
            // Agents keep working in the daemon with every window closed, and the tray icon
            // is the way back in: the last window closing is not a reason to leave. Quitting
            // from the tray asks with an exit code and goes through.
            if let tauri::RunEvent::ExitRequested {
                code: None, api, ..
            } = event
            {
                api.prevent_exit();
            }
        });
}
