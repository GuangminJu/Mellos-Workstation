//! Starting the programs of a unit's agent from its launch plan, and telling the agent its
//! opening messages.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mellos_adapters::adapter::{LaunchSpec, TerminalLaunch};
use mellos_adapters::codex::CodexAppServerLaunch;
use mellos_adapters::transcripts::StructuredReply;
use mellos_core::data::identity::{Envelope, Sender};
use mellos_core::data::paths::RelDirPath;
use mellos_core::data::text::NonEmptyText;
use mellos_core::data::timestamp::TimestampMs;
use mellos_pty::session::PtySession;
use mellos_pty::spawn::{SecretEnvEntry, SpawnSpec};
use mellos_store::inbox::InboxSeq;
use sha2::{Digest, Sha256};

use crate::codex_delivery::CodexPrograms;
use crate::codex_private_index;
use crate::codex_thread::{CodexThread, CodexThreadError, SERVER_READY_LATEST, server_address};
use crate::id_gen::{encode_hex_lower, generate_secret_hex_256};
use crate::orchestrator::Orchestrator;
use crate::runtime_files::DAEMON_PRIVATE_ENV;
use crate::session_lifecycle::WakeNodeRequest;
use crate::terminal_delivery::{StartedTerminal, TerminalDeliveryStatus};
use crate::unit_conversation::UnitConversation;
use crate::waiting_messages::QueuedMessage;

/// What a starting agent is told first.
pub(crate) struct OpeningMessages {
    pub brief: QueuedMessage,
    /// What the BOSS asked for when the BOSS started the agent with a prompt or from a directory.
    pub from_boss: Option<Envelope>,
}

/// A unit's agent, started: the terminal the BOSS sees it in, with its mailbox open.
pub(crate) struct StartedAgent {
    pub terminal: Arc<PtySession>,
    /// Nothing is typed until someone has confirmed that the program is past its start-up screens.
    pub awaits_start: bool,
}

impl Orchestrator {
    /// Runs the agent in a terminal, once no other start stands in its way.
    pub(crate) async fn start_in_terminal(
        &self,
        launch: &TerminalLaunch,
        brief_to_tell: Option<QueuedMessage>,
        on_status_change: impl Fn(TerminalDeliveryStatus) + Send + Sync + 'static,
    ) -> Result<StartedAgent, String> {
        let mut shutdown = self.subscribe_shutdown();
        if self.is_stopping() {
            return Err("mellosd is stopping".to_owned());
        }
        let start_turn = if launch.starts_alone {
            tokio::select! {
                turn = self.start_order.alone() => Some(turn),
                _ = shutdown.wait_for(|&stopped| stopped) => {
                    return Err("mellosd is stopping".to_owned());
                }
            }
        } else {
            None
        };
        if self.is_stopping() {
            return Err("mellosd is stopping".to_owned());
        }
        let terminal = self
            .pty_registry
            .spawn_session(&build_spawn_spec(&launch.spec, &self.mellos_bin)?)
            .map_err(|err| err.to_string())?;
        if self.is_stopping() {
            let _ = self.pty_registry.shutdown_session(terminal.id());
            return Err("mellosd is stopping".to_owned());
        }
        // A message typed into a choice screen in front of the prompt answers that screen.
        let awaits_start = !launch.starts_at_prompt;
        self.terminal_mailboxes.open(
            StartedTerminal {
                session: Arc::clone(&terminal),
                call_path: launch.call_path,
                awaits_boss_key: awaits_start,
                start_turn,
                first: brief_to_tell,
            },
            on_status_change,
        );
        Ok(StartedAgent {
            terminal,
            awaits_start,
        })
    }

