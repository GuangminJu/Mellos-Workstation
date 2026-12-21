//! Windows puts the windows of one application under one taskbar button; which application a
//! window belongs to is its AppUserModelID, by default that of its process. A window given an
//! ID of its own gets a button of its own.

use tauri::WebviewWindow;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Storage::EnhancedStorage::{
    PKEY_AppUserModel_ID, PKEY_AppUserModel_RelaunchCommand,
    PKEY_AppUserModel_RelaunchDisplayNameResource, PKEY_AppUserModel_RelaunchIconResource,
};
use windows::Win32::System::Com::StructuredStorage::{
    PropVariantChangeType, PROPVARIANT, PROPVAR_CHANGE_FLAGS,
};
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};

/// What the taskbar shows for a window, and what it runs when the button was pinned and is
/// clicked with the window gone.
pub struct TaskbarIdentity<'a> {
    pub id: &'a str,
    pub display_name: &'a str,
    pub relaunch_command: &'a str,
    pub icon_resource: &'a str,
}

/// Gives `window` the taskbar button of `identity`, apart from the app's other windows.
pub fn set(window: &WebviewWindow, identity: &TaskbarIdentity) -> Result<(), String> {
    let hwnd = window.hwnd().map_err(|err| err.to_string())?;
    // VIOLATION: no unsafe code - the taskbar identity of a window can only be set through
    // the shell's property store, which has no safe interface; every pointer passed is to a
    // value that lives through the call.
    let store: IPropertyStore =
        unsafe { SHGetPropertyStoreForWindow(hwnd) }.map_err(|err| err.to_string())?;
    // The taskbar reads the relaunch properties when the ID is set, so the ID goes last.
    [
        (
            &PKEY_AppUserModel_RelaunchCommand,
            identity.relaunch_command,
        ),
        (
            &PKEY_AppUserModel_RelaunchDisplayNameResource,
            identity.display_name,
        ),
        (
            &PKEY_AppUserModel_RelaunchIconResource,
            identity.icon_resource,
        ),
        (&PKEY_AppUserModel_ID, identity.id),
    ]
    .into_iter()
    .try_for_each(|(key, text)| set_text(&store, key, text))
    .map_err(|err| err.to_string())
}

fn set_text(store: &IPropertyStore, key: &PROPERTYKEY, text: &str) -> windows::core::Result<()> {
    // The shell reads these only as wide strings, and a PROPVARIANT made from text holds
    // another string type.
    let mut wide = PROPVARIANT::default();
    unsafe {
        PropVariantChangeType(
            &mut wide,
            &PROPVARIANT::from(text),
            PROPVAR_CHANGE_FLAGS(0),
            VT_LPWSTR,
        )?;
        store.SetValue(key, &wide)
    }
}
