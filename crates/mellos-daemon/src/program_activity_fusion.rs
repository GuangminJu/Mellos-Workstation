//! Dual-channel program activity fusion for terminal-hosted agents.
//!
//! Combines lossless in-band `OSC 7501` status reports with out-of-band status signals
//! (such as Claude Code hooks, `agy`'s `--settings` `title` command, and `agy`'s
//! `PreInvocation`/`Stop` hooks), plus terminal input readiness (`Loading conv`).

use mellos_core::data::runtime::ProgramActivity;
use mellos_pty::program_status::{ProgramState, ProgramStatus};

/// Origin of an out-of-band program activity report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OutOfBandSource {
    /// Claude Code lifecycle hooks (`report-program-activity`).
    ClaudeHook,
    /// `agy`'s `--settings` `title` command (`source == "agy_title"`).
    AgyTitle,
    /// `agy`'s `.agents/hooks.json` (`agy_hook`).
    AgyHook,
}

impl OutOfBandSource {
    #[must_use]
    pub(crate) fn parse(raw: Option<&str>) -> Self {
        match raw.map(str::trim) {
            Some("agy_title") => Self::AgyTitle,
            Some("agy_hook") => Self::AgyHook,
            _ => Self::ClaudeHook,
        }
    }
}

/// Fuses lossless `OSC 7501` status, out-of-band status reports, latched `Failed` turn
/// outcomes, and input-line readiness into a single `Option<ProgramActivity>`.
#[derive(Debug, Clone)]
pub(crate) struct ProgramActivityFusion {
    osc_status: ProgramStatus,
    oob_activity: Option<ProgramActivity>,
    /// True once the unit has reached a genuine, ready `AtInput` state at least once.
    /// Guards against `agy`'s startup `blocked:kind=auth` falsely showing `Blocked`.
    has_reached_idle: bool,
    /// True after a `Stop` hook (or Claude `StopFailure`) reports a failed turn; prevents
    /// subsequent stray `idle` polls from overwriting `Failed` until a new turn starts.
    failed_latched: bool,
    /// Whether the terminal input line is ready to accept typed text (`true` when the program
    /// needs no screen check or once `agy`'s `Loading conv` banner has cleared).
    input_ready: bool,
}

impl ProgramActivityFusion {
    #[must_use]
    pub(crate) const fn new(initial_input_ready: bool) -> Self {
        Self {
            osc_status: ProgramStatus::Unreported,
            oob_activity: None,
            has_reached_idle: false,
            failed_latched: false,
            input_ready: initial_input_ready,
        }
    }

    #[must_use]
    pub(crate) const fn osc_status(&self) -> ProgramStatus {
        self.osc_status
    }

    #[must_use]
    pub(crate) const fn has_out_of_band(&self) -> bool {
        self.oob_activity.is_some()
    }

    /// Updates the latest lossless `OSC 7501` status and returns the fused activity.
    pub(crate) fn set_osc_status(&mut self, status: ProgramStatus) -> Option<ProgramActivity> {
        self.osc_status = status;
        self.recompute()
    }

    /// Updates whether the terminal input line is ready (e.g. `Loading conv` cleared) and
    /// returns the fused activity.
    pub(crate) fn set_input_ready(&mut self, ready: bool) -> Option<ProgramActivity> {
        self.input_ready = ready;
        self.recompute()
    }

    /// Applies an out-of-band activity report and returns the fused activity.
    pub(crate) fn observe_out_of_band(
        &mut self,
        source: OutOfBandSource,
        activity: ProgramActivity,
    ) -> Option<ProgramActivity> {
        match activity {
            ProgramActivity::Working => {
                self.failed_latched = false;
            }
            ProgramActivity::Failed => {
                if matches!(
                    source,
                    OutOfBandSource::AgyHook | OutOfBandSource::ClaudeHook
                ) {
                    self.failed_latched = true;
                }
            }
            ProgramActivity::AtInput | ProgramActivity::Blocked => {}
        }
        self.oob_activity = Some(activity);
        self.recompute()
    }

