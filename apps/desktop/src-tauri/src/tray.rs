use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{App, AppHandle, Manager, Wry};

use crate::daemon_launcher::{self, DaemonLaunchReport, DEFAULT_DAEMON_LAUNCH_TIMEOUT};
use crate::daemon_stop::{self, StopError, DEFAULT_DAEMON_STOP_TIMEOUT};

const TRAY_ID: &str = "mellos";
const OPEN_ITEM: &str = "open";
const RESTART_ITEM: &str = "restart";
const QUIT_ITEM: &str = "quit";

/// Prevents overlapping restart/quit invocations from racing on daemon shutdown.
static ACTION_IN_PROGRESS: AtomicBool = AtomicBool::new(false);
/// True once the desktop shell is exiting for a tray restart or quit, so closing windows during
/// teardown never clears `open-windows.json`.
static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);

pub(crate) fn is_shutting_down() -> bool {
    SHUTTING_DOWN.load(Ordering::SeqCst)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayLanguage {
    En,
    ZhCn,
}

impl TrayLanguage {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "en" => Some(Self::En),
            "zh-CN" => Some(Self::ZhCn),
            _ => None,
        }
    }

    pub fn strings(self) -> TrayStrings {
        match self {
            Self::En => TrayStrings {
                open_item: "Open Mellos Workstation",
                restart_item: "Restart Mellos (restore sessions)",
                quit_item: "Quit and stop all agents",
                tooltip: "Mellos Workstation: agents keep running in the background",
                restarting_tooltip: "Mellos Workstation: restarting…",
                problem_prefix: "Mellos Workstation: ",
            },
            Self::ZhCn => TrayStrings {
                open_item: "打开 Mellos Workstation",
                restart_item: "重启 Mellos（保留会话）",
                quit_item: "退出并停止所有 Agent",
                tooltip: "Mellos Workstation：Agent 仍在后台运行",
                restarting_tooltip: "Mellos Workstation：正在重启…",
                problem_prefix: "Mellos Workstation：",
            },
        }
    }

    pub fn format_launch_error(self, report: &DaemonLaunchReport) -> Option<String> {
        match (self, report) {
            (_, DaemonLaunchReport::AlreadyRunning { .. } | DaemonLaunchReport::Spawned { .. }) => {
                None
            }
            (Self::En, DaemonLaunchReport::BinaryNotFound { .. }) => {
                Some("mellosd binary was not found".to_owned())
            }
            (Self::ZhCn, DaemonLaunchReport::BinaryNotFound { .. }) => {
                Some("未找到 mellosd 可执行文件".to_owned())
            }
            (Self::En, DaemonLaunchReport::SpawnFailed { detail, .. }) => {
                Some(format!("failed to start mellosd: {detail}"))
            }
            (Self::ZhCn, DaemonLaunchReport::SpawnFailed { detail, .. }) => {
                Some(format!("启动 mellosd 失败：{detail}"))
            }
            (Self::En, DaemonLaunchReport::ExitedEarly { exit_status, .. }) => {
                Some(format!("mellosd exited early ({exit_status})"))
            }
            (Self::ZhCn, DaemonLaunchReport::ExitedEarly { exit_status, .. }) => {
                Some(format!("mellosd 启动后提前退出（{exit_status}）"))
            }
            (Self::En, DaemonLaunchReport::TimedOut { timeout_ms, .. }) => Some(format!(
                "mellosd did not become ready within {timeout_ms} ms"
            )),
            (Self::ZhCn, DaemonLaunchReport::TimedOut { timeout_ms, .. }) => {
                Some(format!("mellosd 在 {timeout_ms} 毫秒内未就绪"))
            }
        }
    }

    pub fn format_stop_error(self, error: &StopError) -> String {
        match (self, error) {
            (Self::En, StopError::MissingKey(cfg)) => {
                format!("cannot read daemon key ({})", cfg.code())
            }
            (Self::ZhCn, StopError::MissingKey(cfg)) => {
                format!("无法读取后台服务密钥（{}）", cfg.code())
            }
            (Self::En, StopError::RequestFailed(detail)) => {
                format!("failed to reach mellosd: {detail}")
            }
            (Self::ZhCn, StopError::RequestFailed(detail)) => {
                format!("无法通知 mellosd 停止：{detail}")
            }
            (Self::En, StopError::Rejected { status }) => {
                format!("mellosd refused to stop (HTTP {status})")
            }
            (Self::ZhCn, StopError::Rejected { status }) => {
                format!("mellosd 拒绝停止请求（HTTP {status}）")
            }
            (Self::En, StopError::TimedOut { timeout_ms }) => {
                format!("mellosd did not stop within {timeout_ms} ms")
            }
            (Self::ZhCn, StopError::TimedOut { timeout_ms }) => {
                format!("mellosd 在 {timeout_ms} 毫秒内未完成退出")
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrayStrings {
    pub open_item: &'static str,
    pub restart_item: &'static str,
    pub quit_item: &'static str,
    pub tooltip: &'static str,
    pub restarting_tooltip: &'static str,
    pub problem_prefix: &'static str,
}

struct TrayHandles {
    language: Mutex<TrayLanguage>,
    open_item: MenuItem<Wry>,
    restart_item: MenuItem<Wry>,
    quit_item: MenuItem<Wry>,
}

/// Adds the tray icon: the visible sign that agents are still running in the background, and
/// the place to bring the window back, restart everything cleanly, or stop everything.
pub fn install(app: &App) -> tauri::Result<()> {
    let initial_language = TrayLanguage::ZhCn;
    let strings = initial_language.strings();
    let open = MenuItem::with_id(app, OPEN_ITEM, strings.open_item, true, None::<&str>)?;
    let restart = MenuItem::with_id(app, RESTART_ITEM, strings.restart_item, true, None::<&str>)?;
    let quit = MenuItem::with_id(app, QUIT_ITEM, strings.quit_item, true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &restart, &quit])?;

    let mut tray = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip(strings.tooltip)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            OPEN_ITEM => crate::show_open_projects_from_handler(app),
            RESTART_ITEM => restart_mellos(app.clone()),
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

    app.manage(TrayHandles {
        language: Mutex::new(initial_language),
        open_item: open,
        restart_item: restart,
        quit_item: quit,
    });
    refresh_language_from_daemon(app.handle().clone());
    Ok(())
}

/// Updates the tray menu labels and tooltip to match the active UI language.
pub fn set_language(app: &AppHandle, language: TrayLanguage) {
    let strings = language.strings();
    if let Some(handles) = app.try_state::<TrayHandles>() {
        if let Ok(mut guard) = handles.language.lock() {
            *guard = language;
        }
        let _ = handles.open_item.set_text(strings.open_item);
        let _ = handles.restart_item.set_text(strings.restart_item);
        let _ = handles.quit_item.set_text(strings.quit_item);
    }
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_tooltip(Some(strings.tooltip));
    }
}

fn current_language(app: &AppHandle) -> TrayLanguage {
    app.try_state::<TrayHandles>()
        .and_then(|handles| handles.language.lock().ok().map(|guard| *guard))
        .unwrap_or(TrayLanguage::ZhCn)
}

fn refresh_language_from_daemon(app: AppHandle) {
    std::thread::spawn(move || {
        if let Some(language) = daemon_stop::read_daemon_language()
            .as_deref()
            .and_then(TrayLanguage::parse)
        {
            set_language(&app, language);
        }
    });
}

/// Puts on the tray icon why something the person asked for did not happen; nothing else of
/// the app is sure to be on screen then.
pub fn show_problem(app: &AppHandle, outcome: Result<(), String>) {
    if let (Err(reason), Some(tray)) = (outcome, app.tray_by_id(TRAY_ID)) {
        let prefix = current_language(app).strings().problem_prefix;
        let _ = tray.set_tooltip(Some(format!("{prefix}{reason}")));
    }
}

pub fn show_taskbar_problem(app: &AppHandle, workspace: &str, reason: &str) {
    let message = match current_language(app) {
        TrayLanguage::En => {
            format!("the window of {workspace} shares a taskbar button: {reason}")
        }
        TrayLanguage::ZhCn => {
            format!("项目 {workspace} 的窗口未能设置独立任务栏按钮：{reason}")
        }
    };
    show_problem(app, Err(message));
}

/// Restarts `mellosd` (preserving currently running unit sessions so they automatically resume)
/// and relaunches the desktop shell to restore every previously open project window.
fn restart_mellos(app: AppHandle) {
    if ACTION_IN_PROGRESS.swap(true, Ordering::SeqCst) {
        return;
    }
    let lang = current_language(&app);
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_tooltip(Some(lang.strings().restarting_tooltip));
    }

    std::thread::spawn(move || {
        if let Err(err) = daemon_stop::stop_daemon_preserving_sessions(DEFAULT_DAEMON_STOP_TIMEOUT)
        {
            abort_tray_action(&app, lang.format_stop_error(&err));
            return;
        }

        let launch_report = daemon_launcher::ensure_daemon_running(DEFAULT_DAEMON_LAUNCH_TIMEOUT);
        if let Some(reason) = lang.format_launch_error(&launch_report) {
            abort_tray_action(&app, reason);
            return;
        }

        if let Err(reason) = spawn_replacement_desktop() {
            abort_tray_action(&app, reason);
            return;
        }

        SHUTTING_DOWN.store(true, Ordering::SeqCst);
        app.exit(0);
    });
}

