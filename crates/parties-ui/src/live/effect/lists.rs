//! The lists of the party settings: what is asked for, and what it brought.

use parties_proto::v2;

/// The lists of the party settings that a bulk request fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageKind {
    Members,
    JoinCodes,
    Bans,
    Audit,
}

/// One bulk request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    /// Members with an id greater than this one.
    Members {
        after: u64,
    },
    /// Every join code the user may see, the used ones included.
    JoinCodes,
    Bans,
    /// Audit entries before this one; 0 for the newest.
    Audit {
        before: u64,
    },
}

/// The rows a bulk request brought.
#[derive(Clone, Debug, PartialEq)]
pub enum Rows {
    Members { after: u64, page: v2::MemberPage },
    JoinCodes(v2::JoinCodePage),
    Bans(v2::BanPage),
    Audit { before: u64, page: v2::AuditPage },
}
