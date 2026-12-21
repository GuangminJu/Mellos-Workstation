use std::path::{Path, PathBuf};

use clap::ValueEnum;
use mellos_win_shell::ide_snippets::{
    IdeSnippet, generate_all_ide_snippets, generate_rider_snippet, generate_visual_studio_snippet,
    generate_vscode_snippet,
};
use mellos_win_shell::registry_menu::{
    ExecutablePath, InstallOutcome, MenuInstallConfig, MenuInstallStatus, RegistryBasePath,
    RegistryMenuError, ShellConfigError, UninstallOutcome, inspect_context_menu,
    install_context_menu, uninstall_context_menu,
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ShellCmdError {
    #[error("invalid shell configuration: {0}")]
    InvalidConfig(#[from] ShellConfigError),
    #[error("Windows shell registry error: {0}")]
    Registry(#[from] RegistryMenuError),
    #[error("'{}', the program the Explorer entry runs, is not there", path.display())]
    OpenerNotFound { path: PathBuf },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum IdeTarget {
    Vscode,
    Rider,
    Vs,
    All,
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

pub fn run_shell_install(
    cli_exe: &Path,
    include_popup: bool,
    override_base: Option<&str>,
) -> Result<InstallOutcome, ShellCmdError> {
    let opener = explorer_opener_beside(cli_exe);
    if !opener.is_file() {
        return Err(ShellCmdError::OpenerNotFound { path: opener });
    }
    let executable = ExecutablePath::parse(&opener)?;
    let base_path = resolve_base_path(override_base)?;
    let config = MenuInstallConfig::for_current_user(executable)
        .with_base_path(base_path)
        .with_popup_entry(include_popup);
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
    let executable = ExecutablePath::parse(&explorer_opener_beside(cli_exe))?;
    let base_path = resolve_base_path(override_base)?;
    let config = MenuInstallConfig::for_current_user(executable)
        .with_base_path(base_path)
        .with_popup_entry(include_popup);
    Ok(inspect_context_menu(&config)?)
}

pub fn run_ide_snippet(
    cli_exe: &Path,
    target: IdeTarget,
) -> Result<Vec<IdeSnippet>, ShellCmdError> {
    let executable = ExecutablePath::parse(cli_exe)?;
    let snippets = match target {
        IdeTarget::Vscode => vec![generate_vscode_snippet(&executable)],
        IdeTarget::Rider => vec![generate_rider_snippet(&executable)],
        IdeTarget::Vs => vec![generate_visual_studio_snippet(&executable)],
        IdeTarget::All => generate_all_ide_snippets(&executable),
    };
    Ok(snippets)
}
