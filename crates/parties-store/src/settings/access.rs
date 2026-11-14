//! How a group of settings is read from and written to the `settings`
//! table.
//!
//! A group lists its fields once, in [`Group::fields`]: the key of the row,
//! the field, and the bound of the value. The same list reads the group and
//! writes it, so a field cannot be written under one key and read under
//! another.
//!
//! | When a group is read | When a group is written |
//! |---|---|
//! | A missing row leaves the default | A value equal to the default removes its row |
//! | A number outside its range is brought to the nearest bound | The same, before it is written |
//! | A row of the wrong type, an unknown name or a text that does not fit leaves the default | A text that does not fit is an error, and nothing is written |

use std::collections::HashMap;
use std::ops::RangeInclusive;

use rusqlite::types::Value;
use rusqlite::{Connection, params};

use crate::error::StoreError;
use crate::text::check_name;

/// How many rows of one group are read. No group has that many fields; the
/// bound keeps a damaged table from being loaded whole.
const MAX_GROUP_ROWS: i64 = 256;

/// A setting that is one of a few named values.
pub(crate) trait Choice: Copy {
    /// The stable name the database keeps.
    fn name(self) -> &'static str;
    /// The value with that name.
    fn from_name(name: &str) -> Option<Self>;
}

/// A group of settings: the rows whose key starts with `PREFIX` and a dot.
pub(crate) trait Group: Default + Clone {
    const PREFIX: &'static str;

    /// Presents every field to `access`, each under its own key.
    fn fields(&mut self, access: &mut Access<'_>);
}

/// Either reads fields from rows or collects rows from fields.
pub(crate) enum Access<'a> {
    Read(&'a HashMap<String, Value>),
    Write(Writer),
}

/// The rows of a group that is being written.
#[derive(Default)]
pub(crate) struct Writer {
    /// `None` is a field without a value: its row is removed.
    rows: Vec<(&'static str, Option<Value>)>,
    /// The first field whose value cannot be stored.
    error: Option<StoreError>,
}

impl Access<'_> {
    fn push(&mut self, key: &'static str, value: Option<Value>) {
        if let Self::Write(writer) = self {
            writer.rows.push((key, value));
        }
    }

    fn fail(&mut self, error: StoreError) {
        if let Self::Write(writer) = self {
            writer.error.get_or_insert(error);
        }
    }

    fn stored(&self, key: &str) -> Option<&Value> {
        match self {
            Self::Read(values) => values.get(key),
            Self::Write(_) => None,
        }
    }

    const fn is_read(&self) -> bool {
        matches!(self, Self::Read(_))
    }

    /// A switch.
    pub(crate) fn bool(&mut self, key: &'static str, field: &mut bool) {
        if self.is_read() {
            if let Some(Value::Integer(value @ (0 | 1))) = self.stored(key) {
                *field = *value == 1;
            }
        } else {
            self.push(key, Some(Value::Integer(i64::from(*field))));
        }
    }

