//! The `mellos` command: opens the unit that owns a path, gives a managed agent its tools,
//! sets up the Explorer menu, and makes a directory a workspace.

#![forbid(unsafe_code)]

pub mod agy_hooks;
pub mod credentials;
pub mod daemon_bootstrap;
pub mod daemon_client;
pub mod init_cmd;
pub mod map_cmd;
pub mod open_cmd;
pub mod shell_cmds;
pub mod tool_catalog;
pub mod tool_cmds;

use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};
use mellos_core::data::node::{AgentKind, AgentKindError};

use crate::agy_hooks::{AgyHookEvent, run_agy_hook, run_report_agy_state};
use crate::credentials::DaemonRuntimePaths;
use crate::daemon_bootstrap::{
    DEFAULT_BOOTSTRAP_TIMEOUT, ensure_daemon_running, probe_daemon_status, stop_daemon,
};
use crate::daemon_client::{AgentDaemonClient, AgentToolResponse};
use crate::init_cmd::{InitOptions, run_init_command};
use crate::map_cmd::{MapTool, call_map_tool, describe_map_tool};
use crate::open_cmd::{OpenCommandOutcome, OpenOptions, run_open_command};
use crate::shell_cmds::{run_shell_install, run_shell_status, run_shell_uninstall};
use crate::tool_cmds::{
    ClaudeHookContext, ToolCommand, ToolInvocation, WAIT_FOR_MESSAGES, execute_tool_invocation,
    inbox_text, parse_claude_hook_context, program_activity_invocation,
};

#[derive(Debug, Parser)]
#[command(name = "mellos", version, about = "Mellos Workstation CLI")]
pub struct Cli {
    #[command(subcommand)]
    pub command: CliCommand,
}

#[derive(Debug, Subcommand)]
pub enum CliCommand {
    /// Open the terminal of the unit that owns <path>.
    Open {
        path: PathBuf,
        #[arg(long)]
        popup: bool,
        /// Set by the Explorer right-click entry: a folder that is not a workspace yet is
        /// offered initialization, and because the console closes with the process, a run
        /// that opened nothing waits for Enter before exiting.
        #[arg(long, hide = true)]
        from_explorer: bool,
    },
    /// Print every tool of a managed agent with the JSON schema of its input.
    Tools,
    #[command(flatten)]
    Tool(ToolCommand),
    /// Read or change the maps of the unit's designs, kept in its `.mellos/pages`.
    Map {
        #[arg(value_enum)]
        tool: MapTool,
        /// A file with the tool's input as JSON; `-` reads it from the standard input.
        #[arg(long)]
        input: Option<PathBuf>,
        /// Print what the tool does and the JSON schema of its input instead of running it.
        #[arg(long, conflicts_with = "input")]
        schema: bool,
    },
    /// Install zero-admin HKCU Windows Explorer right-click menu entries.
    ShellInstall {
        /// Also register the optional `--popup` Quick Chat context-menu verb.
        #[arg(long)]
        popup: bool,
        #[arg(long)]
        base_key: Option<String>,
    },
    /// Uninstall HKCU Windows Explorer right-click menu entries.
    ShellUninstall {
        #[arg(long)]
        base_key: Option<String>,
    },
    /// Inspect whether HKCU Windows Explorer context-menu entries are installed.
    ShellStatus {
        /// Also verify the optional `--popup` Quick Chat context-menu verb.
        #[arg(long)]
        popup: bool,
        #[arg(long)]
        base_key: Option<String>,
    },
    /// Inspect or start the local loopback `mellosd` daemon.
    Daemon {
        #[command(subcommand)]
        action: DaemonAction,
    },
    /// Make a directory a workspace of one root unit.
    Init {
        path: PathBuf,
        #[arg(long)]
        name: Option<String>,
        /// The agent that runs the root unit: claude, codex, agy, or a custom agent's name.
        #[arg(long)]
        agent: String,
        #[arg(long)]
        force: bool,
    },
    /// Run by `agy`'s `--settings` title command: forwards state to `mellosd` and prints a
    /// single-line window title. Always exits 0.
    #[command(hide = true)]
    ReportAgyState,
    /// Run by `agy`'s `.agents/hooks.json` (`PreInvocation` / `Stop`): polls `mellosd` for
    /// waiting messages and prints strict camelCase hook JSON. Always exits 0.
    #[command(hide = true)]
    AgyHook {
        #[arg(value_enum)]
        event: AgyHookEvent,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum DaemonAction {
    /// Check `daemon.json` discovery and `/api/v1/health`.
    Status,
    /// Ensure `mellosd` is running, auto-spawning sibling `mellosd.exe` if needed.
    Start,
    /// Stop `mellosd` and every agent it runs, releasing the workspace directories.
    Stop,
}

fn current_cli_exe() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("mellos.exe"))
}

