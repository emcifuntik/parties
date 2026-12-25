//! Mentions: the list of the composer, what goes out for a name, and what a
//! channel counts.

use super::*;

/// The rows of the mention list, as the projection has it: who, the name,
/// and the line beside it.
fn offered(sources: &Sources, view: &ViewState) -> Vec<(MentionTarget, String, String)> {
    project(sources, view, NOW)
        .mention
        .map(|picker| picker.rows)
        .unwrap_or_default()
        .into_iter()
        .map(|row| (row.target, row.name, row.detail))
        .collect()
}

/// The names of the rows of the mention list.
fn offered_names(sources: &Sources, view: &ViewState) -> Vec<String> {
    offered(sources, view)
        .into_iter()
        .map(|row| row.1)
        .collect()
}

/// The composer writes `text` and has its caret at the end of it.
fn typing(view: &mut ViewState, sources: &Sources, text: &str) {
    text.clone_into(&mut view.draft);
    let query = MentionQuery::at(text, text.len());
    go(view, sources, Command::SetMentionQuery(query));
}

/// A party with more people in it: Sara, who goes by "Zaza" here; Sam,
/// who cannot see #general; a role anybody may mention, and two only
/// those who may mention everyone can.
fn crowd() -> (Sources, ViewState) {
    let (mut sources, view) = talking(vec![message(1, JONAS, "one")]);
    let party = data(&mut sources);
    let mut sara = member(9, "Sara Lund");
    sara.nickname = "Zaza".to_owned();
    let mut sam = member(10, "Sam");
    sam.role_ids = vec![300];
    party.members = table(
        vec![member(ME, "Mila"), member(JONAS, "Jonas"), sara, sam],
        |member| member.user_id,
    );
    let mut helpers = role(200, "Helpers", 2, Permissions::EMPTY);
    helpers.mentionable = true;
    let staff = role(201, "Staff", 3, Permissions::EMPTY);
    let sandbox = role(300, "Sandbox", 1, Permissions::EMPTY);
    let everyone = role(
        EVERYONE,
        "everyone",
        0,
        Permissions::VIEW_CHANNEL | Permissions::SEND_MESSAGES,
    );
    party.roles = table(vec![everyone, helpers, staff, sandbox], |role| role.id);
    // The role of Sam does not see #general.
    let mut general = channel(GENERAL, ChannelKind::Text, "general");
    general.overwrites = vec![v2::Overwrite {
        allow: 0,
        deny: Permissions::VIEW_CHANNEL.bits(),
        target: Some(v2::overwrite::Target::RoleId(300)),
    }];
    party.channels = table(
        vec![channel(LOBBY, ChannelKind::Voice, "Lobby"), general],
        |channel| channel.id,
    );
    (sources, view)
}

