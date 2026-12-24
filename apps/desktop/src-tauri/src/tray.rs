use std::sync::Mutex;

use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{App, AppHandle, Manager, Wry};

use crate::daemon_stop::{self, StopError, DEFAULT_DAEMON_STOP_TIMEOUT};

const TRAY_ID: &str = "mellos";
const OPEN_ITEM: &str = "open";
const QUIT_ITEM: &str = "quit";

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
                quit_item: "Quit and stop all agents",
                tooltip: "Mellos Workstation: agents keep running in the background",
                problem_prefix: "Mellos Workstation: ",
            },
            Self::ZhCn => TrayStrings {
                open_item: "打开 Mellos Workstation",
                quit_item: "退出并停止所有 Agent",
                tooltip: "Mellos Workstation：Agent 仍在后台运行",
                problem_prefix: "Mellos Workstation：",
            },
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
    pub quit_item: &'static str,
    pub tooltip: &'static str,
    pub problem_prefix: &'static str,
}

struct TrayHandles {
    language: Mutex<TrayLanguage>,
    open_item: MenuItem<Wry>,
    quit_item: MenuItem<Wry>,
}

/// Adds the tray icon: the visible sign that agents are still running in the background, and
/// the place to bring the window back or stop everything.
pub fn install(app: &App) -> tauri::Result<()> {
    let initial_language = TrayLanguage::ZhCn;
    let strings = initial_language.strings();
    let open = MenuItem::with_id(app, OPEN_ITEM, strings.open_item, true, None::<&str>)?;
    let quit = MenuItem::with_id(app, QUIT_ITEM, strings.quit_item, true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &quit])?;

    let mut tray = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip(strings.tooltip)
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

    app.manage(TrayHandles {
        language: Mutex::new(initial_language),
        open_item: open,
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

/// Stops the daemon, which ends every agent and releases the workspace directories, then
/// exits. If the daemon cannot be stopped the app stays, with the reason on the tray icon,
/// so that quitting never leaves agents running unseen.
fn quit_and_stop_agents(app: AppHandle) {
    std::thread::spawn(
        move || match daemon_stop::stop_daemon(DEFAULT_DAEMON_STOP_TIMEOUT) {
            Ok(_) => app.exit(0),
            Err(err) => {
                let reason = current_language(&app).format_stop_error(&err);
                show_problem(&app, Err(reason));
                crate::show_open_projects_from_handler(&app);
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
        assert!(!en.quit_item.is_empty() && !zh.quit_item.is_empty());
        assert!(!en.tooltip.is_empty() && !zh.tooltip.is_empty());
        assert_ne!(en.open_item, zh.open_item);
        assert_ne!(en.quit_item, zh.quit_item);
        assert_ne!(en.tooltip, zh.tooltip);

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
