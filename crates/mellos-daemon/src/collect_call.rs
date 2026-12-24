//! Calling an agent in a terminal to collect its messages, by the path its program has for it.

use std::time::{Duration, Instant};

use mellos_adapters::adapter::{CallPath, InputReadiness, MidTurnDelivery};
use mellos_core::data::runtime::ProgramActivity;
use mellos_pty::input_injection::{SUBMIT, TerminalInputState, encode_pasted_message};
use mellos_pty::program_status::ProgramStatus;
use mellos_pty::protocol::PtyDimensions;
use mellos_pty::screen_text::TerminalScreen;
use mellos_pty::session::{PtySession, PtySessionError};
use tokio::sync::oneshot;

use crate::waiting_messages::WaitingMessages;

/// What an agent is told when messages wait for it. It says everything the agent needs, because
/// an agent whose brief is among those messages has not read the brief yet.
pub(crate) const COLLECT_CALL: &str = "[MELLOS] Messages are waiting for you. Run `mellos inbox` in your shell now and act on what it prints.";

/// Enter is written once the program has drawn the paste and then drawn nothing for this
/// long. On Windows Codex receives a paste as single key presses and reads an Enter that
/// follows them within 120 ms, by its own clock, as a line break of the paste. Measured on a
/// 5000-character message: it draws the first few characters after 0.1 s, draws nothing for
/// the next 0.5 s while it takes the rest in, then draws the paste.
const PASTE_LANDED: Duration = Duration::from_millis(1500);
/// A program that is working redraws without pause, so its drawing never stops; it is given
/// this long to take the paste in.
const PASTE_LANDED_LATEST: Duration = Duration::from_secs(3);

pub(crate) enum CollectCall {
    Typed(Box<TypedCall>),
    /// The program's command that waits to be answered. With none there the call waits for the
    /// next one: the program starts one at the end of every turn.
    Waiter(Option<oneshot::Sender<()>>),
}

pub(crate) struct TypedCall {
    readiness: InputReadiness,
    mid_turn: MidTurnDelivery,
    /// Kept when `readiness.needs_screen()` is true, for a program that drops what is typed while
    /// it loads.
    screen: Option<TerminalScreen>,
    /// The call has been pasted and its Enter is still to be written.
    awaits_submit: Option<Instant>,
}

impl CollectCall {
    pub(crate) fn by(path: CallPath, dimensions: PtyDimensions) -> Self {
        match path {
            CallPath::Typed {
                readiness,
                mid_turn,
            } => Self::Typed(Box::new(TypedCall {
                readiness,
                mid_turn,
                screen: readiness
                    .needs_screen()
                    .then(|| TerminalScreen::new(dimensions)),
                awaits_submit: None,
            })),
            CallPath::Waiter => Self::Waiter(None),
        }
    }

    /// Whether this call path tracks the terminal screen to judge input readiness.
    #[must_use]
    pub(crate) const fn needs_screen(&self) -> bool {
        match self {
            Self::Typed(typed) => typed.readiness.needs_screen(),
            Self::Waiter(_) => false,
        }
    }

    /// Whether the program's input line is ready to accept typed text (always `true` when no
    /// screen check is required).
    #[must_use]
    pub(crate) fn is_input_ready(&self) -> bool {
        match self {
            Self::Typed(typed) => typed.screen_is_ready(),
            Self::Waiter(_) => true,
        }
    }

    pub(crate) fn observe_output(&mut self, output: &[u8], dimensions: PtyDimensions) {
        if let Self::Typed(typed) = self
            && let Some(screen) = &mut typed.screen
        {
            screen.observe_output(output, dimensions);
        }
    }

    /// Takes the command that waits in place of an earlier one, which thereby ends. A program
    /// that is called by typing has none.
    pub(crate) fn take_waiter(&mut self, waiter: oneshot::Sender<()>) {
        if let Self::Waiter(current) = self {
            *current = Some(waiter);
        }
    }