fn abort_tray_action(app: &AppHandle, reason: String) {
    ACTION_IN_PROGRESS.store(false, Ordering::SeqCst);
    show_problem(app, Err(reason));
    crate::show_open_projects_from_handler(app);
}

#[allow(clippy::zombie_processes)]
fn spawn_replacement_desktop() -> Result<(), String> {
    let exe =
        std::env::current_exe().map_err(|err| format!("cannot locate desktop binary: {err}"))?;
    let current_pid = std::process::id().to_string();
    let mut cmd = Command::new(&exe);
    cmd.args(["--wait-pid", &current_pid, "--restore"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        cmd.creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS);
    }

    cmd.spawn()
        .map(|_| ())
        .map_err(|err| format!("cannot relaunch desktop: {err}"))
}

/// Stops the daemon, which ends every agent and releases the workspace directories, then
/// exits. If the daemon cannot be stopped the app stays, with the reason on the tray icon,
/// so that quitting never leaves agents running unseen.
fn quit_and_stop_agents(app: AppHandle) {
    if ACTION_IN_PROGRESS.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(
        move || match daemon_stop::stop_daemon(DEFAULT_DAEMON_STOP_TIMEOUT) {
            Ok(_) => {
                SHUTTING_DOWN.store(true, Ordering::SeqCst);
                app.exit(0);
            }
            Err(err) => {
                let reason = current_language(&app).format_stop_error(&err);
                abort_tray_action(&app, reason);
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon_config::ConfigError;

    #[test]
    fn parses_known_languages_and_rejects_others() {
        assert_eq!(TrayLanguage::parse("zh-CN"), Some(TrayLanguage::ZhCn));
        assert_eq!(TrayLanguage::parse("en"), Some(TrayLanguage::En));
        assert_eq!(TrayLanguage::parse("fr"), None);
        assert_eq!(TrayLanguage::parse(""), None);
    }

    #[test]
    fn provides_distinct_non_empty_strings_for_each_language() {
        let en = TrayLanguage::En.strings();
        let zh = TrayLanguage::ZhCn.strings();
        assert!(!en.open_item.is_empty() && !zh.open_item.is_empty());
        assert!(!en.restart_item.is_empty() && !zh.restart_item.is_empty());
        assert!(!en.quit_item.is_empty() && !zh.quit_item.is_empty());
        assert!(!en.tooltip.is_empty() && !zh.tooltip.is_empty());
        assert!(!en.restarting_tooltip.is_empty() && !zh.restarting_tooltip.is_empty());
        assert_ne!(en.open_item, zh.open_item);
        assert_ne!(en.restart_item, zh.restart_item);
        assert_ne!(en.quit_item, zh.quit_item);
        assert_ne!(en.tooltip, zh.tooltip);
        assert_ne!(en.restarting_tooltip, zh.restarting_tooltip);

        assert_eq!(
            TrayLanguage::En
                .format_launch_error(&DaemonLaunchReport::AlreadyRunning { port: 47890 }),
            None
        );
        for report in [
            DaemonLaunchReport::BinaryNotFound { searched: vec![] },
            DaemonLaunchReport::SpawnFailed {
                binary: "mellosd.exe".to_owned(),
                detail: "denied".to_owned(),
            },
            DaemonLaunchReport::ExitedEarly {
                binary: "mellosd.exe".to_owned(),
                exit_status: "exit 1".to_owned(),
            },
            DaemonLaunchReport::TimedOut {
                binary: "mellosd.exe".to_owned(),
                timeout_ms: 30_000,
            },
        ] {
            let en_msg = TrayLanguage::En
                .format_launch_error(&report)
                .expect("en launch error");
            let zh_msg = TrayLanguage::ZhCn
                .format_launch_error(&report)
                .expect("zh launch error");
            assert!(!en_msg.is_empty() && !zh_msg.is_empty());
            assert_ne!(en_msg, zh_msg);
        }

        for err in [
            StopError::MissingKey(ConfigError::KeyReadFailed),
            StopError::RequestFailed("refused".to_owned()),
            StopError::Rejected { status: 401 },
            StopError::TimedOut { timeout_ms: 5000 },
        ] {
            let en_msg = TrayLanguage::En.format_stop_error(&err);
            let zh_msg = TrayLanguage::ZhCn.format_stop_error(&err);
            assert!(!en_msg.is_empty() && !zh_msg.is_empty());
            assert_ne!(en_msg, zh_msg);
        }
    }
}
