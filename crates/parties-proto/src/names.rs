//! The names people go by in a party, and the names of those who are no
//! longer members (`docs/architecture/03-protocol-v2.md` section 5.6,
//! "Former members").
//!
//! A [`FormerMember`] travels beside what names the person: in the field
//! `former_members` of the pages of bulk requests, of the events
//! [`MessageCreated`], `MessageUpdated` (in its edit) and `JoinCodeChanged`,
//! and of [`MessageResult`]. The bound and the check of a name are here, so
//! that both sides have the same.

use std::borrow::Cow;

use crate::text;
use crate::v2::FormerMember;

/// How many former members a page names at most: enough for the authors, the
/// quoted authors and the notices of the longest page of messages, and for
/// more than a hundred people mentioned in them. A server names the first
/// ones; a client drops what is beyond it.
pub const MAX_FORMER_MEMBERS_PER_PAGE: usize = 512;

/// How many former members an event, or a result on the control stream,
/// names at most: more than a message and the one it quotes can name. A join
/// code can name a thousand people, whose names would not fit its frame.
pub const MAX_FORMER_MEMBERS_PER_EVENT: usize = 128;

/// The name a member goes by in a party: the nickname when one is set, the
/// display name otherwise
/// (`docs/architecture/13-profiles-access-and-hardware-keys.md` section 4).
#[must_use]
pub fn shown<'a>(display_name: &'a str, nickname: &'a str) -> &'a str {
    if nickname.is_empty() {
        display_name
    } else {
        nickname
    }
}

/// Who `former` is and the name to show for them, when the name is one a
/// member can have ([`text::display_name`]). `None` for anything else: a
/// server is not trusted, and a name it made up is not shown.
#[must_use]
pub fn checked(former: &FormerMember) -> Option<(u64, &str)> {
    match text::display_name(&former.name) {
        Ok(Cow::Borrowed(name)) if former.user_id != 0 && name == former.name => {
            Some((former.user_id, name))
        }
        _ => None,
    }
}
