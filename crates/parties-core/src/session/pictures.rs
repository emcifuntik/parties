//! The profile pictures of a session: fetching the ones of other members
//! by hash, and telling the server about the user's own
//! (`docs/rust-rewrite/13-profiles-access-and-hardware-keys.md` section 3).
//!
//! The pictures themselves are in the cache of the engine
//! ([`crate::pictures`]); the session holds the hashes it was asked for
//! and the one request that is under way.

use std::collections::BTreeSet;
use std::sync::Arc;

use parties_proto::bulk;
use parties_proto::bytes::Bytes;
use parties_proto::limits::MAX_PICTURES_PER_FETCH;
use parties_proto::v2::{self, PictureFormat, Response, client_frame::Body, response::Payload};
use parties_store::PictureType;
use tokio::sync::oneshot;
use tokio::time::Instant;

use super::task::{Answer, BulkAnswer, BulkJob, Live, SessionTask};
use super::transfers::WorkerOutput;
use crate::error::RequestError;
use crate::limits::{MAX_WANTED_PICTURES, PICTURE_RETRY_AFTER};
use crate::pictures::{self, Picture, PictureError, PictureHash};
use crate::state::Change;
use crate::transfer::worker::{self, StreamFailure};

/// Where the answer to a change of the user's picture goes.
pub(crate) type PictureReply = oneshot::Sender<Result<(), PictureError>>;

/// The user's picture, as the servers are told about it.
#[derive(Clone, Debug)]
pub(crate) struct OwnPicture {
    pub hash: PictureHash,
    pub format: PictureFormat,
    pub bytes: Bytes,
}

/// A picture upload that waits for the end of the round to start.
struct Upload {
    /// The picture; `None` for the one in the client database.
    picture: Option<OwnPicture>,
    reply: Option<PictureReply>,
}

/// The picture work of a session.
pub(super) struct PictureJobs {
    /// The hashes to fetch, at most [`MAX_WANTED_PICTURES`].
    wanted: BTreeSet<PictureHash>,
    /// The hashes of the request that is under way.
    in_flight: Vec<PictureHash>,
    /// Uploads of the user's picture to start: one per change, and one
    /// when the server asks at sign-in.
    uploads: Vec<Upload>,
}

impl PictureJobs {
    pub(super) const fn new() -> Self {
        Self {
            wanted: BTreeSet::new(),
            in_flight: Vec::new(),
            uploads: Vec::new(),
        }
    }
}

impl SessionTask {
    /// Someone asked for a picture the cache does not hold.
    pub(super) fn picture_wanted(&mut self, hash: PictureHash) {
        let jobs = &mut self.pictures;
        let known = jobs.in_flight.contains(&hash)
            || self.shared.pictures.with(|cache| cache.contains(&hash));
        if !known && jobs.wanted.len() < MAX_WANTED_PICTURES {
            jobs.wanted.insert(hash);
        }
    }

    /// Starts what can start: the next request for pictures, and the
    /// uploads of the user's own.
    pub(super) fn pictures_pump(&mut self, live: &mut Live) {
        for upload in core::mem::take(&mut self.pictures.uploads) {
            let shared = Arc::clone(&self.shared);
            let connection = live.connection.clone();
            self.transfers.workers.spawn(async move {
                let picture = match upload.picture {
                    Some(picture) => Some(picture),
                    // The server asked at sign-in: the picture is the one
                    // the client database holds.
                    None => shared
                        .with_store(|store, _| store.profile_picture())
                        .await
                        .and_then(Result::ok)
                        .flatten()
                        .map(|stored| OwnPicture {
                            hash: PictureHash::of(&stored.bytes),
                            format: match stored.info.picture_type {
                                PictureType::Jpeg => PictureFormat::Jpeg,
                                PictureType::Png => PictureFormat::Png,
                            },
                            bytes: Bytes::from(stored.bytes),
                        }),
                };
                let result = match picture {
                    // Nothing to send: the picture is gone meanwhile.
                    None => Ok(()),
                    Some(picture) => worker::upload_picture(
                        connection,
                        *picture.hash.as_bytes(),
                        picture.format,
                        picture.bytes,
                    )
                    .await
                    .map_err(|failure| match failure {
                        StreamFailure::Lost => PictureError::Request(RequestError::Disconnected),
                        StreamFailure::Failed(error) => PictureError::Upload(error),
                    }),
                };
                WorkerOutput::Picture {
                    reply: upload.reply,
                    result,
                }
            });
        }

        if !self.pictures.in_flight.is_empty() || self.pictures.wanted.is_empty() {
            return;
        }
        // One request at a time, sixteen hashes to a request.
        let batch: Vec<PictureHash> = self
            .pictures
            .wanted
            .iter()
            .take(MAX_PICTURES_PER_FETCH)
            .copied()
            .collect();
        for hash in &batch {
            self.pictures.wanted.remove(hash);
        }
        let request = v2::FetchPicture {
            sha512: batch
                .iter()
                .map(|hash| Bytes::copy_from_slice(hash.as_bytes()))
                .collect(),
        };
        self.pictures.in_flight = batch;
        self.bulk(
            live,
            BulkJob {
                body: Body::FetchPicture(request.clone()),
                answer: BulkAnswer::Pictures { request },
            },
        );
    }

