//! The address reports go to.

use std::fmt;

/// The longest address read.
const MAX_LEN: usize = 256;

/// Why a text is not the address of a Sentry project. The text itself is not
/// in it: whoever logs this does not log the address.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DsnError {
    /// Longer than an address is.
    #[error("the address of the crash reports is too long")]
    TooLong,
    /// Neither `https`, nor `http` to this machine.
    #[error("the address of the crash reports does not begin with https://")]
    Scheme,
    /// Not `https://<key>@<host>/<project>`.
    #[error("the address of the crash reports is not https://<key>@<host>/<project>")]
    Form,
}

/// The address of a Sentry project: `https://<key>@<host>/<project>`.
///
/// The key only lets a program deliver reports. It is in every program that
/// sends any and is no secret of the user.
#[derive(Clone, PartialEq, Eq)]
pub struct Dsn {
    endpoint: String,
    key: String,
}

impl Dsn {
    /// Reads an address. `http` is taken for the loopback interface alone,
    /// where the tests listen.
    ///
    /// # Errors
    ///
    /// A [`DsnError`].
    pub fn parse(text: &str) -> Result<Self, DsnError> {
        let text = text.trim();
        if text.len() > MAX_LEN {
            return Err(DsnError::TooLong);
        }
        let (scheme, rest) = text.split_once("://").ok_or(DsnError::Form)?;
        let (key, rest) = rest.split_once('@').ok_or(DsnError::Form)?;
        let (host, path) = rest.split_once('/').ok_or(DsnError::Form)?;
        let project = path.trim_end_matches('/');
        let words = !key.is_empty()
            && key.bytes().all(|byte| byte.is_ascii_alphanumeric())
            && !project.is_empty()
            && project.bytes().all(|byte| byte.is_ascii_digit())
            && !host.is_empty()
            && host
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b".-:".contains(&byte));
        let name = host.split(':').next().unwrap_or_default();
        match scheme {
            _ if !words => Err(DsnError::Form),
            "https" => Ok(()),
            "http" if name == "127.0.0.1" => Ok(()),
            _ => Err(DsnError::Scheme),
        }?;
        Ok(Self {
            endpoint: format!("{scheme}://{host}/api/{project}/envelope/"),
            key: key.to_owned(),
        })
    }

    /// Where a report is delivered.
    pub(crate) fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// What a delivery is let in with.
    pub(crate) fn key(&self) -> &str {
        &self.key
    }
}

impl fmt::Debug for Dsn {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Dsn(..)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_says_where_and_with_what() {
        let dsn = Dsn::parse(" https://0a1b@o12.ingest.de.sentry.io/345 ").expect("an address");
        assert_eq!(
            dsn.endpoint(),
            "https://o12.ingest.de.sentry.io/api/345/envelope/"
        );
        assert_eq!(dsn.key(), "0a1b");
        assert!(!format!("{dsn:?}").contains("0a1b"));
        Dsn::parse("http://0a1b@127.0.0.1:8080/1").expect("the receiver of a test");
    }

    #[test]
    fn nothing_goes_over_an_open_line_or_to_half_an_address() {
        for (text, error) in [
            ("http://0a1b@example.org/1", DsnError::Scheme),
            ("http://0a1b@127.0.0.1.example.org/1", DsnError::Scheme),
            ("ftp://0a1b@example.org/1", DsnError::Scheme),
            ("", DsnError::Form),
            ("https://example.org/1", DsnError::Form),
            ("https://0a1b@example.org", DsnError::Form),
            ("https://0a1b@example.org/one", DsnError::Form),
            ("https://0a1b@example.org/1/2", DsnError::Form),
            ("https://0a:1b@example.org/1", DsnError::Form),
            ("https://0a1b@/1", DsnError::Form),
        ] {
            assert_eq!(Dsn::parse(text), Err(error), "{text}");
        }
        let long = format!("https://0a1b@{}/1", "a".repeat(300));
        assert_eq!(Dsn::parse(&long), Err(DsnError::TooLong));
    }
}