    /// Latches `Failed` as the terminal outcome of a turn (from `agy_hook stop` on error).
    pub(crate) fn latch_failed(&mut self) -> Option<ProgramActivity> {
        self.failed_latched = true;
        self.oob_activity = Some(ProgramActivity::Failed);
        self.recompute()
    }

    /// Computes the current effective `ProgramActivity` from both channels.
    #[must_use]
    pub(crate) const fn effective(&self) -> Option<ProgramActivity> {
        if let Some(oob) = self.oob_activity {
            return Some(self.effective_with_oob(oob));
        }
        self.effective_osc_only()
    }

    const fn effective_with_oob(&self, oob: ProgramActivity) -> ProgramActivity {
        if matches!(oob, ProgramActivity::Blocked) {
            return ProgramActivity::Blocked;
        }
        if self.failed_latched || matches!(oob, ProgramActivity::Failed) {
            return ProgramActivity::Failed;
        }
        if matches!(oob, ProgramActivity::Working)
            && self.has_reached_idle
            && self.osc_status.is_blocked()
        {
            return ProgramActivity::Blocked;
        }
        match oob {
            ProgramActivity::AtInput if !self.input_ready => ProgramActivity::Working,
            other => other,
        }
    }

    const fn effective_osc_only(&self) -> Option<ProgramActivity> {
        match self.osc_status {
            ProgramStatus::Unreported => None,
            ProgramStatus::Cleared => Some(if self.input_ready {
                ProgramActivity::AtInput
            } else {
                ProgramActivity::Working
            }),
            ProgramStatus::Reported(ProgramState::Working) => Some(ProgramActivity::Working),
            ProgramStatus::Reported(ProgramState::Blocked) => Some(ProgramActivity::Blocked),
            ProgramStatus::Reported(ProgramState::Error) => Some(ProgramActivity::Failed),
            ProgramStatus::Reported(ProgramState::Idle | ProgramState::Done) => {
                Some(if self.input_ready {
                    ProgramActivity::AtInput
                } else {
                    ProgramActivity::Working
                })
            }
        }
    }