    /// A number within `range`.
    pub(crate) fn int<T>(&mut self, key: &'static str, field: &mut T, range: RangeInclusive<T>)
    where
        T: Copy + Ord + Into<i64> + TryFrom<i64>,
    {
        if self.is_read() {
            if let Some(Value::Integer(value)) = self.stored(key) {
                let bounded = (*value).clamp((*range.start()).into(), (*range.end()).into());
                if let Ok(bounded) = T::try_from(bounded) {
                    *field = bounded;
                }
            }
        } else {
            *field = (*field).clamp(*range.start(), *range.end());
            self.push(key, Some(Value::Integer((*field).into())));
        }
    }

    /// One of a few named values.
    pub(crate) fn choice<T: Choice>(&mut self, key: &'static str, field: &mut T) {
        if self.is_read() {
            if let Some(Value::Text(name)) = self.stored(key)
                && let Some(value) = T::from_name(name)
            {
                *field = value;
            }
        } else {
            self.push(key, Some(Value::Text(field.name().to_owned())));
        }
    }

    /// A text that may be absent: a device, a sound, a language. `what`
    /// names the field in an error.
    pub(crate) fn text(
        &mut self,
        key: &'static str,
        field: &mut Option<String>,
        what: &'static str,
        max_chars: usize,
    ) {
        if self.is_read() {
            if let Some(Value::Text(text)) = self.stored(key)
                && check_name(what, text, max_chars).is_ok()
            {
                *field = Some(text.clone());
            }
        } else {
            if let Some(text) = field
                && let Err(error) = check_name(what, text, max_chars)
            {
                self.fail(error);
            }
            self.push(key, field.clone().map(Value::Text));
        }
    }

    /// A text where empty means "not set": the display name.
    pub(crate) fn name(
        &mut self,
        key: &'static str,
        field: &mut String,
        what: &'static str,
        max_chars: usize,
    ) {
        let mut text = (!field.is_empty()).then(|| field.clone());
        self.text(key, &mut text, what, max_chars);
        if self.is_read()
            && let Some(text) = text
        {
            *field = text;
        }
    }

    /// A value with a text form of its own. `to_text` answers `None` for a
    /// value that has no row; `from_text` answers `None` for a text it does
    /// not understand.
    pub(crate) fn parsed<T>(
        &mut self,
        key: &'static str,
        field: &mut T,
        to_text: impl Fn(&T) -> Option<String>,
        from_text: impl Fn(&str) -> Option<T>,
    ) {
        if self.is_read() {
            if let Some(Value::Text(text)) = self.stored(key)
                && let Some(value) = from_text(text)
            {
                *field = value;
            }
        } else {
            self.push(key, to_text(field).map(Value::Text));
        }
    }
}

/// The rows a group would write.
fn rows<G: Group>(mut group: G) -> Result<Vec<(&'static str, Option<Value>)>, StoreError> {
    let mut access = Access::Write(Writer::default());
    group.fields(&mut access);
    match access {
        Access::Write(Writer {
            error: Some(error), ..
        }) => Err(error),
        Access::Write(writer) => Ok(writer.rows),
        // Made for writing two lines up.
        Access::Read(_) => Ok(Vec::new()),
    }
}

/// Reads a group. Every field that has no usable row keeps its default.
pub(crate) fn load<G: Group>(conn: &Connection) -> Result<G, StoreError> {
    // Every key of the group sorts between "prefix." and "prefix/": the
    // slash is the character after the dot.
    let first = format!("{}.", G::PREFIX);
    let end = format!("{}/", G::PREFIX);
    let mut statement = conn.prepare(
        "SELECT key, value FROM settings WHERE key >= ?1 AND key < ?2 ORDER BY key LIMIT ?3",
    )?;
    let stored = statement
        .query_map(params![first, end, MAX_GROUP_ROWS], |row| {
            let key: String = row.get(0)?;
            let value: Value = row.get(1)?;
            Ok((key, value))
        })?
        .map(|row| {
            let (key, value) = row?;
            // The query only returns keys that start with the prefix.
            let field = key.get(first.len()..).unwrap_or_default().to_owned();
            Ok((field, value))
        })
        .collect::<Result<HashMap<String, Value>, StoreError>>()?;

    let mut group = G::default();
    group.fields(&mut Access::Read(&stored));
    Ok(group)
}

/// Writes a group. For use inside a transaction: either every row of the
/// group is written or none.
pub(crate) fn save<G: Group>(conn: &Connection, group: &G) -> Result<(), StoreError> {
    let values = rows(group.clone())?;
    let defaults = rows(G::default())?;
    for ((field, value), (_, default)) in values.into_iter().zip(defaults) {
        let key = format!("{}.{field}", G::PREFIX);
        match value {
            Some(value) if Some(&value) != default.as_ref() => {
                conn.execute(
                    "INSERT INTO settings (key, value) VALUES (?1, ?2) \
                     ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                    params![key, value],
                )?;
            }
            _ => {
                conn.execute("DELETE FROM settings WHERE key = ?1", [key])?;
            }
        }
    }
    Ok(())
}
