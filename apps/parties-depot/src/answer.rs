//! What Depot answers.

use crate::world::Trouble;

/// How long an answer may be kept by a cache. After that nobody gets it any
/// more: without `must-revalidate` Cloudflare would go on with the old answer
/// for as long as the Worker fails.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keep {
    /// Not at all: answers to whoever writes, a file that is not published
    /// yet, a failure of Depot itself.
    Never,
    /// Not at all, and by nobody in between: everything of the page for
    /// managing channels.
    Private,
    /// A minute: what is not there. Somebody who asks for it again and again
    /// does not run the Worker each time, and a new release is not hidden
    /// behind an old "not found". And what KV had when R2 did not answer.
    Briefly,
    /// A quarter of an hour: what a new release changes.
    QuarterHour,
    /// A day: a published package. It never changes, but the name of a
    /// deleted feature can be used again, and then nothing old may stay long.
    Day,
}

impl Keep {
    /// The header `Cache-Control`.
    #[must_use]
    pub const fn header(self) -> &'static str {
        match self {
            Self::Never => "no-store",
            Self::Private => "private, no-store",
            Self::Briefly => "public, max-age=60, must-revalidate",
            Self::QuarterHour => "public, max-age=900, must-revalidate",
            Self::Day => "public, max-age=86400, must-revalidate",
        }
    }
}

/// The body of an answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Body<F> {
    /// None.
    Empty,
    /// These bytes.
    Bytes(Vec<u8>),
    /// A file of R2, which goes out without passing through here.
    File(F),
}

/// An answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer<F> {
    /// The status.
    pub status: u16,
    /// The headers; [`Answer::new`] says which of them every answer has.
    pub headers: Vec<(&'static str, String)>,
    /// The body.
    pub body: Body<F>,
}

/// The header that says how long an answer may be kept.
const CACHE_CONTROL: &str = "Cache-Control";
/// The type of a line for a person.
const PLAIN_TEXT: &str = "text/plain; charset=utf-8";

impl<F> Answer<F> {
    /// An answer of the type `kind`. Nothing guesses another type, and no
    /// answer sets a cookie.
    #[must_use]
    pub fn new(status: u16, keep: Keep, kind: &str, body: Body<F>) -> Self {
        Self {
            status,
            headers: vec![
                ("Content-Type", kind.to_owned()),
                (CACHE_CONTROL, keep.header().to_owned()),
                ("X-Content-Type-Options", "nosniff".to_owned()),
            ],
            body,
        }
    }

    /// A line for a person.
    #[must_use]
    pub fn text(status: u16, keep: Keep, text: &str) -> Self {
        Self::new(status, keep, PLAIN_TEXT, Body::Bytes(line(text)))
    }

    /// With one more header.
    #[must_use]
    pub fn with(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }

    /// Kept in another way than it says.
    #[must_use]
    pub fn kept(mut self, keep: Keep) -> Self {
        for (name, value) in &mut self.headers {
            if *name == CACHE_CONTROL {
                keep.header().clone_into(value);
            }
        }
        self
    }

    /// The value of a header.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        let named = |(known, _): &&(&'static str, String)| known.eq_ignore_ascii_case(name);
        self.headers.iter().find(named).map(|(_, value)| &**value)
    }
}

fn line(text: &str) -> Vec<u8> {
    format!("{text}\n").into_bytes()
}

/// Why a request got nothing. The text goes to whoever asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    /// The status. **410 is said by [`Refusal::gone`] alone**: a client
    /// leaves its feature for good when it reads it.
    status: u16,
    keep: Keep,
    text: String,
    /// The methods there are, for 405.
    allow: Option<&'static str>,
}

impl Refusal {
    fn new(status: u16, keep: Keep, text: impl Into<String>) -> Self {
        Self {
            status,
            keep,
            text: text.into(),
            allow: None,
        }
    }

    /// There is nothing at the address, and there was nothing.
    #[must_use]
    pub fn not_found() -> Self {
        Self::new(404, Keep::Briefly, "not found")
    }

    /// The feature was here and was deleted.
    #[must_use]
    pub fn gone() -> Self {
        Self::new(410, Keep::Briefly, "this feature was removed")
    }

    /// The address has other methods.
    #[must_use]
    pub fn method(allow: &'static str) -> Self {
        Self {
            allow: Some(allow),
            ..Self::new(405, Keep::Briefly, "not with this method")
        }
    }

    /// The request is not one.
    #[must_use]
    pub fn bad(text: impl Into<String>) -> Self {
        Self::new(400, Keep::Never, text)
    }

    /// Nobody said who asks.
    #[must_use]
    pub fn unknown_sender(text: impl Into<String>) -> Self {
        Self::new(401, Keep::Never, text)
    }

    /// Whoever asks may not.
    #[must_use]
    pub fn forbidden(text: impl Into<String>) -> Self {
        Self::new(403, Keep::Never, text)
    }

    /// It does not fit what is there.
    #[must_use]
    pub fn conflict(text: impl Into<String>) -> Self {
        Self::new(409, Keep::Never, text)
    }

    /// The length of the body is not named.
    #[must_use]
    pub fn length_required() -> Self {
        Self::new(411, Keep::Never, "the length of the body is not named")
    }

    /// The body is too long.
    #[must_use]
    pub fn too_large(limit: u64) -> Self {
        let text = format!("the body is longer than {limit} bytes");
        Self::new(413, Keep::Never, text)
    }

    /// Depot itself cannot do it now.
    #[must_use]
    pub fn unavailable(text: impl Into<String>) -> Self {
        Self::new(503, Keep::Never, text)
    }

    /// The status.
    #[must_use]
    pub const fn status(&self) -> u16 {
        self.status
    }

    /// The answer that says it.
    #[must_use]
    pub fn into_answer<F>(self) -> Answer<F> {
        let answer = Answer::text(self.status, self.keep, &self.text);
        match self.allow {
            Some(allow) => answer.with("Allow", allow),
            None => answer,
        }
    }
}

/// What the platform said is in the log, and not for whoever asked.
impl From<Trouble> for Refusal {
    fn from(_: Trouble) -> Self {
        Self::unavailable("the storage did not answer: try again")
    }
}
