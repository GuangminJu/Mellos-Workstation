//! Mellos Workstation single-binary CLI (`mellos`):
//! - Right-click / IDE open router & direct binary WS terminal attach
//! - Zero-pollution agent hook bridge (`agy`, `codex`, `claude`, `generic`)
//! - JSON-RPC 2.0 stdio MCP server exposing all 12+1 isomorphic governance tools
//! - Typed CLI subcommands for every governance tool, Windows Explorer HKCU shell setup, and workspace init

#![forbid(unsafe_code)]

pub mod attach_cmd;
pub mod credentials;
pub mod daemon_bootstrap;
pub mod daemon_client;
pub mod hook_cmd;
pub mod init_cmd;
pub mod mcp_catalog;
pub mod mcp_server;
pub mod open_cmd;
pub mod shell_cmds;
pub mod tool_cmds;

use std::io::{self, Read};
use std::path::PathBuf;

use clap::{Parser, Subcommand};
use mellos_pty::protocol::PtyId;

use crate::attach_cmd::attach_pty;
use crate::credentials::DaemonRuntimePaths;
use crate::daemon_bootstrap::{
    DEFAULT_BOOTSTRAP_TIMEOUT, ensure_daemon_running, probe_daemon_status,
};
use crate::daemon_client::AgentDaemonClient;
use crate::hook_cmd::run_hook_command;
use crate::init_cmd::{InitOptions, run_init_command};
use crate::mcp_server::run_mcp_stdio_loop;
use crate::open_cmd::{OpenOptions, run_open_command};
use crate::shell_cmds::{
    IdeTarget, run_ide_snippet, run_shell_install, run_shell_status, run_shell_uninstall,
};
use crate::tool_cmds::{
    DirAction, OrderAction, StatusAction, ThoughtAction, ToolInvocation, WaiverAction,
    execute_tool_invocation,
};

#[derive(Debug, Parser)]
#[command(
    name = "mellos",
    version,
    about = "Mellos Workstation CLI: right-click attach, hook bridge, MCP server, and governance tools"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: CliCommand,
}

