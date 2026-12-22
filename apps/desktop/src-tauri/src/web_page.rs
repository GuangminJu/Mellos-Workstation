//! Opens web pages in the user's browser.

use tauri::Url;

/// An address that a browser opens. Windows opens anything it is given, programs and files too,
/// and the addresses come from what agents print.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebAddress(Url);

impl WebAddress {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let url = Url::parse(raw).map_err(|err| format!("{raw} is not a web address: {err}"))?;
        if matches!(url.scheme(), "http" | "https") {
            Ok(Self(url))
        } else {
            Err(format!("{raw} is not a web address"))
        }
    }
}

#[cfg(windows)]
pub fn open(address: &WebAddress) -> Result<(), String> {
    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let target = HSTRING::from(address.0.as_str());
    // VIOLATION: no unsafe code - the default browser is started through the shell, which has
    // no safe interface; every pointer passed is to a string that lives through the call.
    let started = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &target,
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    // Up to 32 the returned handle is an error code.
    let code = started.0 as usize;
    if code > 32 {
        Ok(())
    } else {
        Err(format!("Windows could not open {} ({code})", address.0))
    }
}

#[cfg(not(windows))]
pub fn open(address: &WebAddress) -> Result<(), String> {
    Err(format!("{} can be opened only on Windows", address.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_addresses_are_opened() {
        assert!(WebAddress::parse("http://127.0.0.1:5173/?a=1#b").is_ok());
        assert!(WebAddress::parse("HTTPS://example.com").is_ok());
        for other in [
            "file:///C:/Windows/System32/calc.exe",
            "C:\\Windows\\System32\\calc.exe",
            "ms-settings:privacy",
            "calc.exe",
            "",
        ] {
            assert!(WebAddress::parse(other).is_err(), "{other}");
        }
    }
}