#[test]
fn the_mention_list_offers_who_can_read_the_channel() {
    let (mut sources, mut view) = crowd();
    assert_eq!(project(&sources, &view, NOW).mention, None);

    // An `@` alone: everybody who can read the channel, by name, the user
    // aside; then the role anybody may mention. Sam cannot see the
    // channel, a role that is not for everybody is not offered, and
    // neither is "everyone".
    typing(&mut view, &sources, "@");
    let member_of = |id: u64| MentionTarget::Member(UserId(id));
    assert_eq!(
        offered(&sources, &view),
        [
            (member_of(JONAS), "Jonas".to_owned(), String::new()),
            // The name she goes by here, and the one she gave herself.
            (member_of(9), "Zaza".to_owned(), "Sara Lund".to_owned()),
            (
                MentionTarget::Role(RoleId(200)),
                "Helpers".to_owned(),
                "Role".to_owned()
            ),
        ]
    );
    let picker = project(&sources, &view, NOW).mention.expect("the list");
    assert_eq!((picker.query.start, picker.selected), (0, 0));
    assert!(picker.rows[0].avatar.is_some() && picker.rows[2].avatar.is_none());

    // What is typed narrows it, whatever its case, by either name.
    typing(&mut view, &sources, "hi @ZA");
    assert_eq!(offered_names(&sources, &view), ["Zaza"]);
    typing(&mut view, &sources, "hi @lund");
    assert_eq!(offered(&sources, &view)[0].0, member_of(9));
    // A name that starts with the text comes before one that holds it.
    typing(&mut view, &sources, "@a");
    assert_eq!(offered_names(&sources, &view), ["Jonas", "Zaza"]);
    typing(&mut view, &sources, "@z");
    assert_eq!(offered_names(&sources, &view), ["Zaza"]);
    // Nobody: the list has no rows, and the state still says what was
    // asked, so that the composer does not ask again.
    typing(&mut view, &sources, "@nobody");
    let picker = project(&sources, &view, NOW).mention.expect("the query");
    assert!(picker.rows.is_empty());
    assert_eq!(picker.query.text, "nobody");
    // The text is no mention any more.
    typing(&mut view, &sources, "plain");
    assert_eq!(project(&sources, &view, NOW).mention, None);

    // Who may mention everyone is offered every role and everyone.
    {
        let party = data(&mut sources);
        let mut roles: Vec<v2::Role> = party.roles.values().map(|role| (**role).clone()).collect();
        for role in &mut roles {
            if role.id == EVERYONE {
                role.permissions |= Permissions::MENTION_EVERYONE.bits();
            }
        }
        party.roles = table(roles, |role| role.id);
    }
    typing(&mut view, &sources, "@");
    assert_eq!(
        offered_names(&sources, &view),
        ["Jonas", "Zaza", "Helpers", "Sandbox", "Staff", "everyone"]
    );
    assert_eq!(
        offered(&sources, &view)
            .last()
            .map(|row| (row.0, row.2.clone())),
        Some((
            MentionTarget::Everyone,
            "Everyone in this channel".to_owned()
        ))
    );
    // What the party computed for the channel wins over what the window
    // resolves itself.
    data(&mut sources).channel_permissions = Arc::new(BTreeMap::from([(
        GENERAL,
        Permissions::VIEW_CHANNEL | Permissions::SEND_MESSAGES,
    )]));
    typing(&mut view, &sources, "@e");
    assert_eq!(offered_names(&sources, &view), ["Helpers"]);
}

#[test]
fn the_list_shows_no_more_rows_than_it_has_room_for() {
    let (mut sources, mut view) = crowd();
    let party = data(&mut sources);
    let mut members = vec![member(ME, "Mila")];
    members.extend((0..40).map(|n| member(1000 + n, &format!("Guest {n:02}"))));
    party.members = table(members, |member| member.user_id);
    typing(&mut view, &sources, "@g");
    let rows = offered_names(&sources, &view);
    assert_eq!(rows.len(), MentionPicker::MAX_ROWS);
    assert_eq!(
        (rows[0].as_str(), rows[7].as_str()),
        ("Guest 00", "Guest 07")
    );
    // A text that is longer than a name is not kept as a mention.
    let long = "x".repeat(MentionQuery::MAX_CHARS + 1);
    go(
        &mut view,
        &sources,
        Command::SetMentionQuery(Some(MentionQuery {
            start: 0,
            text: long,
        })),
    );
    assert_eq!(view.mention, None);
}

