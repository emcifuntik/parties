//! The images of messages the party does not have: what is fetched for
//! them, and how they are drawn.

use super::*;

/// The deliveries of a message the party does not have.
fn undelivered() -> [Sent; 2] {
    [Sent::Sending, not_sent()]
}

fn not_sent() -> Sent {
    Sent::Failed(ChatError::Request(RequestError::TimedOut))
}

/// The message `id` of the user, with one image.
fn own(id: u64, attachment: &v2::Attachment, delivery: Sent) -> ChatMessage {
    let mut row = message(id, ME, "");
    row.attachments = vec![attachment.clone()];
    row.delivery = delivery;
    row
}

/// The same file as `attachment`, uploaded again under another id.
fn again(attachment: &v2::Attachment, id: u64) -> v2::Attachment {
    v2::Attachment {
        id,
        ..attachment.clone()
    }
}

/// What the one image of the message `id` is drawn as.
fn drawn(sources: &Sources, view: &ViewState, id: u64) -> Attachment {
    drawn_as(sources, view, id).remove(0)
}

/// Whether it is the empty frame of a picture that is on its way.
fn is_frame(attachment: &Attachment) -> bool {
    matches!(attachment, Attachment::Image { picture: None, .. })
}

fn is_picture(attachment: &Attachment) -> bool {
    matches!(
        attachment,
        Attachment::Image {
            picture: Some(_),
            ..
        }
    )
}

/// Whether it is a file card, and whether the card offers the picture.
fn card(attachment: &Attachment) -> Option<bool> {
    match attachment {
        Attachment::File { can_show, .. } => Some(*can_show),
        Attachment::Image { .. } => None,
    }
}

fn deliver(sources: &mut Sources, attachment: &v2::Attachment, delivery: Sent) {
    let rows = vec![own(1, attachment, delivery)];
    data(sources).chats.insert(GENERAL, chat(GENERAL, rows));
}

/// The driver made this of the file: a copy, or nothing because the file
/// is no picture.
fn made(sources: &mut Sources, attachment: &v2::Attachment, copy: Option<Picture>) {
    data(sources).previews = Arc::new(BTreeMap::from([(hash_of(attachment), copy)]));
}

#[test]
fn a_file_is_wanted_once_a_message_that_names_it_is_delivered() {
    let png = image(1, "image/png", 1000);
    let (mut sources, view) = talking(Vec::new());
    for delivery in undelivered() {
        deliver(&mut sources, &png, delivery.clone());
        assert!(wanted_ids(&view, &sources).is_empty(), "{delivery:?}");
    }
    deliver(&mut sources, &png, Sent::Sent);
    assert_eq!(wanted_ids(&view, &sources), [1]);
}

#[test]
fn a_file_a_delivered_message_names_too_is_wanted_by_the_record_of_that_message() {
    let png = image(1, "image/png", 1000);
    for delivery in undelivered() {
        // The party hands out the file of the message it has, not the one
        // that was uploaded for the other.
        let newer = own(2, &again(&png, 70), delivery.clone());
        let (sources, view) = talking(vec![own(1, &png, Sent::Sent), newer]);
        assert_eq!(wanted_ids(&view, &sources), [1], "newer, {delivery:?}");
        let older = own(1, &again(&png, 70), delivery.clone());
        let (sources, view) = talking(vec![older, own(2, &png, Sent::Sent)]);
        assert_eq!(wanted_ids(&view, &sources), [1], "older, {delivery:?}");
    }
}

