#![allow(unsafe_code)]

use mellos_core::data::text::NonEmptyText;
use serde::Serialize;
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum WindowQueryError {
    #[error("window query must specify at least a process_id or title substring")]
    EmptyQuery,
}

#[derive(Debug, Error)]
pub enum WindowFocusError {
    #[error("failed to enumerate top-level windows: {source}")]
    EnumerateFailed {
        #[source]
        source: std::io::Error,
    },
    #[error("window focus operations are only available on Windows")]
    UnsupportedPlatform,
}

/// Valid-by-construction locator for finding an existing Mellos Workstation desktop window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowQuery {
    process_id: Option<u32>,
    title_contains: Option<NonEmptyText>,
    include_hidden: bool,
}

impl WindowQuery {
    pub fn new(
        process_id: Option<u32>,
        title_contains: Option<NonEmptyText>,
    ) -> Result<Self, WindowQueryError> {
        if process_id.is_none() && title_contains.is_none() {
            return Err(WindowQueryError::EmptyQuery);
        }
        Ok(Self {
            process_id,
            title_contains,
            include_hidden: false,
        })
    }

    pub fn by_title(title_contains: NonEmptyText) -> Self {
        Self {
            process_id: None,
            title_contains: Some(title_contains),
            include_hidden: false,
        }
    }

    pub const fn by_pid(process_id: u32) -> Self {
        Self {
            process_id: Some(process_id),
            title_contains: None,
            include_hidden: false,
        }
    }

    #[must_use]
    pub const fn include_hidden(mut self, include: bool) -> Self {
        self.include_hidden = include;
        self
    }

    pub const fn process_id(&self) -> Option<u32> {
        self.process_id
    }

    pub fn title_contains(&self) -> Option<&NonEmptyText> {
        self.title_contains.as_ref()
    }

    pub const fn allows_hidden(&self) -> bool {
        self.include_hidden
    }
}

/// Snapshot metadata for a top-level desktop window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WindowDescriptor {
    pub handle_id: usize,
    pub process_id: u32,
    pub title: String,
    pub visible: bool,
    pub minimized: bool,
}

/// Explicit activation result returned to the caller (no hidden retries or silent swallowing).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum FocusOutcome {
    Activated {
        handle_id: usize,
        process_id: u32,
        title: String,
        restored_from_minimized: bool,
    },
    ForegroundDenied {
        handle_id: usize,
        process_id: u32,
        title: String,
    },
    NotFound,
}

/// Pure selector picking the highest-confidence matching window (visible windows prioritized).
pub fn select_matching_window<'a>(
    windows: &'a [WindowDescriptor],
    query: &WindowQuery,
) -> Option<&'a WindowDescriptor> {
    let needle = query
        .title_contains()
        .map(|text| text.as_str().to_ascii_lowercase());

    let matches = |win: &&WindowDescriptor| -> bool {
        if !query.allows_hidden() && !win.visible {
            return false;
        }
        if let Some(pid) = query.process_id()
            && win.process_id != pid
        {
            return false;
        }
        if let Some(sub) = &needle
            && !win.title.to_ascii_lowercase().contains(sub.as_str())
        {
            return false;
        }
        true
    };

    // Prefer visible windows with non-empty titles first, then any remaining matching window.
    windows
        .iter()
        .filter(matches)
        .max_by_key(|win| (win.visible, !win.title.is_empty(), !win.minimized))
}

/// Injectable platform boundary for enumerating and activating desktop windows.
pub trait WindowSystem {
    fn list_top_level_windows(&self) -> Result<Vec<WindowDescriptor>, WindowFocusError>;
    fn activate_window(&self, window: &WindowDescriptor) -> Result<bool, WindowFocusError>;
}

/// Finds and brings the matching single-instance desktop window to the foreground.
pub fn focus_matching_window<W: WindowSystem>(
    system: &W,
    query: &WindowQuery,
) -> Result<FocusOutcome, WindowFocusError> {
    let windows = system.list_top_level_windows()?;
    let Some(target) = select_matching_window(&windows, query) else {
        return Ok(FocusOutcome::NotFound);
    };

    let granted = system.activate_window(target)?;
    if granted {
        Ok(FocusOutcome::Activated {
            handle_id: target.handle_id,
            process_id: target.process_id,
            title: target.title.clone(),
            restored_from_minimized: target.minimized,
        })
    } else {
        Ok(FocusOutcome::ForegroundDenied {
            handle_id: target.handle_id,
            process_id: target.process_id,
            title: target.title.clone(),
        })
    }
}

