//! The profile pictures of a session: fetching the ones of other members
//! by hash, and telling the server about the user's own
//! (`docs/architecture/13-profiles-access-and-hardware-keys.md` section 3).
//!
//! The pictures themselves are in the cache of the engine
//! ([`crate::pictures`]); the session holds the hashes it was asked for
//! and the one request that is under way.
//!
//! A hash the cache in memory does not hold is looked for on disk first
//! ([`crate::cache`]), when the engine keeps pictures there and the
//! server gave the session its cache key: some at a time, on the blocking
//! pool, with or without a connection, in the folder of this server and
//! with its keys. Only what the disk does not have is asked of the
//! server, and what the server sent and passed the checks is written to
//! the disk.

use std::collections::BTreeSet;
use std::sync::Arc;

use parties_proto::bulk;
use parties_proto::bytes::Bytes;
use parties_proto::limits::MAX_PICTURES_PER_FETCH;
use parties_proto::v2::{self, PictureFormat, Response, client_frame::Body, response::Payload};
use parties_store::PictureType;
use tokio::sync::oneshot;
use tokio::time::Instant;

use super::task::SessionTask;
use super::transfers::WorkerOutput;
use super::wire::{Answer, Live};
use super::{Command, SessionHandle};
use crate::error::RequestError;
use crate::limits::{
    DISK_LOOKUP_BATCH, MAX_WANTED_PICTURES, PICTURE_RETRY_AFTER, PICTURE_RETRY_SOON,
};
use crate::pictures::{self, Picture, PictureError, PictureHash, PictureLookup};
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
    /// The hashes to look for on disk before the server is asked. With
    /// `wanted`, at most [`MAX_WANTED_PICTURES`].
    on_disk: BTreeSet<PictureHash>,
    /// The hashes of the look at the disk that is under way: at most
    /// [`DISK_LOOKUP_BATCH`].
    looking: Vec<PictureHash>,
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
            on_disk: BTreeSet::new(),
            looking: Vec::new(),
            wanted: BTreeSet::new(),
            in_flight: Vec::new(),
            uploads: Vec::new(),
        }
    }
}

impl SessionHandle {
    /// The profile picture of a member: the bytes when the engine holds
    /// them, otherwise "not yet", and then a fetch is under way and
    /// [`Change::Picture`](crate::Change::Picture) says when to ask again.
    /// Never waits.
    #[must_use]
    pub fn picture_of(&self, user_id: u64) -> PictureLookup {
        let state = self.state();
        let hash = state
            .member(user_id)
            .and_then(|member| PictureHash::from_slice(&member.picture_sha512));
        hash.map_or(PictureLookup::None, |hash| self.picture(hash))
    }

    /// The profile picture with this hash; see
    /// [`SessionHandle::picture_of`]. The hash is one a member record of
    /// this session's server carries: the server is asked for it.
    #[must_use]
    pub fn picture(&self, hash: PictureHash) -> PictureLookup {
        let now = Instant::now();
        let held = self.pictures.with(|cache| match cache.get(&hash) {
            Some(picture) => Some(PictureLookup::Ready(picture)),
            None if cache.is_missing(&hash, now) => Some(PictureLookup::Unavailable),
            None => None,
        });
        held.unwrap_or_else(|| {
            // A queue that is full asks again with the next lookup.
            let _ = self.commands.try_send(Command::FetchPicture(hash));
            PictureLookup::Pending
        })
    }
}

impl SessionTask {
    /// Someone asked for a picture the cache does not hold: it is looked
    /// for on disk, and asked of the server when the disk does not have
    /// it or nothing is kept there.
    pub(super) fn picture_wanted(&mut self, hash: PictureHash) {
        let jobs = &mut self.pictures;
        let known = jobs.in_flight.contains(&hash)
            || jobs.looking.contains(&hash)
            || jobs.on_disk.contains(&hash)
            || jobs.wanted.contains(&hash)
            || self.shared.pictures.with(|cache| cache.contains(&hash));
        if known || jobs.on_disk.len() + jobs.wanted.len() >= MAX_WANTED_PICTURES {
            return;
        }
        // Sorted out by the next look: to the disk when the session has
        // the keys of its server's files, to the server otherwise.
        jobs.on_disk.insert(hash);
    }