    fn recompute(&mut self) -> Option<ProgramActivity> {
        let activity = self.effective();
        if activity == Some(ProgramActivity::AtInput) {
            self.has_reached_idle = true;
        }
        activity
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osc_only_handles_clear_and_suppresses_idle_while_input_not_ready() {
        let mut fusion = ProgramActivityFusion::new(false);
        assert_eq!(fusion.effective(), None);

        // Premature idle while conversation is still loading stays Working.
        assert_eq!(
            fusion.set_osc_status(ProgramStatus::Reported(ProgramState::Idle)),
            Some(ProgramActivity::Working)
        );
        // Once the loading banner clears, the unit immediately flips to AtInput.
        assert_eq!(fusion.set_input_ready(true), Some(ProgramActivity::AtInput));

        // Working -> Cleared transitions explicitly back to AtInput (never stuck in Working).
        assert_eq!(
            fusion.set_osc_status(ProgramStatus::Reported(ProgramState::Working)),
            Some(ProgramActivity::Working)
        );
        assert_eq!(
            fusion.set_osc_status(ProgramStatus::Cleared),
            Some(ProgramActivity::AtInput)
        );

        // Blocked -> Cleared transitions explicitly back to AtInput.
        assert_eq!(
            fusion.set_osc_status(ProgramStatus::Reported(ProgramState::Blocked)),
            Some(ProgramActivity::Blocked)
        );
        assert_eq!(
            fusion.set_osc_status(ProgramStatus::Cleared),
            Some(ProgramActivity::AtInput)
        );

        // Error -> Cleared transitions explicitly back to AtInput.
        assert_eq!(
            fusion.set_osc_status(ProgramStatus::Reported(ProgramState::Error)),
            Some(ProgramActivity::Failed)
        );
        assert_eq!(
            fusion.set_osc_status(ProgramStatus::Cleared),
            Some(ProgramActivity::AtInput)
        );
    }

    #[test]
    fn dual_channel_ignores_startup_auth_blocked_and_synthesizes_post_idle_ask_question() {
        let mut fusion = ProgramActivityFusion::new(false);

        // During startup before first idle, agy emits OSC blocked (kind=auth) while title says
        // Working (authenticating/initializing): must NOT show Blocked.
        assert_eq!(
            fusion.observe_out_of_band(OutOfBandSource::AgyTitle, ProgramActivity::Working),
            Some(ProgramActivity::Working)
        );
        assert_eq!(
            fusion.set_osc_status(ProgramStatus::Reported(ProgramState::Blocked)),
            Some(ProgramActivity::Working)
        );

        // Premature title idle while Loading conv is still on screen stays Working and does NOT
        // mark has_reached_idle.
        assert_eq!(
            fusion.observe_out_of_band(OutOfBandSource::AgyTitle, ProgramActivity::AtInput),
            Some(ProgramActivity::Working)
        );
        assert_eq!(
            fusion.observe_out_of_band(OutOfBandSource::AgyTitle, ProgramActivity::Working),
            Some(ProgramActivity::Working)
        );

        // Auth finishes, screen becomes ready, and agy reaches genuine AtInput -> has_reached_idle.
        assert_eq!(
            fusion.set_osc_status(ProgramStatus::Reported(ProgramState::Idle)),
            Some(ProgramActivity::Working)
        );
        assert_eq!(fusion.set_input_ready(true), Some(ProgramActivity::Working));
        assert_eq!(
            fusion.observe_out_of_band(OutOfBandSource::AgyTitle, ProgramActivity::AtInput),
            Some(ProgramActivity::AtInput)
        );

        // Later turn: title reports Working while ask_question emits OSC Blocked -> synthesized
        // Blocked with zero flicker across repeated 300ms Working title refreshes.
        assert_eq!(
            fusion.observe_out_of_band(OutOfBandSource::AgyTitle, ProgramActivity::Working),
            Some(ProgramActivity::Working)
        );
        assert_eq!(
            fusion.set_osc_status(ProgramStatus::Reported(ProgramState::Blocked)),
            Some(ProgramActivity::Blocked)
        );
        assert_eq!(
            fusion.observe_out_of_band(OutOfBandSource::AgyTitle, ProgramActivity::Working),
            Some(ProgramActivity::Blocked)
        );

        // Once the person answers, OSC returns to Working/Cleared -> back to Working.
        assert_eq!(
            fusion.set_osc_status(ProgramStatus::Reported(ProgramState::Working)),
            Some(ProgramActivity::Working)
        );
    }

    #[test]
    fn latched_failed_survives_stray_idle_until_next_working_turn() {
        let mut fusion = ProgramActivityFusion::new(true);
        assert_eq!(
            fusion.observe_out_of_band(OutOfBandSource::AgyHook, ProgramActivity::Working),
            Some(ProgramActivity::Working)
        );
        assert_eq!(fusion.latch_failed(), Some(ProgramActivity::Failed));

        // Subsequent stray title idle polls and OSC idle reports must not wipe out Failed.
        assert_eq!(
            fusion.observe_out_of_band(OutOfBandSource::AgyTitle, ProgramActivity::AtInput),
            Some(ProgramActivity::Failed)
        );
        assert_eq!(
            fusion.set_osc_status(ProgramStatus::Reported(ProgramState::Idle)),
            Some(ProgramActivity::Failed)
        );

        // Next turn (PreInvocation or OOB Working) clears the latch cleanly.
        assert_eq!(
            fusion.observe_out_of_band(OutOfBandSource::AgyHook, ProgramActivity::Working),
            Some(ProgramActivity::Working)
        );
        assert_eq!(
            fusion.observe_out_of_band(OutOfBandSource::AgyTitle, ProgramActivity::AtInput),
            Some(ProgramActivity::AtInput)
        );
    }
}