/// Convenience entry point activating a matching window via the native Windows desktop backend.
pub fn focus_desktop_window(query: &WindowQuery) -> Result<FocusOutcome, WindowFocusError> {
    focus_matching_window(&Win32WindowSystem, query)
}

/// Native Win32 desktop window backend (`user32.dll`).
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32WindowSystem;

#[cfg(windows)]
mod platform {
    use std::ffi::c_void;
    use std::io;

    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        ASFW_ANY, AllowSetForegroundWindow, BringWindowToTop, EnumWindows, GetWindowTextLengthW,
        GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SW_RESTORE, SW_SHOW,
        SetForegroundWindow, ShowWindow,
    };
    use windows_sys::core::BOOL;

    use super::{Win32WindowSystem, WindowDescriptor, WindowFocusError, WindowSystem};

    unsafe extern "system" fn enum_window_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        if lparam == 0 {
            return 0;
        }
        // SAFETY: `lparam` was created from `&mut Vec<WindowDescriptor>` in `list_top_level_windows`
        // and remains exclusively borrowed for the synchronous duration of `EnumWindows`.
        let list = unsafe { &mut *(lparam as *mut Vec<WindowDescriptor>) };

        let mut pid: u32 = 0;
        // SAFETY: `hwnd` is a valid top-level window handle passed by Windows, and `pid` is a valid out-pointer.
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, &raw mut pid);
        }

        // SAFETY: Standard read-only Win32 window state queries on a valid `hwnd`.
        let visible = unsafe { IsWindowVisible(hwnd) } != 0;
        // SAFETY: Standard read-only Win32 window state query on a valid `hwnd`.
        let minimized = unsafe { IsIconic(hwnd) } != 0;

        // SAFETY: `GetWindowTextLengthW` returns the UTF-16 code-unit length excluding NUL.
        let text_len = unsafe { GetWindowTextLengthW(hwnd) };
        let title = if text_len > 0 {
            let buf_len = usize::try_from(text_len).unwrap_or(0) + 1;
            let mut buf = vec![0u16; buf_len];
            // SAFETY: `buf` has capacity `buf_len` UTF-16 code units; `GetWindowTextW` writes at most `buf_len`.
            let copied = unsafe {
                GetWindowTextW(
                    hwnd,
                    buf.as_mut_ptr(),
                    i32::try_from(buf.len()).unwrap_or(i32::MAX),
                )
            };
            if copied > 0 {
                let slice_len = usize::try_from(copied).unwrap_or(0).min(buf.len());
                String::from_utf16_lossy(&buf[..slice_len])
            } else {
                String::new()
            }
        } else {
            String::new()
        };

        list.push(WindowDescriptor {
            handle_id: hwnd as usize,
            process_id: pid,
            title,
            visible,
            minimized,
        });
        1
    }

    impl WindowSystem for Win32WindowSystem {
        fn list_top_level_windows(&self) -> Result<Vec<WindowDescriptor>, WindowFocusError> {
            let mut collected: Vec<WindowDescriptor> = Vec::new();
            let lparam = (&raw mut collected) as isize;
            // SAFETY: `enum_window_proc` matches `WNDENUMPROC` ABI and `collected` lives until
            // `EnumWindows` returns synchronously.
            let ok = unsafe { EnumWindows(Some(enum_window_proc), lparam) };
            if ok == 0 {
                return Err(WindowFocusError::EnumerateFailed {
                    source: io::Error::last_os_error(),
                });
            }
            Ok(collected)
        }

        fn activate_window(&self, window: &WindowDescriptor) -> Result<bool, WindowFocusError> {
            let hwnd: HWND = window.handle_id as *mut c_void;
            // SAFETY: `hwnd` was enumerated from `EnumWindows`; Win32 gracefully returns FALSE if
            // the window closed concurrently.
            unsafe {
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                if window.minimized || IsIconic(hwnd) != 0 {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                } else {
                    let _ = ShowWindow(hwnd, SW_SHOW);
                }
                let _ = BringWindowToTop(hwnd);
                Ok(SetForegroundWindow(hwnd) != 0)
            }
        }
    }
}

#[cfg(not(windows))]
impl WindowSystem for Win32WindowSystem {
    fn list_top_level_windows(&self) -> Result<Vec<WindowDescriptor>, WindowFocusError> {
        Err(WindowFocusError::UnsupportedPlatform)
    }

    fn activate_window(&self, _window: &WindowDescriptor) -> Result<bool, WindowFocusError> {
        Err(WindowFocusError::UnsupportedPlatform)
    }
}
