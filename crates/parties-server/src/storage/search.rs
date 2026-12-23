//! The search over the text of messages: what a query may ask, and the
//! reader that answers it.
//!
//! A search can be made to cost a lot, so it is bounded three times:
//!
//! - **What it asks.** At most [`MAX_SEARCH_TOKENS`] tokens, counted as the
//!   index counts them ([`Tokenizer`]): `a-a-a` is one word to a person and
//!   three tokens here. A repeated word is looked up once.
//! - **How it asks.** The index is asked only for messages that hold every
//!   token. Whether the tokens of one word stand next to each other is
//!   checked here, message by message: FTS5 does that inside one step that
//!   nothing can interrupt.
//! - **How long it takes.** The caller says when to stop, and is asked
//!   between messages and by SQLite's progress handler.
//!
//! [`Searcher`] reads the database file over a connection of its own that
//! cannot write, so that it can run on a thread of its own. It returns
//! identifiers and no text: the world reads the messages when it answers,
//! with the permissions of that moment.

use std::path::Path;
use std::time::Duration;

use parties_proto::ids::MessageId;
use rusqlite::types::Value;
use rusqlite::{Connection, ErrorCode, OpenFlags, params_from_iter};
use thiserror::Error;

use super::chat::{SearchQuery, id_list};
use super::{StorageError, loaded, stored};
use crate::bounds::{MAX_SEARCH_TOKENS, STORAGE_BUSY_TIMEOUT_MS};

/// How many steps of SQLite's machine pass between two looks at the clock:
/// well under a millisecond.
const STEPS_PER_LOOK: i32 = 2000;

/// The messages a search found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchHits {
    /// The messages, newest first.
    pub messages: Vec<MessageId>,
    /// No older message matches. `false` as well when the search was
    /// stopped before it knew.
    pub reached_end: bool,
}

/// Why a search has no answer.
#[derive(Debug, Error)]
pub enum SearchError {
    /// The query has more than [`MAX_SEARCH_TOKENS`] tokens.
    #[error("the search has too many words")]
    TooManyWords,
    /// The search was stopped before it had found anything.
    #[error("the search took too long")]
    OutOfTime,
    /// The database failed.
    #[error(transparent)]
    Storage(#[from] StorageError),
}

impl From<rusqlite::Error> for SearchError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error.into())
    }
}

/// Splits text into tokens exactly as the index over the messages does: it
/// asks FTS5 itself, through an index in memory with the same tokenizer.
#[derive(Debug)]
struct Tokenizer {
    connection: Connection,
}

impl Tokenizer {
    fn new() -> Result<Self, StorageError> {
        let connection = Connection::open_in_memory()?;
        // The tokenizer of `messages_fts` (`schema.rs`).
        connection.execute_batch(
            "CREATE VIRTUAL TABLE texts USING fts5(\
                 text, content = '', tokenize = 'unicode61 remove_diacritics 0');\
             CREATE VIRTUAL TABLE tokens USING fts5vocab(texts, instance);",
        )?;
        Ok(Self { connection })
    }

    /// The tokens of each text, in order.
    fn tokens<'a>(
        &self,
        texts: impl Iterator<Item = &'a str>,
    ) -> Result<Vec<Vec<String>>, StorageError> {
        // Never committed: the index is empty again after every call.
        let transaction = self.connection.unchecked_transaction()?;
        let mut found = Vec::new();
        {
            let mut insert =
                transaction.prepare_cached("INSERT INTO texts (rowid, text) VALUES (?1, ?2)")?;
            for (index, text) in texts.enumerate() {
                insert.execute((i64::try_from(index).unwrap_or(i64::MAX), text))?;
                found.push(Vec::new());
            }
            let mut select =
                transaction.prepare_cached("SELECT doc, term FROM tokens ORDER BY doc, offset")?;
            let mut rows = select.query([])?;
            while let Some(row) = rows.next()? {
                let text = usize::try_from(row.get::<_, i64>(0)?).unwrap_or(usize::MAX);
                if let Some(tokens) = found.get_mut(text) {
                    tokens.push(row.get(1)?);
                }
            }
        }
        Ok(found)
    }
}

/// The words of a query, as the index knows them.
#[derive(Debug, PartialEq, Eq)]
struct Terms {
    /// The distinct tokens: a message matches only when it holds all.
    tokens: Vec<String>,
    /// The words of several tokens, which have to stand in this order next
    /// to each other.
    phrases: Vec<Vec<String>>,
}

