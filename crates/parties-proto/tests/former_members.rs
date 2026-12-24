//! The names of former members on the wire (section 5.6): the bound, the
//! check of a name, and pages that carry them over their frames.

use parties_proto::bulk::{self, BulkCollector};
use parties_proto::limits::{
    MAX_BULK_FRAME_LEN, MAX_CONTROL_FRAME_LEN, MAX_DISPLAY_NAME_CHARS, MAX_JOIN_CODE_USES,
};
use parties_proto::names::{self, MAX_FORMER_MEMBERS_PER_EVENT, MAX_FORMER_MEMBERS_PER_PAGE};
use parties_proto::prost::Message as _;
use parties_proto::v2::{
    AuditEntry, AuditPage, Ban, BanPage, ClientFrame, Event, FetchAuditLog, FetchHistory,
    FetchPins, FormerMember, HistoryPage, JoinCode, JoinCodeChanged, JoinCodePage, ListBans,
    ListJoinCodes, Message, PinsPage, Response, SearchMessages, SearchPage, ServerFrame,
    client_frame::Body, event, response::Payload,
};

fn former(count: usize) -> Vec<FormerMember> {
    (1..)
        .take(count)
        .map(|user_id| FormerMember {
            user_id,
            name: format!("Somebody with a long name {user_id:04}"),
        })
        .collect()
}

fn collect(body: Body, frames: Vec<Response>) -> Option<Payload> {
    let request = ClientFrame {
        request_id: 5,
        reason: String::new(),
        body: Some(body),
    };
    let mut collector = BulkCollector::new(&request).expect("a bulk request");
    for frame in frames {
        collector.push(frame).expect("belongs to the page");
    }
    collector.finish().expect("a page").payload
}

#[test]
fn every_page_that_names_people_carries_the_names_of_those_who_are_gone() {
    let messages = vec![Message::default(); 3];
    let former_members = former(40);
    let pages = [
        (
            Body::FetchHistory(FetchHistory::default()),
            Payload::FetchHistory(HistoryPage {
                messages: messages.clone(),
                reached_start: true,
                reached_end: true,
                former_members: former_members.clone(),
            }),
        ),
        (
            Body::SearchMessages(SearchMessages::default()),
            Payload::SearchMessages(SearchPage {
                messages: messages.clone(),
                reached_end: true,
                former_members: former_members.clone(),
            }),
        ),
        (
            Body::FetchPins(FetchPins::default()),
            Payload::FetchPins(PinsPage {
                messages,
                former_members: former_members.clone(),
            }),
        ),
        (
            Body::ListBans(ListBans::default()),
            Payload::ListBans(BanPage {
                bans: vec![Ban::default(); 3],
                reached_end: true,
                former_members: former_members.clone(),
            }),
        ),
        (
            Body::ListJoinCodes(ListJoinCodes::default()),
            Payload::ListJoinCodes(JoinCodePage {
                join_codes: vec![JoinCode::default(); 3],
                reached_end: true,
                former_members: former_members.clone(),
            }),
        ),
        (
            Body::FetchAuditLog(FetchAuditLog::default()),
            Payload::FetchAuditLog(AuditPage {
                entries: vec![AuditEntry::default(); 3],
                reached_end: true,
                former_members,
            }),
        ),
    ];
    for (request, page) in pages {
        // Small frames, so that the names of each page take several.
        let frames = bulk::split_with(5, page.clone(), 256).expect("splits");
        assert!(frames.len() > 3, "{} frames", frames.len());
        assert!(frames.iter().all(|frame| frame.encoded_len() <= 256));
        assert_eq!(collect(request, frames), Some(page));
    }
}

#[test]
fn a_page_with_as_many_names_as_it_may_carry_fits_its_frames() {
    let page = HistoryPage {
        messages: vec![
            Message {
                text: "x".repeat(8000),
                ..Message::default()
            };
            100
        ],
        former_members: former(MAX_FORMER_MEMBERS_PER_PAGE),
        ..HistoryPage::default()
    };
    let frames = bulk::split(5, Payload::FetchHistory(page.clone())).expect("splits");
    assert!(
        frames
            .iter()
            .all(|frame| frame.encoded_len() <= MAX_BULK_FRAME_LEN)
    );
    let request = Body::FetchHistory(FetchHistory {
        limit: 100,
        ..FetchHistory::default()
    });
    assert_eq!(collect(request, frames), Some(Payload::FetchHistory(page)));
}

#[test]
fn a_client_keeps_no_more_names_than_a_page_may_carry() {
    // In one frame, and over many.
    for max_len in [MAX_BULK_FRAME_LEN, 256] {
        let page = PinsPage {
            messages: vec![Message::default()],
            former_members: former(MAX_FORMER_MEMBERS_PER_PAGE + 100),
        };
        let frames = bulk::split_with(5, Payload::FetchPins(page), max_len).expect("splits");
        let Some(Payload::FetchPins(kept)) = collect(Body::FetchPins(FetchPins::default()), frames)
        else {
            panic!("a page of pins");
        };
        assert_eq!(kept.messages.len(), 1);
        assert_eq!(kept.former_members, former(MAX_FORMER_MEMBERS_PER_PAGE));
    }
}

#[test]
fn a_name_is_shown_only_when_a_member_can_have_it() {
    let named = |user_id, name: &str| FormerMember {
        user_id,
        name: name.to_owned(),
    };
    assert_eq!(names::checked(&named(7, "Ada")), Some((7, "Ada")));
    for refused in [
        named(0, "Ada"),
        named(7, ""),
        named(7, "Ada "),
        named(7, "e\u{301}"),
        named(7, "Ada\u{202e}"),
        named(7, &"x".repeat(33)),
    ] {
        assert_eq!(names::checked(&refused), None, "{refused:?}");
    }
    assert_eq!(names::shown("Ada", "Countess"), "Countess");
    assert_eq!(names::shown("Ada", ""), "Ada");
}

#[test]
fn a_join_code_that_names_a_thousand_people_fits_a_control_frame() {
    let id = u64::MAX >> 1;
    let changed = JoinCodeChanged {
        join_code: Some(JoinCode {
            id,
            label: "\u{1F600}".repeat(64),
            creator_id: id,
            redeemed_by: vec![id; MAX_JOIN_CODE_USES as usize],
            ..JoinCode::default()
        }),
        former_members: vec![
            FormerMember {
                user_id: id,
                name: "\u{1F600}".repeat(MAX_DISPLAY_NAME_CHARS),
            };
            MAX_FORMER_MEMBERS_PER_EVENT
        ],
    };
    let frame = ServerFrame::from(Event {
        seq: u64::MAX,
        body: Some(event::Body::JoinCodeChanged(changed)),
    });
    assert!(frame.encoded_len() <= MAX_CONTROL_FRAME_LEN);
}