#[test]
fn a_row_of_the_list_is_moved_to_taken_and_closed() {
    let (sources, mut view) = crowd();
    typing(&mut view, &sources, "hello @");
    // Down and up go round.
    let selected = |sources: &Sources, view: &ViewState| {
        project(sources, view, NOW)
            .mention
            .expect("the list")
            .selected
    };
    go(&mut view, &sources, Command::MoveMention(1));
    assert_eq!(selected(&sources, &view), 1);
    go(&mut view, &sources, Command::MoveMention(1));
    go(&mut view, &sources, Command::MoveMention(1));
    assert_eq!(selected(&sources, &view), 0);
    go(&mut view, &sources, Command::MoveMention(-1));
    assert_eq!(selected(&sources, &view), 2);
    go(&mut view, &sources, Command::MoveMention(-1));
    assert_eq!(selected(&sources, &view), 1);

    // Enter takes the chosen row: its name stands where the `@` stood,
    // and the list is gone.
    go(&mut view, &sources, Command::PickMention(None));
    assert_eq!(view.draft, "hello @Zaza ");
    // What is held is the mention as it is written, closed: the composer
    // asks nothing while the user types on behind the name.
    assert_eq!(
        view.mention,
        Some(MentionAsk {
            query: MentionQuery::at("hello @Zaza ", 12).expect("the name"),
            selected: 0,
            closed: true,
        })
    );
    assert!(offered(&sources, &view).is_empty());
    assert_eq!(
        view.picked,
        [Picked {
            text: "@Zaza".to_owned(),
            target: MentionTarget::Member(UserId(9)),
            notify: true,
        }]
    );

    // A press takes the row that was pressed, in the middle of a text.
    "hello @Zaza and @jo too".clone_into(&mut view.draft);
    go(
        &mut view,
        &sources,
        Command::SetMentionQuery(MentionQuery::at("hello @Zaza and @jo too", 19)),
    );
    go(&mut view, &sources, Command::PickMention(Some(0)));
    assert_eq!(view.draft, "hello @Zaza and @Jonas too");
    assert_eq!(view.picked.len(), 2);
    // A place that is not in the list takes nothing and closes it.
    typing(&mut view, &sources, "@");
    go(&mut view, &sources, Command::PickMention(Some(40)));
    assert_eq!((view.draft.as_str(), &view.mention), ("@", &None));

    // Escape closes the list for the mention it was open for; the text
    // stays, and the keys are the composer's again.
    typing(&mut view, &sources, "@z");
    assert_eq!(offered(&sources, &view).len(), 1);
    go(&mut view, &sources, Command::CloseMentions);
    assert!(offered(&sources, &view).is_empty());
    assert_eq!(view.draft, "@z");
    go(&mut view, &sources, Command::MoveMention(1));
    go(&mut view, &sources, Command::PickMention(None));
    assert_eq!(view.draft, "@z");
    // Another text opens it again.
    typing(&mut view, &sources, "@za");
    assert_eq!(offered(&sources, &view).len(), 1);

    // The list belongs to its chat: leaving the channel closes it and
    // forgets who was named.
    view.leave_chat();
    assert_eq!((&view.mention, view.picked.len()), (&None, 0));
}

