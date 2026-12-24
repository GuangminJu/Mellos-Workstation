//! Which Codex thread is a unit's conversation, written down in the unit's own directory: the
//! conversation stays the unit's when the project is moved or its window is opened again.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use mellos_adapters::adapter::SessionStartMode;
use mellos_adapters::codex_app_server::ThreadId;
use mellos_core::rules::unit_files::CODEX_THREAD_FILE_NAME;

use crate::runtime_files::atomic_write_bytes;

/// Which thread a starting unit's conversation is held in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ThreadToOpen {
    Recorded(ThreadId),
    /// The one last used in the unit's directory, or a new one when there is none.
    LastUsedInDir,
    New,
}

/// What a starting Codex unit's conversation is opened from.
pub(crate) struct UnitConversation {
    pub working_dir: PathBuf,
    pub which: ThreadToOpen,
    pub record: ConversationRecord,
}

#[derive(Debug, Clone)]
pub(crate) struct ConversationRecord {
    file: PathBuf,
}

impl ConversationRecord {
    /// The record of the unit whose `.mellos` directory is `mellos_dir`.
    pub(crate) fn of_unit(mellos_dir: &Path) -> Self {
        Self {
            file: mellos_dir.join(CODEX_THREAD_FILE_NAME),
        }
    }

    fn read(&self) -> Result<Option<ThreadId>, String> {
        let recorded = match fs::read_to_string(&self.file) {
            Ok(recorded) => recorded,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(format!("cannot read '{}': {err}", self.file.display())),
        };
        ThreadId::parse_recorded(&recorded)
            .map(Some)
            .ok_or_else(|| {
                format!(
                    "'{}' does not hold a Codex thread id; delete it to start a new conversation",
                    self.file.display()
                )
            })
    }

    /// The thread a starting unit opens: a new one when one is demanded, else the recorded
    /// one. A unit without a record that has run before takes up the thread last used in its
    /// directory, which is how its conversation was found before records were kept.
    pub(crate) fn thread_to_open(
        &self,
        start_mode: SessionStartMode,
        new_demanded: bool,
    ) -> Result<ThreadToOpen, String> {
        if new_demanded {
            return Ok(ThreadToOpen::New);
        }
        Ok(match (self.read()?, start_mode) {
            (Some(recorded), _) => ThreadToOpen::Recorded(recorded),
            (None, SessionStartMode::ContinueLastInDir) => ThreadToOpen::LastUsedInDir,
            (None, SessionStartMode::Fresh) => ThreadToOpen::New,
        })
    }

    pub(crate) fn write(&self, conversation: &ThreadId) -> Result<(), String> {
        atomic_write_bytes(&self.file, conversation.as_str().as_bytes())
            .map_err(|err| format!("cannot record the unit's conversation: {err}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_unit_opens_the_thread_it_recorded_wherever_it_ran_before() {
        let dir = std::env::temp_dir().join(crate::id_gen::generate_prefixed_id("mellos_conv"));
        let record = ConversationRecord::of_unit(&dir);
        let open = |mode, new_demanded| record.thread_to_open(mode, new_demanded);

        assert_eq!(open(SessionStartMode::Fresh, false), Ok(ThreadToOpen::New));
        assert_eq!(
            open(SessionStartMode::ContinueLastInDir, false),
            Ok(ThreadToOpen::LastUsedInDir)
        );

        let thread = ThreadId::parse_recorded("01a2-9f").expect("id");
        record.write(&thread).expect("written");
        assert_eq!(
            open(SessionStartMode::Fresh, false),
            Ok(ThreadToOpen::Recorded(thread)),
            "a moved project is new to Mellos, and its units still have their conversations"
        );
        assert_eq!(open(SessionStartMode::Fresh, true), Ok(ThreadToOpen::New));

        fs::write(dir.join("codex-thread"), "not an id").expect("written");
        assert!(open(SessionStartMode::Fresh, false).is_err());
        fs::remove_dir_all(&dir).expect("removed");
    }
}
