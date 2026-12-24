use std::path::{Path, PathBuf};

use mellos_win_shell::registry_menu::{
    ExecutablePath, InstallOutcome, MenuInstallConfig, MenuInstallStatus, RegistryBasePath,
    RegistryMenuError, ShellConfigError, UninstallOutcome, inspect_context_menu,
    install_context_menu, uninstall_context_menu,
};
use thiserror::Error;

use crate::open_cmd::find_sibling_desktop_binary;

#[derive(Debug, Error)]
pub enum ShellCmdError {
    #[error("invalid shell configuration: {0}")]
    InvalidConfig(#[from] ShellConfigError),
    #[error("Windows shell registry error: {0}")]
    Registry(#[from] RegistryMenuError),
    #[error("'{}', the program the Explorer entry runs, is not there", path.display())]
    OpenerNotFound { path: PathBuf },
}

fn resolve_base_path(override_base: Option<&str>) -> Result<RegistryBasePath, ShellCmdError> {
    match override_base {
        Some(raw) => Ok(RegistryBasePath::parse(raw)?),
        None => Ok(RegistryBasePath::hkcu_classes()),
    }
}

/// The program the Explorer entry runs. Explorer gives a console program a console window
/// before it has run a line, so the entry runs a program that is not one.
fn explorer_opener_beside(cli_exe: &Path) -> PathBuf {
    cli_exe.with_file_name(format!("mellos-open{}", std::env::consts::EXE_SUFFIX))
}

fn build_menu_config(
    cli_exe: &Path,
    include_popup: bool,
    override_base: Option<&str>,
) -> Result<MenuInstallConfig, ShellCmdError> {
    let executable = ExecutablePath::parse(&explorer_opener_beside(cli_exe))?;
    let base_path = resolve_base_path(override_base)?;
    let icon_path = find_sibling_desktop_binary(cli_exe)
        .map(|path| ExecutablePath::parse(&path))
        .transpose()?;
    Ok(MenuInstallConfig::for_current_user(executable)
        .with_base_path(base_path)
        .with_popup_entry(include_popup)
        .with_icon_path(icon_path))
}

pub fn run_shell_install(
    cli_exe: &Path,
    include_popup: bool,
    override_base: Option<&str>,
) -> Result<InstallOutcome, ShellCmdError> {
    let opener = explorer_opener_beside(cli_exe);
    if !opener.is_file() {
        return Err(ShellCmdError::OpenerNotFound { path: opener });
    }
    let config = build_menu_config(cli_exe, include_popup, override_base)?;
    Ok(install_context_menu(&config)?)
}

pub fn run_shell_uninstall(override_base: Option<&str>) -> Result<UninstallOutcome, ShellCmdError> {
    let base_path = resolve_base_path(override_base)?;
    Ok(uninstall_context_menu(&base_path)?)
}

pub fn run_shell_status(
    cli_exe: &Path,
    include_popup: bool,
    override_base: Option<&str>,
) -> Result<MenuInstallStatus, ShellCmdError> {
    let config = build_menu_config(cli_exe, include_popup, override_base)?;
    Ok(inspect_context_menu(&config)?)
}