#[test]
fn what_goes_out_names_members_where_the_composer_shows_names() {
    let pick = |text: &str, target| Picked {
        text: text.to_owned(),
        target,
        notify: true,
    };
    let jonas = pick("@Jonas", MentionTarget::Member(UserId(JONAS)));
    let helpers = pick("@Helpers", MentionTarget::Role(RoleId(200)));
    let everyone = pick("@everyone", MentionTarget::Everyone);
    let mentions = |users: &[u64], roles: &[u64], everyone| v2::Mentions {
        user_ids: users.to_vec(),
        role_ids: roles.to_vec(),
        everyone,
    };

    // Nothing was taken from the list: the text is the text.
    assert_eq!(
        written("hi @Jonas", &[]),
        ("hi @Jonas".to_owned(), mentions(&[], &[], false))
    );
    let picked = [jonas.clone(), helpers, everyone];
    assert_eq!(
        written("@Jonas and @Helpers: look, @everyone!", &picked),
        (
            "<@8> and <@&200>: look, @everyone!".to_owned(),
            mentions(&[JONAS], &[200], true)
        )
    );
    // A name the user took out again notifies nobody; one that stands
    // twice is listed once.
    assert_eq!(
        written("@Jonas, @Jonas?", &picked),
        ("<@8>, <@8>?".to_owned(), mentions(&[JONAS], &[], false))
    );
    // A name is a whole word: "@Jonasson" is somebody else, or nobody.
    assert_eq!(
        written("@Jonasson and me@Jonas.", core::slice::from_ref(&jonas)),
        (
            "@Jonasson and me<@8>.".to_owned(),
            mentions(&[JONAS], &[], false)
        )
    );
    // Of two names that stand at a place, the longer one does.
    let long = pick("@Jonas K", MentionTarget::Member(UserId(77)));
    assert_eq!(
        written("@Jonas K and @Jonas", &[jonas.clone(), long]),
        (
            "<@77> and <@8>".to_owned(),
            mentions(&[77, JONAS], &[], false)
        )
    );
    // Two members who go by the same name each have their place, in the
    // order they were taken.
    let other = pick("@Jonas", MentionTarget::Member(UserId(78)));
    assert_eq!(
        written("@Jonas @Jonas @Jonas", &[jonas.clone(), other]),
        (
            "<@8> <@78> <@78>".to_owned(),
            mentions(&[JONAS, 78], &[], false)
        )
    );
    // A place that notified nobody in the message being changed still
    // notifies nobody.
    let quiet = Picked {
        notify: false,
        ..jonas
    };
    assert_eq!(
        written("see @Jonas", &[quiet]),
        ("see <@8>".to_owned(), mentions(&[], &[], false))
    );
    // Text of any script, and a sign at the very end.
    assert_eq!(
        written("привет @ и @", &[]),
        ("привет @ и @".to_owned(), mentions(&[], &[], false))
    );
}

#[test]
fn a_message_with_a_mention_is_sent_edited_and_given_back() {
    let (sources, mut view) = crowd();
    typing(&mut view, &sources, "ping @jo");
    go(&mut view, &sources, Command::PickMention(None));
    view.draft.push_str("and @Zaza by hand");
    let effects = go(&mut view, &sources, Command::SendDraft);
    let ChatCall::Send {
        text,
        mentions,
        draft,
        ..
    } = the_call(&effects)
    else {
        panic!("a message was expected");
    };
    // Jonas was taken from the list; "Zaza" was typed, and is text.
    assert_eq!(text, "ping <@8> and @Zaza by hand");
    assert_eq!(mentions.user_ids, [JONAS]);
    assert_eq!(draft.text, "ping @Jonas and @Zaza by hand");
    assert_eq!((view.draft.as_str(), view.picked.len()), ("", 0));

    // The party does not take it: the composer holds it again, with who
    // was named, so that the second attempt names them too.
    done(
        &mut view,
        &sources,
        ChatDone::NotSent {
            draft: draft.clone(),
            reply_to: None,
            error: ChatError::TooManyUnsent,
        },
    );
    assert_eq!(view.draft, "ping @Jonas and @Zaza by hand");
    let again = go(&mut view, &sources, Command::SendDraft);
    assert!(matches!(
        the_call(&again),
        ChatCall::Send { mentions, .. } if mentions.user_ids == [JONAS]
    ));

    // The user's own message with a mention, a place that names somebody
    // the message did not list, and everyone.
    let mut mine = message(5, ME, "<@8>, <@9> and @everyone: lunch?");
    mine.mentions = v2::Mentions {
        user_ids: vec![JONAS],
        role_ids: Vec::new(),
        everyone: true,
    };
    let mut sources = sources;
    data(&mut sources)
        .chats
        .insert(GENERAL, chat(GENERAL, vec![mine]));
    go(&mut view, &sources, Command::EditMessage(MessageId(5)));
    assert_eq!(view.draft, "@Jonas, @Zaza and @everyone: lunch?");
    // A new name from the list is added to those it had; the place that
    // notified nobody stays one.
    let text = "@Jonas, @Zaza and @everyone: lunch? @".to_owned();
    typing(&mut view, &sources, &text);
    go(&mut view, &sources, Command::PickMention(Some(2)));
    assert_eq!(view.draft, "@Jonas, @Zaza and @everyone: lunch? @Helpers ");
    let effects = go(&mut view, &sources, Command::SendDraft);
    let ChatCall::Edit {
        message: 5,
        text,
        mentions,
        ..
    } = the_call(&effects)
    else {
        panic!("an edit was expected");
    };
    assert_eq!(text, "<@8>, <@9> and @everyone: lunch? <@&200>");
    assert_eq!(
        mentions,
        &v2::Mentions {
            user_ids: vec![JONAS],
            role_ids: vec![200],
            everyone: true,
        }
    );
    // Taking "everyone" out of the text takes it out of the mentions.
    go(&mut view, &sources, Command::EditMessage(MessageId(5)));
    view.draft = "@Jonas: lunch?".to_owned();
    let effects = go(&mut view, &sources, Command::SendDraft);
    assert!(matches!(
        the_call(&effects),
        ChatCall::Edit { text, mentions, .. }
            if text == "<@8>: lunch?" && !mentions.everyone && mentions.user_ids == [JONAS]
    ));
}