    /// Takes the next step of giving the call when one is due. Fails when the terminal is gone.
    pub(crate) fn give(
        &mut self,
        session: &PtySession,
        state: &mut TerminalInputState,
        program_status: ProgramStatus,
        activity: Option<ProgramActivity>,
        waiting: &mut WaitingMessages,
        now: Instant,
    ) -> Result<(), PtySessionError> {
        match self {
            Self::Typed(typed) => {
                typed.give(session, state, program_status, activity, waiting, now)
            }
            Self::Waiter(waiter) => {
                // Sending fails when the command has ended without an answer.
                if waiting.call_due()
                    && let Some(waiter) = waiter.take()
                    && waiter.send(()).is_ok()
                {
                    waiting.record_call();
                }
                Ok(())
            }
        }
    }
}

impl TypedCall {
    fn give(
        &mut self,
        session: &PtySession,
        state: &mut TerminalInputState,
        program_status: ProgramStatus,
        activity: Option<ProgramActivity>,
        waiting: &mut WaitingMessages,
        now: Instant,
    ) -> Result<(), PtySessionError> {
        if let Some(pasted_at) = self.awaits_submit {
            let landed = state.drew_after(pasted_at)
                && (state.accepts_message(now, PASTE_LANDED)
                    || now.duration_since(pasted_at) >= PASTE_LANDED_LATEST);
            if landed
                && self.takes_input(state, program_status, activity)
                && written(session.write_program_input(SUBMIT.to_vec()))?
            {
                self.awaits_submit = None;
                state.observe_input(now);
            }
        } else if waiting.call_due()
            && self.takes_input(state, program_status, activity)
            && written(session.write_program_input(encode_pasted_message(COLLECT_CALL)))?
        {
            waiting.record_call();
            self.awaits_submit = Some(now);
            state.observe_input(now);
        }
        Ok(())
    }

    fn screen_is_ready(&self) -> bool {
        self.screen
            .as_ref()
            .is_none_or(|screen| self.readiness.is_ready(&screen.rows(), screen.cursor_row()))
    }

    fn takes_input(
        &self,
        state: &TerminalInputState,
        program_status: ProgramStatus,
        activity: Option<ProgramActivity>,
    ) -> bool {
        if !state.takes_typed_message(program_status) || !self.screen_is_ready() {
            return false;
        }
        match self.mid_turn {
            MidTurnDelivery::Typed => true,
            // When hooks handle mid-turn delivery, never paste into the terminal while the
            // program is working (or starting up before its first idle); only wake an idle
            // prompt (or one resting after a failed turn when a brand-new message arrives).
            MidTurnDelivery::Hooks => {
                matches!(
                    activity,
                    Some(ProgramActivity::AtInput | ProgramActivity::Failed)
                )
            }
        }
    }
}

/// Whether the terminal took the input; a full queue takes it on a later try.
fn written(result: Result<(), PtySessionError>) -> Result<bool, PtySessionError> {
    match result {
        Ok(()) => Ok(true),
        Err(PtySessionError::WriteQueueFull) => Ok(false),
        Err(gone) => Err(gone),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hooks_mid_turn_forbids_pasting_while_working_and_allows_idle() {
        let dims = PtyDimensions::default();
        let call = CollectCall::by(
            CallPath::Typed {
                readiness: InputReadiness::Immediate,
                mid_turn: MidTurnDelivery::Hooks,
            },
            dims,
        );
        let CollectCall::Typed(typed) = call else {
            panic!("expected TypedCall");
        };
        let mut input_state = TerminalInputState::new(Instant::now());
        input_state.observe_output(b"\x1b[?2004h", Instant::now());

        assert!(!typed.takes_input(&input_state, ProgramStatus::Unreported, None));
        assert!(!typed.takes_input(
            &input_state,
            ProgramStatus::Unreported,
            Some(ProgramActivity::Working)
        ));
        assert!(!typed.takes_input(
            &input_state,
            ProgramStatus::Unreported,
            Some(ProgramActivity::Blocked)
        ));
        assert!(typed.takes_input(
            &input_state,
            ProgramStatus::Unreported,
            Some(ProgramActivity::AtInput)
        ));
        assert!(typed.takes_input(
            &input_state,
            ProgramStatus::Unreported,
            Some(ProgramActivity::Failed)
        ));
    }
}