    /// Starts the next look at the disk: one at a time, for some of the
    /// hashes that wait for it. It needs no connection, and it needs the
    /// keys: without them every hash is asked of the server.
    pub(super) fn pictures_look(&mut self) {
        let Some((disk, keys)) = self.kept() else {
            let waiting = core::mem::take(&mut self.pictures.on_disk);
            self.pictures.wanted.extend(waiting);
            return;
        };
        if !self.pictures.looking.is_empty() || self.pictures.on_disk.is_empty() {
            return;
        }
        let batch: Vec<PictureHash> = self
            .pictures
            .on_disk
            .iter()
            .take(DISK_LOOKUP_BATCH)
            .copied()
            .collect();
        for hash in &batch {
            self.pictures.on_disk.remove(hash);
        }
        self.pictures.looking.clone_from(&batch);
        let now = self.shared.unix_seconds();
        self.transfers.workers.spawn(async move {
            let found = tokio::task::spawn_blocking(move || {
                batch
                    .into_iter()
                    .filter_map(|hash| disk.get(&keys, &hash, now).map(|bytes| (hash, bytes)))
                    .collect()
            })
            .await
            // The runtime is ending: nothing was found.
            .unwrap_or_default();
            WorkerOutput::KeptPictures { found }
        });
    }

    /// The look at the disk ended. What it found and is a picture is in
    /// the cache from now on; the rest is asked of the server.
    pub(super) fn pictures_looked(&mut self, found: Vec<(PictureHash, Bytes)>) {
        let mut found: std::collections::BTreeMap<PictureHash, Bytes> = found.into_iter().collect();
        for hash in core::mem::take(&mut self.pictures.looking) {
            // The bytes have the hash; whether they are a picture within
            // the bounds of one is checked as for a server's.
            match found.remove(&hash).and_then(pictures::from_kept) {
                Some(picture) => {
                    self.shared
                        .pictures
                        .with(|cache| cache.insert(hash, picture));
                    self.batch.push(Change::Picture(hash));
                }
                None => {
                    self.pictures.wanted.insert(hash);
                }
            }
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
        self.send(
            live,
            Body::FetchPicture(request.clone()),
            String::new(),
            Answer::Pictures { request },
        );
    }

    /// The pictures of a request arrived, or the request failed. Each
    /// picture is checked against the hash it was asked for by; what does
    /// not pass is not asked for again for a while. A request that failed
    /// on the way says nothing about the pictures: they are asked for again
    /// soon, and what is held of them stays.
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
        // What passed the checks goes to the disk as well.
        let mut kept = Vec::new();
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
                    if let Some(picture) = &taken {
                        kept.push((*hash, picture.bytes.clone()));
                    }
                    self.shared.pictures.with(|cache| match taken {
                        Some(picture) => cache.insert(*hash, picture),
                        None => cache.set_missing(*hash, retry_at),
                    });
                }
            }
            // The next connection asks for them.
            Err(RequestError::Disconnected | RequestError::NotConnected) => {
                self.pictures.wanted.extend(asked);
                return;
            }
            Err(error) => {
                let retry_at = if error == RequestError::MalformedResponse {
                    refused += asked.len() as u64;
                    retry_at
                } else {
                    Instant::now() + PICTURE_RETRY_SOON
                };
                self.shared.pictures.with(|cache| {
                    for hash in &asked {
                        cache.set_missing(*hash, retry_at);
                    }
                });
            }
        }
        self.keep_on_disk(kept);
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

    /// A member who may change the server named a picture for it, or none:
    /// the server is told the hash, and sent the bytes when it asks for
    /// them. The request names the revision of the settings the session
    /// mirrors; when they changed in between, the server says so and the
    /// caller asks again.
    pub(super) fn server_picture(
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
        let update = Body::UpdateServerSettings(v2::UpdateServerSettings {
            base_revision: self.state.settings.revision,
            picture_sha512: Some(hash),
            ..v2::UpdateServerSettings::default()
        });
        self.send(
            live,
            update,
            String::new(),
            Answer::ServerPicture { picture, reply },
        );
    }

    /// The server answered the new picture of the server.
    pub(super) fn server_picture_answered(
        &mut self,
        picture: Option<OwnPicture>,
        reply: PictureReply,
        result: Result<Response, RequestError>,
    ) {
        let wanted = match result {
            Ok(Response {
                payload: Some(Payload::UpdateServerSettings(answer)),
                ..
            }) => answer.picture_wanted,
            Ok(_) => false,
            Err(error) => {
                let _ = reply.send(Err(error.into()));
                return;
            }
        };
        match picture {
            // The caller hears of it when the bytes arrived: the picture
            // is the server's from then on.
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
