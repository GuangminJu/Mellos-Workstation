use std::path::PathBuf;
use std::process::{Command, Stdio};

use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{App, AppHandle};

const TRAY_ID: &str = "mellos";
const OPEN_ITEM: &str = "open";
const QUIT_ITEM: &str = "quit";

/// Adds the tray icon: the visible sign that agents are still running in the background, and
/// the place to bring the window back or stop everything.
pub fn install(app: &App) -> tauri::Result<()> {
    let open = MenuItem::with_id(
        app,
        OPEN_ITEM,
        "Open Mellos Workstation",
        true,
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(
        app,
        QUIT_ITEM,
        "Quit and stop all agents",
        true,
        None::<&str>,
    )?;
    let menu = Menu::with_items(app, &[&open, &quit])?;

    let mut tray = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("Mellos Workstation: agents keep running in the background")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            OPEN_ITEM => crate::show_open_projects_from_handler(app),
            QUIT_ITEM => quit_and_stop_agents(app.clone()),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                crate::show_open_projects_from_handler(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

/// Puts on the tray icon why something the person asked for did not happen; nothing else of
/// the app is sure to be on screen then.
pub fn show_problem(app: &AppHandle, outcome: Result<(), String>) {
    if let (Err(reason), Some(tray)) = (outcome, app.tray_by_id(TRAY_ID)) {
        let _ = tray.set_tooltip(Some(format!("Mellos Workstation: {reason}")));
    }
}

/// Stops the daemon, which ends every agent and releases the workspace directories, then
/// exits. If the daemon cannot be stopped the app stays, with the reason on the tray icon,
/// so that quitting never leaves agents running unseen.
fn quit_and_stop_agents(app: AppHandle) {
    std::thread::spawn(move || match stop_daemon() {
        Ok(()) => app.exit(0),
        Err(reason) => {
            show_problem(&app, Err(reason));
            crate::show_open_projects_from_handler(&app);
        }
    });
}

fn stop_daemon() -> Result<(), String> {
    let cli = sibling_cli().ok_or("mellos.exe is not next to the desktop app")?;
    let mut cmd = Command::new(&cli);
    cmd.args(["daemon", "stop"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = cmd
        .output()
        .map_err(|err| format!("cannot run '{}': {err}", cli.display()))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}

fn sibling_cli() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "mellos.exe"
    } else {
        "mellos"
    };
    let candidate = std::env::current_exe().ok()?.parent()?.join(name);
    candidate.is_file().then_some(candidate)
}