impl Terms {
    /// `None` when no word holds a token: nothing matches then.
    fn of(words: &str, tokenizer: &Tokenizer) -> Result<Option<Self>, SearchError> {
        let mut words = tokenizer.tokens(words.split_whitespace())?;
        words.retain(|tokens| !tokens.is_empty());
        words.sort_unstable();
        words.dedup();
        if words.iter().map(Vec::len).sum::<usize>() > MAX_SEARCH_TOKENS {
            return Err(SearchError::TooManyWords);
        }
        let mut tokens: Vec<String> = words.iter().flatten().cloned().collect();
        tokens.sort_unstable();
        tokens.dedup();
        words.retain(|tokens| tokens.len() > 1);
        Ok((!tokens.is_empty()).then_some(Self {
            tokens,
            phrases: words,
        }))
    }

    /// The query of the index: every token quoted, so that none is read as
    /// an operator.
    fn fts_query(&self) -> String {
        let quoted: Vec<String> = self
            .tokens
            .iter()
            .map(|token| format!("\"{}\"", token.replace('"', "\"\"")))
            .collect();
        quoted.join(" ")
    }

    /// Whether a text that holds every token holds every phrase as well.
    fn phrases_match(&self, text: &str, tokenizer: &Tokenizer) -> Result<bool, StorageError> {
        let tokens = tokenizer.tokens(core::iter::once(text))?;
        let tokens = tokens.first().map_or(&[][..], Vec::as_slice);
        Ok(self
            .phrases
            .iter()
            .all(|phrase| tokens.windows(phrase.len()).any(|run| run == phrase)))
    }
}

/// A connection to the database file that only searches.
#[derive(Debug)]
pub struct Searcher {
    connection: Connection,
    tokenizer: Tokenizer,
}

impl Searcher {
    /// Opens the database file at `path`, read-only. The file exists and
    /// has the schema of this build: a [`super::Storage`] is open on it.
    pub(super) fn open(path: &Path) -> Result<Self, StorageError> {
        let connection = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        connection.busy_timeout(Duration::from_millis(STORAGE_BUSY_TIMEOUT_MS))?;
        Ok(Self {
            connection,
            tokenizer: Tokenizer::new()?,
        })
    }

    /// The messages that match, newest first. `stop` is asked over and over
    /// while the search runs; once it says `true`, the search ends with
    /// what it has.
    ///
    /// # Errors
    ///
    /// A [`SearchError`].
    pub fn search(
        &mut self,
        query: &SearchQuery,
        stop: impl Fn() -> bool + Clone + Send + 'static,
    ) -> Result<SearchHits, SearchError> {
        self.connection
            .progress_handler(STEPS_PER_LOOK, Some(stop.clone()))?;
        let found = select(&self.connection, &self.tokenizer, query, stop);
        self.connection.progress_handler(0, None::<fn() -> bool>)?;
        found
    }
}

/// [`Searcher::search`] on the connection of a [`super::Storage`]: for a
/// database in memory, which no second connection can see.
pub(super) fn search_here(
    connection: &Connection,
    query: &SearchQuery,
) -> Result<SearchHits, SearchError> {
    select(connection, &Tokenizer::new()?, query, || false)
}