    /// Starts a Codex app server for the unit, opens the unit's conversation on it with the
    /// brief, and runs Codex in a terminal attached to that thread. Codex shows a thread only once
    /// something has been said in it, and nothing said to the server waits for a screen of
    /// the terminal, so the brief is said before the terminal exists.
    pub(crate) async fn start_behind_codex_server(
        &self,
        launch: CodexAppServerLaunch,
        conversation: UnitConversation,
        brief: QueuedMessage,
        on_said: impl Fn(InboxSeq) + Send + Sync + 'static,
        on_reply: impl Fn(StructuredReply) + Send + Sync + 'static,
        on_status_change: impl Fn(TerminalDeliveryStatus) + Send + Sync + 'static,
    ) -> Result<StartedAgent, String> {
        let mut shutdown = self.subscribe_shutdown();
        if self.is_stopping() {
            return Err("mellosd is stopping".to_owned());
        }
        if let Some(index) = launch.private_index() {
            let _building = tokio::select! {
                guard = self.building_codex_index.lock() => guard,
                _ = shutdown.wait_for(|&stopped| stopped) => {
                    return Err("mellosd is stopping".to_owned());
                }
            };
            codex_private_index::ensure_built(
                index,
                &self.mellos_bin,
                &self.auxiliary_ptys,
                shutdown.clone(),
            )
            .await?;
        }
        if self.is_stopping() {
            return Err("mellosd is stopping".to_owned());
        }
        let token = generate_secret_hex_256().map_err(|err| err.to_string())?;
        let token_sha256_hex = encode_hex_lower(&Sha256::digest(token.as_bytes()));
        let (server_spec, terminal_launch) = launch
            .secured_with(&token, &token_sha256_hex)
            .map_err(|err| err.to_string())?;
        let server = self
            .auxiliary_ptys
            .spawn_session(&build_spawn_spec(&server_spec, &self.mellos_bin)?)
            .map_err(|err| err.to_string())?;
        if self.is_stopping() {
            if self.auxiliary_ptys.shutdown_session(server.id()).is_err() {
                let _ = server.shutdown();
            }
            return Err("mellosd is stopping".to_owned());
        }

        let opened = tokio::select! {
            res = async {
                let address = server_address(&server, SERVER_READY_LATEST).await?;
                let mut thread = CodexThread::open(&address, &token, conversation).await?;
                thread.say(&brief.rendered, |_| {}).await?;
                Ok::<_, CodexThreadError>((address, thread))
            } => res.map_err(|err| err.to_string()),
            _ = shutdown.wait_for(|&stopped| stopped) => Err("mellosd is stopping".to_owned()),
        };
        let terminal = opened.and_then(|(address, thread)| {
            if self.is_stopping() {
                return Err("mellosd is stopping".to_owned());
            }
            let spec = terminal_launch.showing(&address, thread.id());
            let terminal = self
                .pty_registry
                .spawn_session(&build_spawn_spec(&spec, &self.mellos_bin)?)
                .map_err(|err| err.to_string())?;
            if self.is_stopping() {
                let _ = self.pty_registry.shutdown_session(terminal.id());
                return Err("mellosd is stopping".to_owned());
            }
            Ok((terminal, thread))
        });
        let (terminal, thread) = match terminal {
            Ok(started) => started,
            Err(reason) => {
                if self.auxiliary_ptys.shutdown_session(server.id()).is_err() {
                    let _ = server.shutdown();
                }
                return Err(reason);
            }
        };
        self.terminal_mailboxes.open_for_codex_thread(
            CodexPrograms {
                terminal: Arc::clone(&terminal),
                server,
                auxiliary_ptys: Arc::clone(&self.auxiliary_ptys),
            },
            thread,
            on_said,
            on_reply,
            on_status_change,
        );
        Ok(StartedAgent {
            terminal,
            awaits_start: false,
        })
    }
}

