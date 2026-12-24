//! `[log]`: how much is logged, and in which form.

use super::{ConfigError, Problem, error};

/// How much the server logs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogLevel {
    /// Only errors.
    Error,
    /// Errors and warnings.
    Warn,
    /// The default.
    Info,
    /// For debugging.
    Debug,
    /// Everything.
    Trace,
}

impl LogLevel {
    fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "error" => Self::Error,
            "warn" => Self::Warn,
            "info" => Self::Info,
            "debug" => Self::Debug,
            "trace" => Self::Trace,
            _ => return None,
        })
    }
}

/// How log lines are written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogFormat {
    /// For people.
    Text,
    /// One JSON object per line, for log collectors.
    Json,
}

pub(super) fn level(text: &str, key: &str) -> Result<LogLevel, ConfigError> {
    LogLevel::parse(text).ok_or_else(|| {
        error(
            key,
            Problem::Invalid("one of \"error\", \"warn\", \"info\", \"debug\", \"trace\""),
        )
    })
}

pub(super) fn format(text: &str, key: &str) -> Result<LogFormat, ConfigError> {
    match text {
        "text" => Ok(LogFormat::Text),
        "json" => Ok(LogFormat::Json),
        _ => Err(error(key, Problem::Invalid("\"text\" or \"json\""))),
    }
}