fn load_agent_client(paths: &DaemonRuntimePaths) -> Result<AgentDaemonClient, String> {
    let token = std::env::var("MELLOS_TOKEN").map_err(|_| {
        "MELLOS_TOKEN is not set (command requires a managed agent session)".to_owned()
    })?;
    let daemon_url = std::env::var("MELLOS_DAEMON_URL").ok();
    AgentDaemonClient::from_env_or_discovery(daemon_url.as_deref(), &token, paths)
        .map_err(|err| err.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenAttempt {
    Opened,
    Unmanaged,
    Failed,
}

/// Opens `options.path` in the desktop app, reporting the outcome on the console.
async fn open_path(
    paths: &DaemonRuntimePaths,
    cli_exe: &Path,
    options: &OpenOptions,
) -> OpenAttempt {
    if std::env::var_os("MELLOS_TOKEN").is_some() {
        eprintln!(
            "mellos open: this opens a window on the BOSS's screen and is not for agents. \
             A message starts the unit it is addressed to; use `mellos tell-subordinate` \
             or `mellos tell-superior` instead."
        );
        return OpenAttempt::Failed;
    }
    let client = match ensure_daemon_running(paths, cli_exe, DEFAULT_BOOTSTRAP_TIMEOUT).await {
        Ok(client) => client,
        Err(err) => {
            eprintln!("mellos open: {err}");
            return OpenAttempt::Failed;
        }
    };
    match run_open_command(&client, options, cli_exe).await {
        Ok(OpenCommandOutcome::UnmanagedDirectory { guidance, .. }) => {
            eprintln!("mellos open: {guidance}");
            OpenAttempt::Unmanaged
        }
        Ok(outcome) => {
            print_json(&outcome);
            OpenAttempt::Opened
        }
        Err(err) => {
            eprintln!("mellos open: {err}");
            OpenAttempt::Failed
        }
    }
}

fn init_workspace(options: &InitOptions) -> bool {
    match run_init_command(options) {
        Ok(outcome) => {
            print_json(&outcome);
            eprintln!(
                "mellos init: agents are launched with their approval prompts disabled; \
                 see the trust model section of the README before opening a unit."
            );
            true
        }
        Err(err) => {
            eprintln!("mellos init: {err}");
            false
        }
    }
}

/// Opens `path` for the Explorer entry with nothing put on screen. When there is something
/// to say or to ask (the folder is not a project yet, or opening failed), `mellos open` is
/// started in a console of its own to do it.
pub async fn open_from_explorer(path: PathBuf, popup: bool) -> bool {
    let cli_exe =
        current_cli_exe().with_file_name(format!("mellos{}", std::env::consts::EXE_SUFFIX));
    let options = OpenOptions { path, popup };
    let opened = match DaemonRuntimePaths::default_for_current_user() {
        Ok(paths) => open_path(&paths, &cli_exe, &options).await == OpenAttempt::Opened,
        Err(_) => false,
    };
    opened || open_on_console(&cli_exe, &options)
}

/// Hands off to `mellos open --from-explorer` in its own console window; returns whether the
/// console hand-off process was spawned.
fn open_on_console(cli_exe: &Path, options: &OpenOptions) -> bool {
    let mut command = std::process::Command::new(cli_exe);
    command.arg("open").arg(&options.path);
    if options.popup {
        command.arg("--popup");
    }
    command.arg("--from-explorer");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
        command.creation_flags(CREATE_NEW_CONSOLE);
    }
    command.spawn().is_ok()
}

/// Asks a yes/no question on the console; a bare Enter means yes.
fn confirm_on_console(question: &str) -> bool {
    eprint!("{question} [Y/n] ");
    let mut answer = String::new();
    if std::io::stdin().read_line(&mut answer).is_err() {
        return false;
    }
    matches!(
        answer.trim().to_ascii_lowercase().as_str(),
        "" | "y" | "yes"
    )
}

/// Parses a console answer choosing the root unit's agent: `1`/`2`/`3` for built-in agents,
/// a built-in or custom agent name validated by `AgentKind::parse`, or empty to cancel.
pub fn parse_agent_choice(raw: &str) -> Result<Option<String>, AgentKindError> {
    const BUILT_IN: [&str; 3] = ["claude", "codex", "agy"];
    let answer = raw.trim().to_ascii_lowercase();
    if answer.is_empty() {
        return Ok(None);
    }
    if let Ok(number) = answer.parse::<usize>()
        && let Some(agent) = number.checked_sub(1).and_then(|idx| BUILT_IN.get(idx))
    {
        return Ok(Some((*agent).to_owned()));
    }
    let parsed = AgentKind::parse(&answer)?;
    Ok(Some(parsed.as_str().to_owned()))
}

/// Asks which agent runs the new project's root unit; an empty answer gives up.
fn choose_agent_on_console() -> Option<String> {
    loop {
        eprint!(
            "Which agent runs this project? 1) claude  2) codex  3) agy  or custom agent name (Enter to cancel): "
        );
        let mut answer = String::new();
        if std::io::stdin().read_line(&mut answer).is_err() {
            return None;
        }
        match parse_agent_choice(&answer) {
            Ok(choice) => return choice,
            Err(err) => eprintln!("Invalid agent: {err}"),
        }
    }
}

fn print_json<T: serde::Serialize>(value: &T) {
    if let Ok(rendered) = serde_json::to_string_pretty(value) {
        println!("{rendered}");
    }
}

/// Executes a parsed `Cli` command and returns the process exit code.
#[allow(clippy::too_many_lines)]
pub async fn run_cli(cli: Cli) -> i32 {
    // Fail-open hooks invoked by `agy` must always exit 0 even when runtime env is incomplete.
    match cli.command {
        CliCommand::ReportAgyState => {
            let paths = DaemonRuntimePaths::default_for_current_user().ok();
            return run_report_agy_state(paths.as_ref()).await;
        }
        CliCommand::AgyHook { event } => {
            let paths = DaemonRuntimePaths::default_for_current_user().ok();
            return run_agy_hook(paths.as_ref(), event).await;
        }
        _ => {}
    }

    let paths = match DaemonRuntimePaths::default_for_current_user() {
        Ok(p) => p,
        Err(err) => {
            eprintln!("mellos: {err}");
            return 1;
        }
    };
    let cli_exe = current_cli_exe();

    match cli.command {
        CliCommand::ReportAgyState | CliCommand::AgyHook { .. } => unreachable!(),
        CliCommand::Open {
            path,
            popup,
            from_explorer,
        } => {
            let options = OpenOptions { path, popup };
            let mut attempt = open_path(&paths, &cli_exe, &options).await;
            if from_explorer
                && attempt == OpenAttempt::Unmanaged
                && confirm_on_console(&format!(
                    "Initialize a Mellos project in '{}'?",
                    options.path.display()
                ))
                && let Some(agent) = choose_agent_on_console()
                && init_workspace(&InitOptions {
                    path: options.path.clone(),
                    name: None,
                    agent,
                    force: false,
                })
            {
                attempt = open_path(&paths, &cli_exe, &options).await;
            }
            let opened = attempt == OpenAttempt::Opened;
            if from_explorer && !opened {
                eprintln!("Press Enter to close this window.");
                let _ = std::io::stdin().read_line(&mut String::new());
            }
            i32::from(!opened)
        }

        CliCommand::Tools => {
            print_json(&crate::tool_catalog::all_tools());
            0
        }

        CliCommand::Tool(ToolCommand::ReportProgramActivity { is }) => {
            let context = read_claude_hook_context_from_stdin();
            let invocation = program_activity_invocation(is, &context);
            run_agent_tool(&paths, &invocation).await
        }

        CliCommand::Tool(command) => run_agent_tool(&paths, &command.into()).await,

        CliCommand::Map {
            tool,
            input,
            schema,
        } => {
            let answer = if schema {
                describe_map_tool(&cli_exe, tool).map(|described| format!("{described:#}"))
            } else {
                call_map_tool(&cli_exe, tool, input.as_deref())
            };
            match answer {
                Ok(text) => {
                    println!("{text}");
                    0
                }
                Err(err) => {
                    eprintln!("mellos map: {err}");
                    1
                }
            }
        }

        CliCommand::ShellInstall { popup, base_key } => {
            match run_shell_install(&cli_exe, popup, base_key.as_deref()) {
                Ok(outcome) => {
                    print_json(&outcome);
                    0
                }
                Err(err) => {
                    eprintln!("mellos shell-install: {err}");
                    1
                }
            }
        }
        CliCommand::ShellUninstall { base_key } => match run_shell_uninstall(base_key.as_deref()) {
            Ok(outcome) => {
                print_json(&outcome);
                0
            }
            Err(err) => {
                eprintln!("mellos shell-uninstall: {err}");
                1
            }
        },
        CliCommand::ShellStatus { popup, base_key } => {
            match run_shell_status(&cli_exe, popup, base_key.as_deref()) {
                Ok(status) => {
                    print_json(&status);
                    0
                }
                Err(err) => {
                    eprintln!("mellos shell-status: {err}");
                    1
                }
            }
        }

        CliCommand::Daemon { action } => match action {
            DaemonAction::Status => {
                let report = probe_daemon_status(&paths).await;
                print_json(&report);
                match report {
                    crate::daemon_bootstrap::DaemonStatusReport::Running { .. } => 0,
                    _ => 1,
                }
            }
            DaemonAction::Start => {
                match ensure_daemon_running(&paths, &cli_exe, DEFAULT_BOOTSTRAP_TIMEOUT).await {
                    Ok(client) => {
                        let report = probe_daemon_status(&paths).await;
                        print_json(&report);
                        let _ = client.base_url();
                        0
                    }
                    Err(err) => {
                        eprintln!("mellos daemon start: {err}");
                        1
                    }
                }
            }
            DaemonAction::Stop => match stop_daemon(&paths, DEFAULT_BOOTSTRAP_TIMEOUT).await {
                Ok(true) => {
                    eprintln!("mellos daemon stop: stopped");
                    0
                }
                Ok(false) => {
                    eprintln!("mellos daemon stop: no daemon is running");
                    0
                }
                Err(err) => {
                    eprintln!("mellos daemon stop: {err}");
                    1
                }
            },
        },

        CliCommand::Init {
            path,
            name,
            agent,
            force,
        } => {
            let options = InitOptions {
                path,
                name,
                agent,
                force,
            };
            i32::from(!init_workspace(&options))
        }
    }
}

/// The exit code of a hook whose error output Claude Code gives the agent to read.
pub const CLAUDE_READS_ERROR_OUTPUT: i32 = 2;

/// Pure outcome produced by rendering an agent tool response for stdout/stderr and exit code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentToolRendered {
    pub stdout: Option<String>,
    pub stderr: Option<String>,
    pub exit_code: i32,
}