fn select(
    connection: &Connection,
    tokenizer: &Tokenizer,
    query: &SearchQuery,
    stop: impl Fn() -> bool,
) -> Result<SearchHits, SearchError> {
    let nothing = SearchHits {
        messages: Vec::new(),
        reached_end: true,
    };
    let Some(terms) = Terms::of(&query.words, tokenizer)? else {
        return Ok(nothing);
    };
    if query.channels.is_empty() {
        return Ok(nothing);
    }
    // The index gives its matches from the newest on, so the search ends as
    // soon as the page is full. The cross join keeps SQLite from starting
    // with the messages.
    let mut sql = format!(
        "SELECT messages.id, messages.text \
         FROM messages_fts CROSS JOIN messages ON messages.id = messages_fts.rowid \
         WHERE messages_fts MATCH ?1 AND messages.channel_id IN ({})",
        id_list(query.channels.iter().map(|channel| channel.0))
    );
    let mut values = vec![Value::Text(terms.fts_query())];
    if let Some(author) = query.author {
        values.push(Value::Integer(stored(author.0)));
        sql.push_str(&format!(" AND messages.author_id = ?{}", values.len()));
    }
    if query.has_attachment {
        sql.push_str(" AND EXISTS (SELECT 1 FROM attachments WHERE message_id = messages.id)");
    }
    if let Some(before) = query.before {
        values.push(Value::Integer(stored(before.0)));
        sql.push_str(&format!(" AND messages_fts.rowid < ?{}", values.len()));
    }
    sql.push_str(" ORDER BY messages_fts.rowid DESC");

    let mut statement = connection.prepare(&sql)?;
    let mut rows = statement.query(params_from_iter(values))?;
    let mut messages = Vec::new();
    let mut stopped = false;
    loop {
        let row = match rows.next() {
            Ok(Some(row)) => row,
            Ok(None) => break,
            Err(error) if error.sqlite_error_code() == Some(ErrorCode::OperationInterrupted) => {
                stopped = true;
                break;
            }
            Err(error) => return Err(error.into()),
        };
        if stop() {
            stopped = true;
            break;
        }
        let matches = terms.phrases.is_empty() || {
            let text = row.get_ref(1)?.as_str().unwrap_or_default();
            terms.phrases_match(text, tokenizer)?
        };
        if matches {
            messages.push(MessageId(loaded(row.get(0)?)));
            // One more than asked for says whether there is more.
            if messages.len() > query.limit {
                break;
            }
        }
    }
    if stopped && messages.is_empty() {
        return Err(SearchError::OutOfTime);
    }
    let reached_end = !stopped && messages.len() <= query.limit;
    messages.truncate(query.limit);
    Ok(SearchHits {
        messages,
        reached_end,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terms(words: &str) -> Result<Option<Terms>, SearchError> {
        Terms::of(words, &Tokenizer::new().expect("a tokenizer"))
    }

    fn fts(words: &str) -> Option<String> {
        terms(words)
            .expect("few enough words")
            .map(|terms| terms.fts_query())
    }

    #[test]
    fn every_token_of_a_search_is_quoted_and_operators_are_just_words() {
        assert_eq!(fts("hello  World").as_deref(), Some("\"hello\" \"world\""));
        assert_eq!(
            fts("a OR b NOT c*").as_deref(),
            Some("\"a\" \"b\" \"c\" \"not\" \"or\"")
        );
        assert_eq!(fts("say \"hi\"").as_deref(), Some("\"hi\" \"say\""));
        assert_eq!(fts("  "), None);
        assert_eq!(fts("!!! ---"), None);
    }

    #[test]
    fn a_repeated_word_is_looked_up_once_whatever_its_case() {
        let found = terms("Fox fox FOX, fox-hole Fox-Hole")
            .expect("few enough words")
            .expect("words");
        assert_eq!(found.tokens, ["fox", "hole"]);
        assert_eq!(found.phrases, [["fox", "hole"]]);
        assert!(matches!(terms(&"fox ".repeat(60)), Ok(Some(_))));
    }

    #[test]
    fn tokens_are_counted_as_the_index_counts_them() {
        let several: Vec<String> = (0..=MAX_SEARCH_TOKENS).map(|n| format!("w{n}")).collect();
        assert!(terms(&several[1..].join(" ")).is_ok());
        assert!(matches!(
            terms(&several.join(" ")),
            Err(SearchError::TooManyWords)
        ));
        // One word to a person, and the same token over and over.
        let within = vec!["a"; MAX_SEARCH_TOKENS].join("-");
        assert!(terms(&within).is_ok());
        assert!(matches!(
            terms(&format!("{within}-a")),
            Err(SearchError::TooManyWords)
        ));
    }

    #[test]
    fn a_word_of_several_tokens_matches_them_in_order_and_together() {
        let tokenizer = Tokenizer::new().expect("a tokenizer");
        let terms = Terms::of("re-Read", &tokenizer)
            .expect("few enough words")
            .expect("words");
        for (text, matches) in [
            ("please re-read this", true),
            ("RE: read this", true),
            ("read this, re that", false),
            ("re the read", false),
            ("", false),
        ] {
            assert_eq!(
                terms.phrases_match(text, &tokenizer).expect("tokens"),
                matches,
                "{text}"
            );
        }
    }
}