#[derive(Debug, Subcommand)]
pub enum CliCommand {
    /// Open or attach to the live directory agent governing <path>.
    Open {
        path: PathBuf,
        #[arg(long)]
        popup: bool,
        #[arg(long)]
        terminal: bool,
        #[arg(long)]
        agent: Option<String>,
    },
    /// Attach the local terminal directly to a live PTY session over binary WebSocket.
    Attach { pty_id: String },
    /// Native agent hook bridge (zero-pollution fast allow when MELLOS_TOKEN is absent).
    Hook {
        #[arg(long)]
        agent: String,
        #[arg(long)]
        event: Option<String>,
    },
    /// Run the stdio JSON-RPC 2.0 MCP server exposing all 13 governance tools.
    Mcp,
    /// Invoke any governance tool directly by canonical name and JSON payload.
    Tool {
        name: String,
        #[arg(long = "json", default_value = "{}")]
        json_payload: String,
    },
    /// Share or resolve thoughts (pulse signals).
    Thought {
        #[command(subcommand)]
        action: ThoughtAction,
    },
    /// Report node runtime status.
    Status {
        #[command(subcommand)]
        action: StatusAction,
    },
    /// Manager directory lifecycle governance commands.
    Dir {
        #[command(subcommand)]
        action: DirAction,
    },
    /// Work order lifecycle commands.
    Order {
        #[command(subcommand)]
        action: OrderAction,
    },
    /// Rule waiver commands.
    Waiver {
        #[command(subcommand)]
        action: WaiverAction,
    },
    /// Inspect directory organization topology and active alerts.
    Topology {
        #[arg(long, default_value = "full")]
        scope: String,
    },
    /// Run serialized singleflight build/test with compiler error attribution.
    Build {
        #[arg(long, default_value = "build_and_test")]
        kind: String,
        #[arg(long, default_value_t = false)]
        no_wait: bool,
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
    /// Print copyable IDE external-tool configuration calling `mellos open "<dir>" --popup`.
    IdeSnippet {
        #[arg(value_enum)]
        ide: IdeTarget,
    },
    /// Inspect or start the local loopback `mellosd` daemon.
    Daemon {
        #[command(subcommand)]
        action: DaemonAction,
    },
    /// Initialize minimal valid `.mellos/` governance files in a repository root.
    Init {
        path: PathBuf,
        #[arg(long)]
        name: Option<String>,
        #[arg(long, default_value = "agy")]
        agent: String,
        #[arg(long, default_value = "single_worktree")]
        git_mode: String,
        #[arg(long)]
        force: bool,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum DaemonAction {
    /// Check `daemon.json` discovery and `/api/v1/health`.
    Status,
    /// Ensure `mellosd` is running, auto-spawning sibling `mellosd.exe` if needed.
    Start,
}

fn current_cli_exe() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("mellos.exe"))
}

fn load_agent_client(paths: &DaemonRuntimePaths) -> Result<AgentDaemonClient, String> {
    let token = std::env::var("MELLOS_TOKEN")
        .map_err(|_| "MELLOS_TOKEN is not set (command requires a managed agent session)".to_owned())?;
    let daemon_url = std::env::var("MELLOS_DAEMON_URL").ok();
    AgentDaemonClient::from_env_or_discovery(daemon_url.as_deref(), &token, paths)
        .map_err(|err| err.to_string())
}

fn print_json<T: serde::Serialize>(value: &T) {
    if let Ok(rendered) = serde_json::to_string_pretty(value) {
        println!("{rendered}");
    }
}

/// Executes a parsed `Cli` command and returns the process exit code (preserving exit code 2 for hooks).
#[allow(clippy::too_many_lines)]
pub async fn run_cli(cli: Cli) -> i32 {
    let paths = match DaemonRuntimePaths::default_for_current_user() {
        Ok(p) => p,
        Err(err) => {
            eprintln!("mellos: {err}");
            return 1;
        }
    };
    let cli_exe = current_cli_exe();

    match cli.command {
        CliCommand::Hook { agent, event } => {
            let token_env = std::env::var("MELLOS_TOKEN").ok();
            // Fast path: skip reading stdin entirely on bare runs when MELLOS_TOKEN is absent.
            let stdin_raw = if token_env.as_deref().is_some_and(|v| !v.trim().is_empty()) {
                let mut buf = String::new();
                let _ = io::stdin().read_to_string(&mut buf);
                buf
            } else {
                String::new()
            };
            let daemon_url = std::env::var("MELLOS_DAEMON_URL").ok();
            let rendered = run_hook_command(
                &agent,
                event.as_deref(),
                &stdin_raw,
                token_env.as_deref(),
                daemon_url.as_deref(),
                &paths,
            )
            .await;
            if !rendered.stdout.is_empty() {
                println!("{}", rendered.stdout);
            }
            if !rendered.stderr.is_empty() {
                eprintln!("{}", rendered.stderr);
            }
            rendered.exit_code
        }

        CliCommand::Open {
            path,
            popup,
            terminal,
            agent,
        } => {
            let client =
                match ensure_daemon_running(&paths, &cli_exe, DEFAULT_BOOTSTRAP_TIMEOUT).await {
                    Ok(c) => c,
                    Err(err) => {
                        eprintln!("mellos open: {err}");
                        return 1;
                    }
                };
            let options = OpenOptions {
                path,
                popup,
                terminal,
                agent,
            };
            match run_open_command(&client, &options, &cli_exe).await {
                Ok(outcome) => {
                    print_json(&outcome);
                    0
                }
                Err(err) => {
                    eprintln!("mellos open: {err}");
                    1
                }
            }
        }

        CliCommand::Attach { pty_id } => {
            let parsed_id = match PtyId::parse(&pty_id) {
                Ok(id) => id,
                Err(err) => {
                    eprintln!("mellos attach: invalid pty_id: {err}");
                    return 1;
                }
            };
            let client =
                match ensure_daemon_running(&paths, &cli_exe, DEFAULT_BOOTSTRAP_TIMEOUT).await {
                    Ok(c) => c,
                    Err(err) => {
                        eprintln!("mellos attach: {err}");
                        return 1;
                    }
                };
            match attach_pty(&client, &parsed_id).await {
                Ok(outcome) => outcome.exit_code.unwrap_or(0),
                Err(err) => {
                    eprintln!("mellos attach: {err}");
                    1
                }
            }
        }

        CliCommand::Mcp => {
            let client = match load_agent_client(&paths) {
                Ok(c) => c,
                Err(msg) => {
                    eprintln!("mellos mcp: {msg}");
                    return 1;
                }
            };
            let stdin = tokio::io::BufReader::new(tokio::io::stdin());
            let stdout = tokio::io::stdout();
            match run_mcp_stdio_loop(stdin, stdout, &client).await {
                Ok(()) => 0,
                Err(err) => {
                    eprintln!("mellos mcp: {err}");
                    1
                }
            }
        }

        CliCommand::Tool { name, json_payload } => {
            run_agent_tool(&paths, ToolInvocation::raw_tool(&name, &json_payload)).await
        }
        CliCommand::Thought { action } => {
            run_agent_tool(&paths, ToolInvocation::from_thought(action)).await
        }
        CliCommand::Status { action } => {
            run_agent_tool(&paths, Ok(ToolInvocation::from_status(action))).await
        }
        CliCommand::Dir { action } => {
            run_agent_tool(&paths, ToolInvocation::from_dir(action)).await
        }
        CliCommand::Order { action } => {
            run_agent_tool(&paths, ToolInvocation::from_order(action)).await
        }
        CliCommand::Waiver { action } => {
            run_agent_tool(&paths, Ok(ToolInvocation::from_waiver(action))).await
        }
        CliCommand::Topology { scope } => {
            run_agent_tool(&paths, Ok(ToolInvocation::topology(&scope))).await
        }
        CliCommand::Build { kind, no_wait } => {
            run_agent_tool(&paths, Ok(ToolInvocation::build(&kind, !no_wait))).await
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
        CliCommand::ShellUninstall { base_key } => {
            match run_shell_uninstall(base_key.as_deref()) {
                Ok(outcome) => {
                    print_json(&outcome);
                    0
                }
                Err(err) => {
                    eprintln!("mellos shell-uninstall: {err}");
                    1
                }
            }
        }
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
        CliCommand::IdeSnippet { ide } => match run_ide_snippet(&cli_exe, ide) {
            Ok(snippets) => {
                for snippet in snippets {
                    println!("=== {} ({}) ===", snippet.title, snippet.target_file_hint);
                    println!("{}\n", snippet.content);
                }
                0
            }
            Err(err) => {
                eprintln!("mellos ide-snippet: {err}");
                1
            }
        },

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
        },

        CliCommand::Init {
            path,
            name,
            agent,
            git_mode,
            force,
        } => {
            let options = InitOptions {
                path,
                name,
                agent,
                git_mode,
                force,
            };
            match run_init_command(&options) {
                Ok(outcome) => {
                    print_json(&outcome);
                    0
                }
                Err(err) => {
                    eprintln!("mellos init: {err}");
                    1
                }
            }
        }
    }
}

async fn run_agent_tool(
    paths: &DaemonRuntimePaths,
    invocation: Result<ToolInvocation, crate::tool_cmds::ToolCommandError>,
) -> i32 {
    let invocation = match invocation {
        Ok(inv) => inv,
        Err(err) => {
            eprintln!("mellos tool: {err}");
            return 1;
        }
    };
    let client = match load_agent_client(paths) {
        Ok(c) => c,
        Err(msg) => {
            eprintln!("mellos tool: {msg}");
            return 1;
        }
    };
    match execute_tool_invocation(&client, &invocation).await {
        Ok(resp) => {
            print_json(&resp);
            i32::from(!resp.ok)
        }
        Err(err) => {
            eprintln!("mellos tool: {err}");
            1
        }
    }
}