#[test]
fn nothing_is_wanted_that_is_not_drawn_as_a_picture() {
    // As many delivered images as are drawn, the oldest one sent again.
    let count = u64::try_from(MAX_SHOWN_PREVIEWS).unwrap();
    let with_newest = |attachment: v2::Attachment, delivery: Sent| {
        let mut rows: Vec<ChatMessage> = (1..=count)
            .map(|id| own(id, &image(id, "image/png", 1000), Sent::Sent))
            .collect();
        rows.push(own(count + 1, &attachment, delivery));
        talking(rows)
    };

    // The image of a message on its way is one of the newest: the oldest
    // gives way to it, and is neither drawn nor wanted.
    let new = image(200, "image/png", 1000);
    let (sources, view) = with_newest(new.clone(), Sent::Sending);
    let wanted: Vec<u64> = (2..=count).rev().collect();
    assert_eq!(wanted_ids(&view, &sources), wanted);
    assert!(is_frame(&drawn(&sources, &view, count + 1)));
    assert_eq!(card(&drawn(&sources, &view, 1)), Some(false));
    assert!(is_frame(&drawn(&sources, &view, 2)));

    // The image of one that was not sent takes no place.
    let (sources, view) = with_newest(new, not_sent());
    let wanted: Vec<u64> = (1..=count).rev().collect();
    assert_eq!(wanted_ids(&view, &sources), wanted);
    assert_eq!(card(&drawn(&sources, &view, count + 1)), Some(false));
    assert!(is_frame(&drawn(&sources, &view, 1)));

    // The oldest one, on its way again, is the newest: it is wanted first.
    let twin = again(&image(1, "image/png", 1000), 70);
    let (sources, view) = with_newest(twin, Sent::Sending);
    let wanted: Vec<u64> = core::iter::once(1).chain((2..=count).rev()).collect();
    assert_eq!(wanted_ids(&view, &sources), wanted);
}

#[test]
fn an_image_on_its_way_is_a_frame_and_one_that_was_not_sent_a_file_card() {
    let png = image(1, "image/png", 1000);
    let copy = Picture::from_bytes(vec![1, 2, 3]);
    let (mut sources, view) = talking(Vec::new());

    deliver(&mut sources, &png, Sent::Sending);
    assert!(is_frame(&drawn(&sources, &view, 1)));
    deliver(&mut sources, &png, not_sent());
    assert_eq!(card(&drawn(&sources, &view, 1)), Some(false));

    // The window has the picture from before: the message on its way shows
    // it, the one that was not sent does not.
    made(&mut sources, &png, Some(copy));
    assert_eq!(card(&drawn(&sources, &view, 1)), Some(false));
    deliver(&mut sources, &png, Sent::Sending);
    assert!(is_picture(&drawn(&sources, &view, 1)));

    // It is known to be no picture: there is nothing to wait for.
    made(&mut sources, &png, None);
    assert_eq!(card(&drawn(&sources, &view, 1)), Some(false));
}

#[test]
fn an_image_that_was_not_sent_is_drawn_like_the_same_file_of_a_delivered_message() {
    let png = image(1, "image/png", 1000);
    let lost = own(2, &again(&png, 70), not_sent());
    let (mut sources, view) = talking(vec![own(1, &png, Sent::Sent), lost.clone()]);
    assert!(is_frame(&drawn(&sources, &view, 2)));
    made(&mut sources, &png, Some(Picture::from_bytes(vec![1])));
    assert!(is_picture(&drawn(&sources, &view, 2)));

    // The same file in a message on its way is no reason: that one waits
    // for its own delivery.
    let sending = own(3, &again(&png, 71), Sent::Sending);
    let (sources, view) = talking(vec![lost, sending]);
    assert_eq!(card(&drawn(&sources, &view, 2)), Some(false));
    assert!(is_frame(&drawn(&sources, &view, 3)));
}

#[test]
fn with_images_off_only_the_card_of_a_delivered_message_offers_the_picture() {
    let png = image(1, "image/png", 1000);
    let (mut sources, mut view) = talking(Vec::new());
    show_images(&mut view, &mut sources, false);
    for delivery in undelivered() {
        deliver(&mut sources, &png, delivery.clone());
        assert_eq!(
            card(&drawn(&sources, &view, 1)),
            Some(false),
            "{delivery:?}"
        );
    }
    deliver(&mut sources, &png, Sent::Sent);
    assert_eq!(card(&drawn(&sources, &view, 1)), Some(true));
}
