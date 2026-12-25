//! `SearchMessages`, in two steps around the search itself.
//!
//! A search can take long, and the world answers everybody. So the world
//! only begins a search ([`World::begin_search`]) and answers it
//! ([`World::finish_search`]); the search between the two runs on a thread
//! of the network part, over a connection of its own
//! ([`crate::storage::Searcher`]).
//!
//! What is searched is decided when the search begins, and what is
//! returned when it is answered. The answer goes through the gate again,
//! and the messages are read then, from the channels the member may read
//! then: a member who lost a channel while the search ran gets nothing of
//! it, a message deleted meanwhile is not returned, and an edited one is
//! returned as it is now.

use parties_perm::{ChannelId, Permissions, Timestamp, UserId};
use parties_proto::bulk;
use parties_proto::ids::{MessageId, SessionId};
use parties_proto::limits::SEARCH_PAGE;
use parties_proto::text;
use parties_proto::v2::{self, client_frame::Body, response::Payload};

use super::World;
use super::access::{Authorized, Reject, field};
use super::bulk::{named, page_len};
use crate::model::ChannelKind;
use crate::outcome::{BulkHandled, Outcome};
use crate::storage::{SearchError, SearchHits, SearchQuery, Searcher, StorageError};

/// A search the world has begun and not answered yet.
#[derive(Debug)]
pub struct SearchTicket {
    session: SessionId,
    request_id: u32,
    request: v2::SearchMessages,
    query: SearchQuery,
}

impl SearchTicket {
    /// What to give to [`Searcher::search`].
    #[must_use]
    pub const fn query(&self) -> &SearchQuery {
        &self.query
    }
}

/// What became of a `SearchMessages` request when it arrived.
#[derive(Debug)]
pub struct SearchBegun {
    /// The search to run, or the frames that refuse the request.
    pub ticket: Result<SearchTicket, Vec<v2::Response>>,
    /// What became due while the world looked at the request.
    pub outcome: Outcome,
}

impl World {
    /// A reader for the searches of this world, to be used on another
    /// thread; `None` for a database in memory, whose searches
    /// [`World::handle_bulk`] answers itself.
    ///
    /// # Errors
    ///
    /// A [`StorageError`] when the file cannot be opened a second time.
    pub fn searcher(&self) -> Result<Option<Searcher>, StorageError> {
        self.storage.searcher()
    }

    /// Begins a search: checks the request, and settles where to search.
    pub fn begin_search(
        &mut self,
        session: SessionId,
        frame: v2::ClientFrame,
        now: Timestamp,
    ) -> SearchBegun {
        self.begin(now);
        let request_id = frame.request_id;
        let ticket = self
            .search_ticket(session, frame)
            .map_err(|reject| vec![bulk::failure(request_id, reject.into_status())]);
        SearchBegun {
            ticket,
            outcome: self.finish(),
        }
    }

    /// Answers a search with what it found.
    pub fn finish_search(
        &mut self,
        ticket: SearchTicket,
        found: Result<SearchHits, SearchError>,
        now: Timestamp,
    ) -> BulkHandled {
        self.begin(now);
        let request_id = ticket.request_id;
        let frames = self
            .search_page(ticket, found)
            .and_then(|page| bulk::split(request_id, page).map_err(|_| Reject::internal()))
            .unwrap_or_else(|reject| vec![bulk::failure(request_id, reject.into_status())]);
        BulkHandled {
            frames,
            outcome: self.finish(),
        }
    }

    /// `SearchMessages` from beginning to end, on the world's own
    /// connection.
    pub(super) fn search_here(
        &mut self,
        session: SessionId,
        frame: v2::ClientFrame,
    ) -> Result<Payload, Reject> {
        let ticket = self.search_ticket(session, frame)?;
        let found = self.storage.search(&ticket.query);
        self.search_page(ticket, found)
    }

    fn search_ticket(
        &mut self,
        session: SessionId,
        frame: v2::ClientFrame,
    ) -> Result<SearchTicket, Reject> {
        let request_id = frame.request_id;
        let (body, auth, _) = self.admit_request(session, frame, true)?;
        let Body::SearchMessages(request) = body else {
            return Err(Reject::invalid("this request is not a search"));
        };
        let query = SearchQuery {
            words: field("query", text::search_query(&request.query))?,
            channels: self.searched_channels(&auth)?,
            author: named(request.author_id, UserId),
            has_attachment: request.has_attachment,
            before: named(request.before_id, MessageId),
            limit: page_len(SEARCH_PAGE, request.limit),
        };
        Ok(SearchTicket {
            session,
            request_id,
            request,
            query,
        })
    }

    /// The channel the request names, or every channel where the member
    /// holds `ViewChannel` and `ReadMessageHistory`.
    fn searched_channels(&self, auth: &Authorized) -> Result<Vec<ChannelId>, Reject> {
        if auth.channel().is_some() {
            // The gate has tested both permissions there.
            return Ok(vec![self.chat_of(auth)?]);
        }
        let perm = self
            .perm(auth.user())
            .ok_or_else(|| Reject::precondition("the session has no member"))?;
        let needed = Permissions::VIEW_CHANNEL | Permissions::READ_MESSAGE_HISTORY;
        Ok(self
            .d
            .channels
            .values()
            .filter(|channel| channel.kind != ChannelKind::Category)
            .filter(|channel| perm.in_channel(channel, self.now).contains(needed))
            .map(|channel| channel.id)
            .collect())
    }

    fn search_page(
        &mut self,
        ticket: SearchTicket,
        found: Result<SearchHits, SearchError>,
    ) -> Result<Payload, Reject> {
        // The gate again: the session may be gone, and its member may have
        // lost the channel, since the search began.
        let frame = v2::ClientFrame {
            request_id: ticket.request_id,
            body: Some(Body::SearchMessages(ticket.request)),
            ..v2::ClientFrame::default()
        };
        let (_, auth, _) = self.admit_request(ticket.session, frame, true)?;
        let found = match found {
            Ok(found) => found,
            Err(SearchError::TooManyWords) => {
                return Err(Reject::invalid("query: too many words"));
            }
            Err(SearchError::OutOfTime) => {
                return Err(Reject::limit(
                    "the search took too long: more words or one channel narrow it down",
                ));
            }
            Err(SearchError::Storage(error)) => return self.read(|_| Err(error)),
        };
        let channels = self.searched_channels(&auth)?;
        let viewer = Some(auth.user());
        let messages =
            self.read(|storage| storage.messages_in(&found.messages, &channels, viewer))?;
        let messages = self.messages_for(auth.session(), &messages);
        Ok(Payload::SearchMessages(v2::SearchPage {
            former_members: self.former_in_messages(&messages),
            messages,
            reached_end: found.reached_end,
        }))
    }
}
