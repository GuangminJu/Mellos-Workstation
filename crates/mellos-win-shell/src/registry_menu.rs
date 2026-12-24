use std::path::{Path, PathBuf};

use mellos_core::data::text::{NonEmptyText, TextError};
use serde::Serialize;
use thiserror::Error;

pub const DEFAULT_HKCU_CLASSES_BASE: &str = r"Software\Classes";
pub const DIRECTORY_SHELL_KEY_NAME: &str = "MellosOpen";
pub const DIRECTORY_POPUP_KEY_NAME: &str = "MellosOpenPopup";
pub const DEFAULT_OPEN_LABEL: &str = "Open in Mellos Workstation";
pub const DEFAULT_POPUP_LABEL: &str = "Quick Chat in Mellos Popup";

const DIRECTORY_SCOPES: [&str; 2] = [r"Directory\shell", r"Directory\Background\shell"];

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ShellConfigError {
    #[error("executable path cannot be empty")]
    EmptyExecutablePath,
    #[error("executable path is not valid UTF-8")]
    NonUtf8ExecutablePath,
    #[error("executable path cannot end with '\\'")]
    TrailingBackslashInExecutablePath,
    #[error("executable path contains forbidden character '{ch}'")]
    ForbiddenPathChar { ch: char },
    #[error("registry base path cannot be empty")]
    EmptyRegistryBasePath,
    #[error("registry base path cannot start or end with '\\' or contain empty segments")]
    MalformedRegistryBasePath,
    #[error("registry base path contains forbidden control character")]
    ControlCharInRegistryPath,
    #[error("invalid label text: {0}")]
    InvalidLabel(#[from] TextError),
}

#[derive(Debug, Error)]
pub enum RegistryMenuError {
    #[error("invalid shell menu configuration: {0}")]
    InvalidConfig(#[from] ShellConfigError),
    #[error("Windows registry I/O error on '{subkey}': {source}")]
    RegistryIo {
        subkey: String,
        #[source]
        source: std::io::Error,
    },
    #[error("HKCU Windows registry integration is only available on Windows")]
    UnsupportedPlatform,
}

/// Validated executable path safe for Windows shell command and icon registration.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct ExecutablePath(String);

impl ExecutablePath {
    pub fn parse(path: &Path) -> Result<Self, ShellConfigError> {
        let raw = path
            .to_str()
            .ok_or(ShellConfigError::NonUtf8ExecutablePath)?;
        Self::parse_str(raw)
    }

    pub fn parse_str(raw: &str) -> Result<Self, ShellConfigError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(ShellConfigError::EmptyExecutablePath);
        }
        for ch in trimmed.chars() {
            if ch == '"' || ch == '\0' || ch.is_control() {
                return Err(ShellConfigError::ForbiddenPathChar { ch });
            }
        }
        if trimmed.ends_with('\\') {
            return Err(ShellConfigError::TrailingBackslashInExecutablePath);
        }
        Ok(Self(trimmed.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn as_path(&self) -> PathBuf {
        PathBuf::from(&self.0)
    }
}

/// Validated HKCU relative subkey root (e.g. `Software\Classes` or a test scratch root).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct RegistryBasePath(String);

impl RegistryBasePath {
    pub fn hkcu_classes() -> Self {
        Self(DEFAULT_HKCU_CLASSES_BASE.to_owned())
    }

    pub fn parse(raw: &str) -> Result<Self, ShellConfigError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(ShellConfigError::EmptyRegistryBasePath);
        }
        if trimmed.chars().any(|c| c.is_control() || c == '\0') {
            return Err(ShellConfigError::ControlCharInRegistryPath);
        }
        if trimmed.starts_with('\\') || trimmed.ends_with('\\') {
            return Err(ShellConfigError::MalformedRegistryBasePath);
        }
        for segment in trimmed.split('\\') {
            if segment.is_empty() || segment == "." || segment == ".." {
                return Err(ShellConfigError::MalformedRegistryBasePath);
            }
        }
        Ok(Self(trimmed.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn join(&self, relative_subkey: &str) -> String {
        format!(r"{}\{relative_subkey}", self.0)
    }
}

/// Configuration for building and installing HKCU Explorer context-menu entries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuInstallConfig {
    pub executable: ExecutablePath,
    pub base_path: RegistryBasePath,
    pub open_label: NonEmptyText,
    pub include_popup_entry: bool,
    pub popup_label: NonEmptyText,
    pub icon_path: Option<ExecutablePath>,
}

impl MenuInstallConfig {
    /// Creates a minimal HKCU menu config with `icon_path = None` and `include_popup_entry = false`.
    /// Callers with an icon-bearing binary (such as `mellos-desktop.exe`) pass it via
    /// [`Self::with_icon_path`].
    pub fn for_current_user(executable: ExecutablePath) -> Self {
        Self {
            executable,
            base_path: RegistryBasePath::hkcu_classes(),
            open_label: NonEmptyText::parse(DEFAULT_OPEN_LABEL)
                .expect("DEFAULT_OPEN_LABEL is non-empty"),
            include_popup_entry: false,
            popup_label: NonEmptyText::parse(DEFAULT_POPUP_LABEL)
                .expect("DEFAULT_POPUP_LABEL is non-empty"),
            icon_path: None,
        }
    }

    #[must_use]
    pub fn with_base_path(mut self, base_path: RegistryBasePath) -> Self {
        self.base_path = base_path;
        self
    }

    #[must_use]
    pub const fn with_popup_entry(mut self, include_popup: bool) -> Self {
        self.include_popup_entry = include_popup;
        self
    }

    #[must_use]
    pub fn with_labels(mut self, open_label: NonEmptyText, popup_label: NonEmptyText) -> Self {
        self.open_label = open_label;
        self.popup_label = popup_label;
        self
    }

    #[must_use]
    pub fn with_icon_path(mut self, icon_path: Option<ExecutablePath>) -> Self {
        self.icon_path = icon_path;
        self
    }
}

/// Complete specification of one Explorer shell verb (`<verb>` + `<verb>\command`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RegistryVerbSpec {
    pub verb_subkey: String,
    pub command_subkey: String,
    pub display_label: String,
    pub icon_value: Option<String>,
    pub command_line: String,
}

/// Pure, deterministic HKCU registry plan shared by installer, uninstaller, and verifier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ContextMenuPlan {
    pub base_path: RegistryBasePath,
    pub verbs: Vec<RegistryVerbSpec>,
    pub prune_subkeys: Vec<String>,
    pub uninstall_subkeys: Vec<String>,
}

/// Returns every HKCU verb subkey owned by Mellos under `base_path`.
pub fn uninstall_subkeys(base_path: &RegistryBasePath) -> Vec<String> {
    let mut subkeys = Vec::with_capacity(DIRECTORY_SCOPES.len() * 2);
    for scope in DIRECTORY_SCOPES {
        subkeys.push(base_path.join(&format!(r"{scope}\{DIRECTORY_SHELL_KEY_NAME}")));
        subkeys.push(base_path.join(&format!(r"{scope}\{DIRECTORY_POPUP_KEY_NAME}")));
    }
    subkeys
}

/// Pure functional core constructing the exact HKCU registry keys for Directory & Directory\Background.
pub fn build_context_menu_plan(config: &MenuInstallConfig) -> ContextMenuPlan {
    let icon = config
        .icon_path
        .as_ref()
        .map(|p| format!("{},0", p.as_str()));
    // Explorer gives a drive's root as `D:\`, and a backslash before the closing quote makes
    // the quote part of the argument. `D:\.` is the same folder.
    let open_cmd = format!(r#""{}" "%V.""#, config.executable.as_str());
    let popup_cmd = format!(r#""{}" "%V." --popup"#, config.executable.as_str());

    let mut verbs = Vec::new();
    let mut prune_subkeys = Vec::new();

    for scope in DIRECTORY_SCOPES {
        let open_verb_subkey = config
            .base_path
            .join(&format!(r"{scope}\{DIRECTORY_SHELL_KEY_NAME}"));
        let open_command_subkey = format!(r"{open_verb_subkey}\command");
        verbs.push(RegistryVerbSpec {
            verb_subkey: open_verb_subkey,
            command_subkey: open_command_subkey,
            display_label: config.open_label.as_str().to_owned(),
            icon_value: icon.clone(),
            command_line: open_cmd.clone(),
        });

        let popup_verb_subkey = config
            .base_path
            .join(&format!(r"{scope}\{DIRECTORY_POPUP_KEY_NAME}"));
        if config.include_popup_entry {
            let popup_command_subkey = format!(r"{popup_verb_subkey}\command");
            verbs.push(RegistryVerbSpec {
                verb_subkey: popup_verb_subkey,
                command_subkey: popup_command_subkey,
                display_label: config.popup_label.as_str().to_owned(),
                icon_value: icon.clone(),
                command_line: popup_cmd.clone(),
            });
        } else {
            prune_subkeys.push(popup_verb_subkey);
        }
    }

    ContextMenuPlan {
        base_path: config.base_path.clone(),
        verbs,
        prune_subkeys,
        uninstall_subkeys: uninstall_subkeys(&config.base_path),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InstallOutcome {
    pub installed_subkeys: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UninstallOutcome {
    pub removed_subkeys: Vec<String>,
    pub already_absent_subkeys: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MenuInstallStatus {
    pub fully_installed: bool,
    pub present_subkeys: Vec<String>,
    pub missing_subkeys: Vec<String>,
    pub stale_subkeys: Vec<String>,
}

/// Installs Explorer context-menu verbs strictly under `HKEY_CURRENT_USER` (no admin rights needed).
#[cfg(windows)]
pub fn install_context_menu(
    config: &MenuInstallConfig,
) -> Result<InstallOutcome, RegistryMenuError> {
    use std::io::ErrorKind;
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;

    let plan = build_context_menu_plan(config);
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let mut installed_subkeys = Vec::with_capacity(plan.verbs.len() * 2);

    for verb in &plan.verbs {
        let (verb_key, _) = hkcu.create_subkey(&verb.verb_subkey).map_err(|source| {
            RegistryMenuError::RegistryIo {
                subkey: verb.verb_subkey.clone(),
                source,
            }
        })?;
        verb_key
            .set_value("", &verb.display_label)
            .map_err(|source| RegistryMenuError::RegistryIo {
                subkey: verb.verb_subkey.clone(),
                source,
            })?;

        match &verb.icon_value {
            Some(icon) => {
                verb_key.set_value("Icon", icon).map_err(|source| {
                    RegistryMenuError::RegistryIo {
                        subkey: verb.verb_subkey.clone(),
                        source,
                    }
                })?;
            }
            None => match verb_key.delete_value("Icon") {
                Ok(()) => {}
                Err(err) if err.kind() == ErrorKind::NotFound => {}
                Err(source) => {
                    return Err(RegistryMenuError::RegistryIo {
                        subkey: verb.verb_subkey.clone(),
                        source,
                    });
                }
            },
        }

        let (cmd_key, _) = hkcu.create_subkey(&verb.command_subkey).map_err(|source| {
            RegistryMenuError::RegistryIo {
                subkey: verb.command_subkey.clone(),
                source,
            }
        })?;
        cmd_key
            .set_value("", &verb.command_line)
            .map_err(|source| RegistryMenuError::RegistryIo {
                subkey: verb.command_subkey.clone(),
                source,
            })?;

        installed_subkeys.push(verb.verb_subkey.clone());
        installed_subkeys.push(verb.command_subkey.clone());
    }

    for subkey in &plan.prune_subkeys {
        match hkcu.delete_subkey_all(subkey) {
            Ok(()) => {}
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(source) => {
                return Err(RegistryMenuError::RegistryIo {
                    subkey: subkey.clone(),
                    source,
                });
            }
        }
    }

    Ok(InstallOutcome { installed_subkeys })
}

#[cfg(not(windows))]
pub fn install_context_menu(
    _config: &MenuInstallConfig,
) -> Result<InstallOutcome, RegistryMenuError> {
    Err(RegistryMenuError::UnsupportedPlatform)
}

/// Removes all Explorer context-menu verbs from `HKEY_CURRENT_USER`, leaving zero residue.
#[cfg(windows)]
pub fn uninstall_context_menu(
    base_path: &RegistryBasePath,
) -> Result<UninstallOutcome, RegistryMenuError> {
    use std::io::ErrorKind;
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let mut removed_subkeys = Vec::new();
    let mut already_absent_subkeys = Vec::new();

    for subkey in uninstall_subkeys(base_path) {
        match hkcu.delete_subkey_all(&subkey) {
            Ok(()) => removed_subkeys.push(subkey),
            Err(err) if err.kind() == ErrorKind::NotFound => {
                already_absent_subkeys.push(subkey);
            }
            Err(source) => {
                return Err(RegistryMenuError::RegistryIo { subkey, source });
            }
        }
    }

    Ok(UninstallOutcome {
        removed_subkeys,
        already_absent_subkeys,
    })
}

#[cfg(not(windows))]
pub fn uninstall_context_menu(
    _base_path: &RegistryBasePath,
) -> Result<UninstallOutcome, RegistryMenuError> {
    Err(RegistryMenuError::UnsupportedPlatform)
}

#[cfg(windows)]
enum RegStringValue {
    Present(String),
    Absent,
    WrongType,
}

#[cfg(windows)]
fn read_reg_string(
    key: &winreg::RegKey,
    value_name: &str,
    subkey: &str,
) -> Result<RegStringValue, RegistryMenuError> {
    use std::io::ErrorKind;

    match key.get_value::<String, _>(value_name) {
        Ok(value) => Ok(RegStringValue::Present(value)),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(RegStringValue::Absent),
        Err(err) if err.kind() == ErrorKind::InvalidData => Ok(RegStringValue::WrongType),
        Err(source) => Err(RegistryMenuError::RegistryIo {
            subkey: subkey.to_owned(),
            source,
        }),
    }
}

#[cfg(windows)]
fn verb_matches_registry(
    hkcu: &winreg::RegKey,
    verb: &RegistryVerbSpec,
) -> Result<bool, RegistryMenuError> {
    use std::io::ErrorKind;
    use winreg::enums::KEY_READ;

    let verb_key = match hkcu.open_subkey_with_flags(&verb.verb_subkey, KEY_READ) {
        Ok(key) => key,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(false),
        Err(source) => {
            return Err(RegistryMenuError::RegistryIo {
                subkey: verb.verb_subkey.clone(),
                source,
            });
        }
    };

    if !matches!(
        read_reg_string(&verb_key, "", &verb.verb_subkey)?,
        RegStringValue::Present(actual) if actual == verb.display_label
    ) {
        return Ok(false);
    }

    let icon_matches = match (
        read_reg_string(&verb_key, "Icon", &verb.verb_subkey)?,
        verb.icon_value.as_deref(),
    ) {
        (RegStringValue::Present(actual), Some(expected)) => actual == expected,
        (RegStringValue::Absent, None) => true,
        (
            RegStringValue::Present(_) | RegStringValue::Absent | RegStringValue::WrongType,
            Some(_) | None,
        ) => false,
    };
    if !icon_matches {
        return Ok(false);
    }

    let cmd_key = match hkcu.open_subkey_with_flags(&verb.command_subkey, KEY_READ) {
        Ok(key) => key,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(false),
        Err(source) => {
            return Err(RegistryMenuError::RegistryIo {
                subkey: verb.command_subkey.clone(),
                source,
            });
        }
    };

    Ok(matches!(
        read_reg_string(&cmd_key, "", &verb.command_subkey)?,
        RegStringValue::Present(actual) if actual == verb.command_line
    ))
}

/// Inspects `HKEY_CURRENT_USER` to verify every planned verb (display label, icon, command line)
/// and ensure no stale pruned verbs remain.
#[cfg(windows)]
pub fn inspect_context_menu(
    config: &MenuInstallConfig,
) -> Result<MenuInstallStatus, RegistryMenuError> {
    use std::io::ErrorKind;
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ};

    let plan = build_context_menu_plan(config);
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);

    let mut present_subkeys = Vec::new();
    let mut missing_subkeys = Vec::new();
    let mut stale_subkeys = Vec::new();

    for verb in &plan.verbs {
        if verb_matches_registry(&hkcu, verb)? {
            present_subkeys.push(verb.verb_subkey.clone());
        } else {
            missing_subkeys.push(verb.verb_subkey.clone());
        }
    }

    for subkey in &plan.prune_subkeys {
        match hkcu.open_subkey_with_flags(subkey, KEY_READ) {
            Ok(_) => stale_subkeys.push(subkey.clone()),
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(source) => {
                return Err(RegistryMenuError::RegistryIo {
                    subkey: subkey.clone(),
                    source,
                });
            }
        }
    }

    Ok(MenuInstallStatus {
        fully_installed: missing_subkeys.is_empty() && stale_subkeys.is_empty(),
        present_subkeys,
        missing_subkeys,
        stale_subkeys,
    })
}

#[cfg(not(windows))]
pub fn inspect_context_menu(
    _config: &MenuInstallConfig,
) -> Result<MenuInstallStatus, RegistryMenuError> {
    Err(RegistryMenuError::UnsupportedPlatform)
}
