//! Strategies for the pages of bulk requests.

use parties_proto::v2::{
    AuditChange, AuditEntry, AuditPage, AuditTarget, Ban, BanPage, FormerMember, HistoryPage,
    MemberPage, PinsPage, SearchPage, response,
};
use proptest::collection::vec;
use proptest::option;
use proptest::prelude::*;
use proptest::strategy::Union;

use super::{enumeration, id, member, message, text};

/// The names of a few former members: as anywhere, what the wire carries
/// and not only what a server may say.
pub fn former_members() -> BoxedStrategy<Vec<FormerMember>> {
    vec(
        (id(), text(32)).prop_map(|(user_id, name)| FormerMember { user_id, name }),
        0..6,
    )
    .boxed()
}

/// A page of chat history of at most `max` messages.
pub fn history_page(max: usize) -> BoxedStrategy<HistoryPage> {
    (
        vec(message(), 0..=max),
        any::<[bool; 2]>(),
        former_members(),
    )
        .prop_map(|(messages, flags, former_members)| HistoryPage {
            messages,
            reached_start: flags[0],
            reached_end: flags[1],
            former_members,
        })
        .boxed()
}

fn audit_entry() -> BoxedStrategy<AuditEntry> {
    let target =
        (enumeration(), id(), text(20)).prop_map(|(kind, id, name)| AuditTarget { kind, id, name });
    let change =
        (text(12), text(30), text(30), any::<bool>()).prop_map(|(field, before, after, secret)| {
            AuditChange {
                field,
                before,
                after,
                secret,
            }
        });
    (
        id(),
        id(),
        enumeration(),
        option::of(target),
        vec(change, 0..4),
        text(40),
    )
        .prop_map(
            |(id, actor_id, action, target, changes, reason)| AuditEntry {
                id,
                actor_id,
                action,
                target,
                changes,
                reason,
            },
        )
        .boxed()
}

fn ban() -> BoxedStrategy<Ban> {
    (id(), id(), text(32), id(), text(40), any::<u64>())
        .prop_map(
            |(id, user_id, display_name, actor_id, reason, expires_at_ms)| Ban {
                id,
                user_id,
                display_name,
                actor_id,
                reason,
                expires_at_ms,
            },
        )
        .boxed()
}

/// The page of a bulk request, of any of the kinds whose entries are not
/// pieces of a picture.
pub fn bulk_page() -> BoxedStrategy<response::Payload> {
    Union::new([
        history_page(12)
            .prop_map(response::Payload::FetchHistory)
            .boxed(),
        (vec(message(), 0..8), any::<bool>(), former_members())
            .prop_map(|(messages, reached_end, former_members)| {
                response::Payload::SearchMessages(SearchPage {
                    messages,
                    reached_end,
                    former_members,
                })
            })
            .boxed(),
        (vec(message(), 0..8), former_members())
            .prop_map(|(messages, former_members)| {
                response::Payload::FetchPins(PinsPage {
                    messages,
                    former_members,
                })
            })
            .boxed(),
        (vec(member(), 0..20), any::<bool>())
            .prop_map(|(members, reached_end)| {
                response::Payload::ListMembers(MemberPage {
                    members,
                    reached_end,
                })
            })
            .boxed(),
        (vec(ban(), 0..10), any::<bool>(), former_members())
            .prop_map(|(bans, reached_end, former_members)| {
                response::Payload::ListBans(BanPage {
                    bans,
                    reached_end,
                    former_members,
                })
            })
            .boxed(),
        (vec(audit_entry(), 0..10), any::<bool>(), former_members())
            .prop_map(|(entries, reached_end, former_members)| {
                response::Payload::FetchAuditLog(AuditPage {
                    entries,
                    reached_end,
                    former_members,
                })
            })
            .boxed(),
    ])
    .boxed()
}