/// Renders an `AgentToolResponse` according to the tool's output & hook exit-code contract.
pub fn render_agent_tool_response(tool_name: &str, resp: &AgentToolResponse) -> AgentToolRendered {
    let default_exit = i32::from(!resp.ok);
    match tool_name {
        "inbox" => AgentToolRendered {
            stdout: Some(inbox_text(&resp.result)),
            stderr: None,
            exit_code: default_exit,
        },
        "program_activity" => AgentToolRendered {
            stdout: None,
            stderr: None,
            exit_code: default_exit,
        },
        WAIT_FOR_MESSAGES => {
            if let Some(call) = resp.result["call"].as_str() {
                AgentToolRendered {
                    stdout: None,
                    stderr: Some(call.to_owned()),
                    exit_code: CLAUDE_READS_ERROR_OUTPUT,
                }
            } else {
                AgentToolRendered {
                    stdout: None,
                    stderr: None,
                    exit_code: default_exit,
                }
            }
        }
        "compaction" => AgentToolRendered {
            stdout: resp.result["brief_change"].as_str().map(str::to_owned),
            stderr: None,
            exit_code: default_exit,
        },
        _ => AgentToolRendered {
            stdout: serde_json::to_string_pretty(resp).ok(),
            stderr: None,
            exit_code: default_exit,
        },
    }
}

fn read_claude_hook_context_from_stdin() -> ClaudeHookContext {
    use std::io::{IsTerminal, Read};

    let mut stdin = std::io::stdin();
    if stdin.is_terminal() {
        return ClaudeHookContext::default();
    }
    let mut buf = String::new();
    if stdin.read_to_string(&mut buf).is_err() {
        return ClaudeHookContext::default();
    }
    parse_claude_hook_context(&buf)
}

async fn run_agent_tool(paths: &DaemonRuntimePaths, invocation: &ToolInvocation) -> i32 {
    let client = match load_agent_client(paths) {
        Ok(c) => c,
        Err(msg) => {
            eprintln!("mellos {}: {msg}", invocation.tool_name);
            return 1;
        }
    };
    match execute_tool_invocation(&client, invocation).await {
        Ok(resp) => {
            let rendered = render_agent_tool_response(invocation.tool_name, &resp);
            if let Some(out) = rendered.stdout {
                println!("{out}");
            }
            if let Some(err) = rendered.stderr {
                eprintln!("{err}");
            }
            rendered.exit_code
        }
        Err(err) => {
            eprintln!("mellos {}: {err}", invocation.tool_name);
            1
        }
    }
}