/// The search path for an agent's shell: the daemon's own, led by the directory holding
/// `mellos`, so the bare command `mellos` runs wherever the agent learned of it. `None` when
/// `mellos_bin` names no directory.
fn search_path_with_mellos(mellos_bin: &Path, inherited: Option<OsString>) -> Option<String> {
    let dir = mellos_bin.parent().filter(|dir| dir.is_absolute())?;
    let rest = inherited.unwrap_or_default();
    let joined = std::env::join_paths(
        std::iter::once(dir.to_path_buf()).chain(std::env::split_paths(&rest)),
    )
    .ok()?;
    joined.into_string().ok()
}

pub(crate) fn build_spawn_spec(
    launch: &LaunchSpec,
    mellos_bin: &Path,
) -> Result<SpawnSpec, String> {
    let mut spawn_spec = SpawnSpec::new(&launch.program.display().to_string())
        .map_err(|err| format!("invalid program: {err}"))?
        .with_args(launch.args.clone())
        .with_cwd(PathBuf::from(&launch.working_dir));
    for key in DAEMON_PRIVATE_ENV {
        spawn_spec = spawn_spec.without_inherited_env(key);
    }
    if let Some(path) = search_path_with_mellos(mellos_bin, std::env::var_os("PATH")) {
        spawn_spec = spawn_spec.with_env("PATH", path);
    }
    for (k, v) in &launch.env {
        spawn_spec = spawn_spec.with_env(k.clone(), v.clone());
    }
    for secret in &launch.secret_env {
        let entry = SecretEnvEntry::parse(secret.key(), secret.expose_for_process_spawn())
            .map_err(|err| format!("invalid secret environment: {err}"))?;
        spawn_spec = spawn_spec.with_secret_env(entry);
    }
    Ok(spawn_spec)
}

impl OpeningMessages {
    pub(crate) fn of(
        brief: NonEmptyText,
        req: &WakeNodeRequest,
        focus_path: Option<RelDirPath>,
        image_paths: Vec<NonEmptyText>,
        now: TimestampMs,
    ) -> Self {
        let from_boss = req
            .initial_prompt
            .as_deref()
            .and_then(|prompt| NonEmptyText::parse(prompt).ok())
            .or_else(|| {
                focus_path.as_ref().map(|path| {
                    NonEmptyText::parse(&format!("I opened this terminal from `{path}`."))
                        .expect("non-empty literal")
                })
            })
            .map(|body| Envelope {
                sender: Sender::Boss {
                    clicked_path: focus_path,
                },
                body,
                image_attachments: image_paths,
                created_at: now,
            });
        Self {
            brief: QueuedMessage::for_this_run(&Envelope {
                sender: Sender::Mellos,
                body: brief,
                image_attachments: Vec::new(),
                created_at: now,
            }),
            from_boss,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_starting_agent_gets_the_brief_and_then_what_the_boss_asked() {
        let brief = || NonEmptyText::parse("# Mellos session brief").expect("brief");
        let now = TimestampMs::from_epoch_ms(1_700_000_000_000);

        let brief_only =
            OpeningMessages::of(brief(), &WakeNodeRequest::default(), None, Vec::new(), now);
        assert!(brief_only.brief.rendered.contains("FROM: MELLOS"));
        assert_eq!(brief_only.from_boss, None);

        let from_a_directory = OpeningMessages::of(
            brief(),
            &WakeNodeRequest::default(),
            Some(RelDirPath::parse("Source/Combat").expect("dir")),
            Vec::new(),
            now,
        );
        assert!(
            from_a_directory
                .from_boss
                .expect("a message")
                .format_rendered()
                .contains("FROM: BOSS | PATH: Source/Combat")
        );

        let with_a_prompt = OpeningMessages::of(
            brief(),
            &WakeNodeRequest {
                initial_prompt: Some("Fix the build".to_owned()),
                ..WakeNodeRequest::default()
            },
            None,
            Vec::new(),
            now,
        );
        assert!(
            with_a_prompt
                .from_boss
                .expect("a message")
                .format_rendered()
                .contains("Fix the build")
        );
    }
}
