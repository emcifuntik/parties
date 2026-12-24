//! The budgets of the rate classes, pinned, and which class a request
//! counts against (`docs/architecture/03-protocol-v2.md` section 9). Both
//! sides of a connection count by these.

use std::time::Duration;

use bytes::Bytes;
use parties_proto::limits::{LIGHT_PICTURE_FETCH, RateClass, RateLimit};
use parties_proto::request::rate_class;
use parties_proto::v2::client_frame::Body;
use parties_proto::v2::{
    AuditAction, AuditTarget, AuditTargetKind, FetchAuditLog, FetchPicture, ListMembers,
    SendMessage,
};

#[test]
fn rate_classes_are_pinned() {
    let second = Duration::from_secs(1);
    #[rustfmt::skip]
    let expected: &[(RateClass, u32, Duration, u32)] = &[
        (RateClass::Presence,        20, second,                 40),
        (RateClass::Join,            5, second,                  30),
        (RateClass::ChatSend,        10, Duration::from_secs(5), 12),
        (RateClass::Pages,           10, second,                 40),
        (RateClass::HeavyPages,      2, second,                  4),
        (RateClass::Search,          2, second,                  4),
        (RateClass::Admin,           10, second,                 40),
        (RateClass::KeyframeRequest, 4, second,                  4),
    ];
    assert_eq!(RateClass::ALL.len(), expected.len());
    for (&(class, count, period, burst), listed) in expected.iter().zip(RateClass::ALL) {
        assert_eq!(listed, class);
        assert_eq!(
            class.limit(),
            RateLimit {
                count,
                period,
                burst
            },
            "{class:?}"
        );
    }
    let interval = |class: RateClass| class.limit().interval();
    assert_eq!(interval(RateClass::Presence), Duration::from_millis(50));
    assert_eq!(interval(RateClass::ChatSend), second / 2);
    assert_eq!(
        RateLimit::per_second(4, 4).interval(),
        Duration::from_millis(250)
    );
}

fn members(query: &str, user_ids: &[u64], role_id: u64) -> Body {
    Body::ListMembers(ListMembers {
        query: query.to_owned(),
        user_ids: user_ids.to_vec(),
        role_id,
        ..ListMembers::default()
    })
}

fn audit(action: AuditAction, actor_id: u64, target: Option<(AuditTargetKind, u64)>) -> Body {
    Body::FetchAuditLog(FetchAuditLog {
        action: action as i32,
        actor_id,
        target: target.map(|(kind, id)| AuditTarget {
            kind: kind as i32,
            id,
            ..AuditTarget::default()
        }),
        ..FetchAuditLog::default()
    })
}

fn pictures(count: usize) -> Body {
    Body::FetchPicture(FetchPicture {
        sha512: vec![Bytes::new(); count],
    })
}

#[test]
fn a_read_that_goes_through_a_whole_table_is_a_heavy_one() {
    let any = AuditAction::Unspecified;
    let kick = AuditAction::MemberKicked;
    let channel = AuditTargetKind::Channel;
    let cases = [
        (members("", &[], 0), RateClass::Pages),
        (members("", &[], 5), RateClass::Pages),
        (members("mi", &[], 0), RateClass::HeavyPages),
        // The members named are looked up, and the query is not read.
        (members("mi", &[7], 0), RateClass::Pages),
        (audit(any, 0, None), RateClass::Pages),
        (audit(any, 7, None), RateClass::Pages),
        (audit(any, 0, Some((channel, 9))), RateClass::Pages),
        (audit(any, 0, Some((channel, 0))), RateClass::HeavyPages),
        (audit(kick, 0, None), RateClass::HeavyPages),
        (audit(kick, 7, None), RateClass::HeavyPages),
        (pictures(LIGHT_PICTURE_FETCH), RateClass::Pages),
        (pictures(LIGHT_PICTURE_FETCH + 1), RateClass::HeavyPages),
        // The class of any other request is that of its kind.
        (
            Body::SendMessage(SendMessage::default()),
            RateClass::ChatSend,
        ),
    ];
    for (body, class) in cases {
        assert_eq!(rate_class(&body), class, "{body:?}");
    }
}
