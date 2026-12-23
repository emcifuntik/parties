//! Where each window was when it was last closed.
//!
//! The store keeps the numbers the shell gives it and hands them back; the
//! shell decides their unit and whether a remembered position is still on a
//! screen. What is read back is only checked against the bounds of this
//! module: a row outside them reads as if the window had never been closed.

use rusqlite::{OptionalExtension, params};

use crate::db::Store;
use crate::error::StoreError;
use crate::limits::{MAX_WINDOW_OFFSET, MAX_WINDOW_SIDE};

/// A window of the client.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Window {
    /// The main window.
    Main,
    /// The window of a stream that was popped out.
    Stream,
}

impl Window {
    /// The stable name the database keeps.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Stream => "stream",
        }
    }
}

/// The place and size of a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowState {
    /// The top-left corner; `None` lets the system place the window.
    pub position: Option<(i32, i32)>,
    /// The width of the window when it is not maximised.
    pub width: u32,
    /// The height of the window when it is not maximised.
    pub height: u32,
    /// Whether the window was maximised.
    pub maximised: bool,
}

impl WindowState {
    /// Whether every number is within the bounds of this module: a side of
    /// 1 to [`MAX_WINDOW_SIDE`], a position within [`MAX_WINDOW_OFFSET`] of
    /// the origin.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        let side = 1..=MAX_WINDOW_SIDE;
        let offset = -MAX_WINDOW_OFFSET..=MAX_WINDOW_OFFSET;
        side.contains(&self.width)
            && side.contains(&self.height)
            && self
                .position
                .is_none_or(|(x, y)| offset.contains(&x) && offset.contains(&y))
    }
}

impl Store {
    /// Where a window was when it was last closed; `None` when it never
    /// was, or when the stored numbers are out of bounds.
    ///
    /// # Errors
    ///
    /// [`StoreError::Database`].
    pub fn window_state(&self, window: Window) -> Result<Option<WindowState>, StoreError> {
        type Stored = (Option<i64>, Option<i64>, i64, i64, bool);
        let stored: Option<Stored> = self
            .conn
            .query_row(
                "SELECT x, y, width, height, maximised FROM window_state WHERE window = ?1",
                [window.name()],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .optional()?;
        let Some((x, y, width, height, maximised)) = stored else {
            return Ok(None);
        };
        let position = match (x, y) {
            (Some(x), Some(y)) => match (i32::try_from(x), i32::try_from(y)) {
                (Ok(x), Ok(y)) => Some((x, y)),
                _ => return Ok(None),
            },
            _ => None,
        };
        let (Ok(width), Ok(height)) = (u32::try_from(width), u32::try_from(height)) else {
            return Ok(None);
        };
        let state = WindowState {
            position,
            width,
            height,
            maximised,
        };
        Ok(state.is_valid().then_some(state))
    }

    /// Remembers where a window is.
    ///
    /// # Errors
    ///
    /// [`StoreError::Value`] when [`WindowState::is_valid`] is false.
    pub fn set_window_state(
        &mut self,
        window: Window,
        state: &WindowState,
    ) -> Result<(), StoreError> {
        if !state.is_valid() {
            return Err(StoreError::Value {
                field: "window state",
            });
        }
        self.conn.execute(
            "INSERT INTO window_state (window, x, y, width, height, maximised) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
             ON CONFLICT (window) DO UPDATE SET x = excluded.x, y = excluded.y, \
                 width = excluded.width, height = excluded.height, \
                 maximised = excluded.maximised",
            params![
                window.name(),
                state.position.map(|(x, _)| x),
                state.position.map(|(_, y)| y),
                state.width,
                state.height,
                state.maximised,
            ],
        )?;
        Ok(())
    }
}
