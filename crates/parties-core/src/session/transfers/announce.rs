//! The answer to the announcement of an upload.
//!
//! `BeginUpload` counts against the budget of the messages. One that is
//! refused for its rate waits in its lane and is made again by itself
//! ([`crate::session::requests`]): nothing of it is heard of here.

use parties_proto::limits::UPLOAD_TOKEN_LEN;
use parties_proto::v2::{Response, response::Payload};

use super::{Entry, Kind};
use crate::error::RequestError;
use crate::limits::MAX_UPLOADS;
use crate::session::task::SessionTask;
use crate::transfer::{TransferError, TransferId};

impl SessionTask {
    /// The server answered `BeginUpload`.
    pub(in crate::session) fn upload_announced(
        &mut self,
        id: TransferId,
        attempt: u64,
        result: Result<Response, RequestError>,
    ) {
        let token = match result {
            Ok(Response {
                payload: Some(Payload::BeginUpload(announced)),
                ..
            }) => <[u8; UPLOAD_TOKEN_LEN]>::try_from(announced.token.as_ref())
                .map_err(|_| TransferError::Malformed),
            Ok(_) => Err(TransferError::Malformed),
            // The request never reached the server, or its answer never
            // came back: the announcement is made again on the next
            // connection.
            Err(RequestError::Disconnected | RequestError::NotConnected) => {
                self.upload_announce_again(id, attempt);
                return;
            }
            Err(error) => Err(TransferError::Refused(error)),
        };
        let current = self
            .transfers
            .rows
            .get_mut(&id)
            .filter(|entry| entry.attempt == attempt && !entry.removing);
        let Some(entry) = current else {
            // The upload was cancelled meanwhile: the server is told.
            if let Ok(token) = token
                && self.transfers.orphans.len() < MAX_UPLOADS
            {
                self.transfers.orphans.push(token);
            }
            return;
        };
        match token {
            Ok(token) => {
                if let Kind::Upload(upload) = &mut entry.kind {
                    upload.token = Some(token);
                    upload.machine.announced();
                }
                self.transfer_row(id);
            }
            Err(error) => self.transfer_fail(id, error),
        }
    }

    /// The announcement of an upload did not get through: the upload is
    /// where it was before it, and the pump announces it again when it may.
    fn upload_announce_again(&mut self, id: TransferId, attempt: u64) {
        if let Some(Entry {
            kind: Kind::Upload(upload),
            attempt: current,
            ..
        }) = self.transfers.rows.get_mut(&id)
            && *current == attempt
        {
            upload.machine.disconnected();
            self.transfer_row(id);
        }
    }
}