    /// The pictures of a request arrived, or the request failed. Each
    /// picture is checked against the hash it was asked for by; what does
    /// not pass is not asked for again for a while.
    pub(super) fn pictures_fetched(
        &mut self,
        request: &v2::FetchPicture,
        result: Result<Response, RequestError>,
    ) {
        let asked = core::mem::take(&mut self.pictures.in_flight);
        let page = match result {
            Ok(Response {
                payload: Some(Payload::FetchPicture(page)),
                ..
            }) => Ok(page),
            Ok(_) => Err(RequestError::MalformedResponse),
            Err(error) => Err(error),
        };
        // Parts that break the rules of the protocol make the whole page
        // useless: which picture a part belongs to is no longer known.
        let fetched = match page {
            Ok(page) => bulk::pictures(request, page).map_err(|_| RequestError::MalformedResponse),
            Err(error) => Err(error),
        };
        let retry_at = Instant::now() + PICTURE_RETRY_AFTER;
        let mut refused = 0;
        match fetched {
            Ok(fetched) => {
                for (hash, picture) in asked.iter().zip(fetched) {
                    let taken = picture.and_then(|picture| {
                        if pictures::check_fetched(hash, picture.format, &picture.data) {
                            Some(Picture {
                                format: picture.format,
                                bytes: picture.data,
                            })
                        } else {
                            refused += 1;
                            None
                        }
                    });
                    self.shared.pictures.with(|cache| match taken {
                        Some(picture) => cache.insert(*hash, picture),
                        None => cache.set_missing(*hash, retry_at),
                    });
                }
            }
            Err(error) => {
                if error == RequestError::MalformedResponse {
                    refused += asked.len() as u64;
                }
                self.shared.pictures.with(|cache| {
                    for hash in &asked {
                        cache.set_missing(*hash, retry_at);
                    }
                });
            }
        }
        self.chat.diagnostics.pictures_refused += refused;
        for hash in asked {
            self.batch.push(Change::Picture(hash));
        }
    }

    /// The connection ended: the request that was under way is made again
    /// on the next one, and an upload that did not start is not needed,
    /// because the next sign-in presents the picture.
    pub(super) fn pictures_disconnected(&mut self) {
        let asked = core::mem::take(&mut self.pictures.in_flight);
        self.pictures.wanted.extend(asked);
        for upload in core::mem::take(&mut self.pictures.uploads) {
            if let Some(reply) = upload.reply {
                let _ = reply.send(Err(RequestError::Disconnected.into()));
            }
        }
    }

    /// The server asked for the bytes of the user's picture at sign-in.
    pub(super) fn picture_requested(&mut self) {
        self.pictures.uploads.push(Upload {
            picture: None,
            reply: None,
        });
    }

    /// The user's picture changed: the server is told the new hash, and
    /// sent the bytes when it asks for them.
    pub(super) fn own_picture(
        &mut self,
        live: Option<&mut Live>,
        picture: Option<OwnPicture>,
        reply: PictureReply,
    ) {
        let Some(live) = live else {
            let _ = reply.send(Err(RequestError::NotConnected.into()));
            return;
        };
        let hash = picture.as_ref().map_or_else(Bytes::new, |picture| {
            Bytes::copy_from_slice(picture.hash.as_bytes())
        });
        let update = Body::UpdateProfile(v2::UpdateProfile {
            display_name: None,
            picture_sha512: Some(hash),
        });
        self.send(
            live,
            update,
            String::new(),
            Answer::Profile { picture, reply },
        );
    }

    /// The server answered the new profile.
    pub(super) fn profile_answered(
        &mut self,
        picture: Option<OwnPicture>,
        reply: PictureReply,
        result: Result<Response, RequestError>,
    ) {
        let wanted = match result {
            Ok(Response {
                payload: Some(Payload::UpdateProfile(answer)),
                ..
            }) => answer.picture_wanted,
            // An empty result may be left out.
            Ok(_) => false,
            Err(error) => {
                let _ = reply.send(Err(error.into()));
                return;
            }
        };
        match picture {
            Some(picture) if wanted => self.pictures.uploads.push(Upload {
                picture: Some(picture),
                reply: Some(reply),
            }),
            _ => {
                let _ = reply.send(Ok(()));
            }
        }
    }

    /// An upload of the user's picture ended.
    pub(super) fn picture_sent(
        &mut self,
        reply: Option<PictureReply>,
        result: Result<(), PictureError>,
    ) {
        if result.is_err() {
            tracing::debug!(
                session = self.id.get(),
                "the profile picture was not uploaded"
            );
        }
        if let Some(reply) = reply {
            let _ = reply.send(result);
        }
    }
}