#[test]
fn a_message_names_fifty_members_and_roles_at_most() {
    let (mut sources, mut view) = crowd();
    let party = data(&mut sources);
    let mut members = vec![member(ME, "Mila")];
    members.extend((0..60).map(|n| member(1000 + n, &format!("G{n:02}"))));
    party.members = table(members, |member| member.user_id);
    for n in 0..MAX_PICKED_MENTIONS {
        let text = format!("{}@G{n:02}", view.draft);
        typing(&mut view, &sources, &text);
        go(&mut view, &sources, Command::PickMention(Some(0)));
    }
    assert_eq!(view.picked.len(), MAX_PICKED_MENTIONS);
    assert!(view.toasts.is_empty());
    let before = view.draft.clone();
    let text = format!("{before}@G55");
    typing(&mut view, &sources, &text);
    go(&mut view, &sources, Command::PickMention(Some(0)));
    // One more is not put into the text, and the notice says why.
    assert_eq!(view.draft, text);
    assert_eq!(
        texts(&view),
        [(
            "A message mentions fifty members and roles at most.",
            ToastKind::Failed
        )]
    );
    // A name that was taken out of the text makes room again.
    let shorter = before.replacen("@G00 ", "", 1);
    let text = format!("{shorter}@G55");
    typing(&mut view, &sources, &text);
    go(&mut view, &sources, Command::PickMention(Some(0)));
    assert_eq!(view.draft, format!("{shorter}@G55 "));
    assert_eq!(view.picked.len(), MAX_PICKED_MENTIONS);
}

#[test]
fn a_channel_counts_its_unread_mentions_and_a_message_says_that_it_names_the_user() {
    let mut named = message(2, JONAS, "hey <@7>");
    named.mentions_me = true;
    let (mut sources, view) = talking(vec![message(1, JONAS, "one"), named]);
    data(&mut sources).read_states = table(
        vec![v2::ReadState {
            channel_id: GENERAL,
            last_read_id: 1,
            last_message_id: 2,
            mention_count: 3,
        }],
        |marker| marker.channel_id,
    );
    let state = project(&sources, &view, NOW);
    let general = &state.text_channels[0];
    assert_eq!(
        (general.unread, general.mentions, general.mention_badge()),
        (true, 3, Some("3".to_owned()))
    );
    assert_eq!(
        messages(&state.chat)
            .iter()
            .map(|row| (row.text.as_str(), row.mentions_me))
            .collect::<Vec<_>>(),
        [("one", false), ("hey @Mila", true)]
    );
    // A count beyond what a row shows is "99+"; none is no badge.
    let mut channel = general.clone();
    channel.mentions = 100;
    assert_eq!(channel.mention_badge().as_deref(), Some("99+"));
    channel.mentions = 99;
    assert_eq!(channel.mention_badge().as_deref(), Some("99"));
    channel.mentions = 0;
    assert_eq!(channel.mention_badge(), None);
}
