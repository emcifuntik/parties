//! Which step of a transfer is the one under way: a report, or an answer of
//! the server, of a step that was overtaken is known by its number.

use super::Entry;
use crate::session::task::SessionTask;
use crate::transfer::TransferId;

impl SessionTask {
    /// The entry a report is about, when the report is of the step that
    /// is under way. A transfer that was cancelled meanwhile goes now.
    pub(super) fn transfer_current(&mut self, id: TransferId, attempt: u64) -> Option<&mut Entry> {
        let entry = self.transfers.rows.get(&id)?;
        if entry.attempt != attempt {
            return None;
        }
        if entry.removing {
            self.transfer_drop(id);
            return None;
        }
        self.transfers.rows.get_mut(&id)
    }

    /// Whether an upload still waits for the answer to this announcement.
    pub(in crate::session) fn upload_waits(&self, id: TransferId, attempt: u64) -> bool {
        let entry = self.transfers.rows.get(&id);
        entry.is_some_and(|entry| entry.attempt == attempt && !entry.removing)
    }
}
