//! The pages of the tabs: the head they share, and how they lie over each
//! other.
//!
//! A tab is a stack ([`StackOutlet`]): a page comes in over the one it was
//! opened from, and a finger from the edge takes it back.

use std::sync::atomic::{AtomicU64, Ordering};

use lurq::{
    app::{component::Component, ctx::Ctx, events::HistoryEvent},
    components::{Column, NavigationItem, Row, Stack, StackMotion, StackOutlet, StackOutletProps},
    layout::Alignment,
    node::Element,
    router::Routes,
};

use super::{
    buttons::icon_target,
    connection_lost::{self, lost_at, lost_in_front},
    frame::{Frame, MARGIN},
    navigation::Navigation,
    no_room::{NoRoom, no_party},
    own_room::OwnRoom,
    parties::Parties,
    party::Party,
    party_menu,
    places::{Place, Tab},
    room::Room,
};
use crate::{
    commands::Command,
    components::{control::Named, icon::Icon, surface::FILL, tokens, window_root::backdrop},
    model::PartyHeader,
    msg,
    theme::{Animated, Enter, TextRole, Tokens, typography::text},
    view_model::ShellModel,
};

/// The padding of a head that begins with its title.
const TITLE_MARGIN: f32 = 20.0;
/// How far the page under another gives way while that comes in, as a share
/// of the width, and how much darker it gets.
const PARALLAX: f32 = 0.3;
const DIM: f32 = 0.1;
/// How far a finger takes a page for it to go back, as a share of the width,
/// or how fast, in logical pixels a second.
const BACK_SHARE: f32 = 0.5;
const BACK_SPEED: f32 = 500.0;

/// The pages of `tab`, as its router knows them.
pub(super) fn routes(tab: Tab) -> Routes {
    let stack = |ctx: &mut Ctx| ctx.mount::<TabStack>(());
    Routes::new().layout("/", stack, move |routes| {
        Place::all()
            .filter(|place| place.tab() == tab)
            .fold(routes, |routes, place| {
                routes.route(place.path(), move |ctx| ctx.mount::<Page>(place))
            })
    })
}

/// Whether the toolkit fades the pages in and out itself: see
/// [`Motion::stacked`](crate::theme::Motion::stacked).
fn toolkit_fades(ctx: &Ctx) -> bool {
    ctx.window().system.reduce_motion
}

/// The stack of a tab. The toolkit changes from one tab to another at once:
/// the fade is of what holds the stack.
struct TabStack {
    /// The longest a page has taken so far, in milliseconds.
    longest: AtomicU64,
}

impl Component for TabStack {
    type Props = ();

    fn create(_ctx: &mut Ctx) -> Self {
        Self {
            longest: AtomicU64::new(0),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let motion = tokens(ctx).motion;
        let duration = motion.stacked(toolkit_fades(ctx));
        let moves = StackMotion {
            duration,
            parallax: PARALLAX,
            dim: DIM,
            back_share: BACK_SHARE,
            back_speed: BACK_SPEED,
            ..StackMotion::default()
        };
        // The toolkit drops a page that left after the time its stack was
        // made with: one made while motion was reduced would cut short a
        // longer way, and is made anew. It says what the system asks for
        // only after the first frame, so this happens in every start with
        // less motion, where there is nothing to lose yet.
        let millis = u64::try_from(duration.as_millis()).unwrap_or(u64::MAX);
        let longest = self
            .longest
            .fetch_max(millis, Ordering::Relaxed)
            .max(millis);
        Stack::new()
            .size(FILL, FILL)
            .entering(motion, Enter::Fade)
            .child(ctx.mount_keyed::<StackOutlet>(
                &longest.to_string(),
                StackOutletProps::new().motion(moves),
            ))
    }
}

/// What the head of a page says and offers.
struct Head {
    title: String,
    role: TextRole,
    /// The line under the title.
    line: Option<String>,
    /// The members of the party, opened from here.
    members: Option<Place>,
    /// The menu of the party is opened from here.
    has_menu: bool,
}

impl Head {
    /// The head of a page that is a view of its own.
    fn view(title: &str) -> Self {
        Self {
            title: title.to_owned(),
            role: TextRole::Display,
            line: None,
            members: None,
            has_menu: false,
        }
    }

    fn page(title: &str) -> Self {
        Self {
            role: TextRole::HeadingPage,
            ..Self::view(title)
        }
    }

    /// With a line under the title, where there is something to say in it.
    fn line(mut self, line: String) -> Self {
        self.line = Some(line).filter(|line| !line.is_empty());
        self
    }

    fn of(place: Place, model: &ShellModel) -> Self {
        match place {
            Place::YourParties => Self::view(msg::home_title()),
            Place::You => Self::view(msg::settings_group_you()),
            Place::Party => {
                let party = model.party();
                Self {
                    members: Some(Place::PartyMembers),
                    has_menu: party_menu::has_rows(model),
                    ..Self::page(&party.name).line(online(&party))
                }
            }
            Place::PartyMembers | Place::RoomMembers => Self::page(msg::control_members()),
            Place::Room => {
                let me = model.me();
                let room = me.room_here();
                let title = room.map_or(msg::phone_tab_room(), |room| &room.name);
                Self {
                    members: room.map(|_| Place::RoomMembers),
                    ..Self::page(title).line(room_line(model))
                }
            }
            Place::Channels => Self::page(msg::control_chat()).line(model.party().name),
            Place::Channel => Self::page(&model.chat().name).line(model.party().name),
            Place::Settings(page) => Self::page(page.label()),
        }
    }
}

/// "12 of 64 online"; nothing while no party is in front.
fn online(party: &PartyHeader) -> String {
    if party.capacity == 0 {
        return String::new();
    }
    msg::channels_online(party.online, party.capacity)
}

/// The party, and how many are in the user's own room if they are in one.
fn room_line(model: &ShellModel) -> String {
    let party = model.party().name;
    match OwnRoom::of(model) {
        Some(own) => msg::phone_room_line(&party, &msg::home_people(own.room.members.len())),
        None => party,
    }
}

/// One page: its head, and under it the room for its content.
struct Page;

impl Component for Page {
    type Props = Place;

    fn create(_ctx: &mut Ctx) -> Self {
        Self
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let place = *ctx.props::<Place>();
        let tokens = tokens(ctx);
        let frame = Frame::of(ctx);
        // The shell gives it to everything in it.
        let Some(navigation) = ctx.use_context::<Navigation>() else {
            return Element::new();
        };
        let head = Head::of(place, navigation.model());
        let lost = lost_at(place, &navigation);
        let content = content(ctx, &tokens, &frame, &navigation, place);
        // The toolkit takes a finger from the edge only on a page that said
        // what it is.
        ctx.navigation_item(NavigationItem::new(head.title.clone()));
        let column = Column::new()
            .id(page_id(place))
            .size(FILL, FILL)
            .padding_top(frame.top)
            .padding_left(frame.left)
            .padding_right(frame.right)
            .padding_bottom(frame.under_page())
            .child(head_row(&tokens, &frame, &navigation, place, head))
            .child(
                connection_lost::under(&tokens, &frame, lost.as_ref(), content).id("phone-content"),
            );
        let page = Stack::new()
            .size(FILL, FILL)
            // A page that was left is opened anew, not found again: the
            // routers of the toolkit would bring it back past the state.
            .on_history_forward(|_: HistoryEvent| {})
            // The toolkit asks a page before the stack it is in: a layer
            // over the page is left first.
            .on_history_back(move |event: HistoryEvent| {
                if !navigation.back() {
                    event.pass_on();
                }
            });
        if place.is_root() {
            return page.child(column).into();
        }
        // What is over another page brings the backdrop with it, or the one
        // under it would show through while the two move. It lies where the
        // one of the window lies, so at rest nobody sees it.
        let ground = backdrop(&tokens.backdrop, frame.width, frame.height)
            .id("phone-page-backdrop")
            .absolute(0.0, 0.0, frame.width, frame.height)
            .pointer_events_none();
        let page = page.clip().child(ground).child(column);
        if toolkit_fades(ctx) {
            return page.into();
        }
        page.entering(tokens.motion, Enter::StackedPage).into()
    }
}

/// What `place` shows under its head.
fn content(
    ctx: &mut Ctx,
    tokens: &Tokens,
    frame: &Frame,
    navigation: &Navigation,
    place: Place,
) -> Element {
    let model = navigation.model();
    match place {
        Place::YourParties => ctx.mount::<Parties>(navigation.clone()),
        Place::Party => ctx.mount::<Party>(navigation.clone()),
        Place::Room | Place::Channels if model.switcher().connected.is_none() => {
            no_party(tokens, frame, navigation).into()
        }
        Place::Room if model.me().room_here().is_some() => ctx.mount::<Room>(navigation.clone()),
        // Who comes back to a room by themselves need not look for one.
        Place::Room if !comes_back(model) => ctx.mount::<NoRoom>(navigation.clone()),
        _ => Element::new(),
    }
}

/// Whether the user is put back into a voice room of the party in front once
/// it is there again.
fn comes_back(model: &ShellModel) -> bool {
    lost_in_front(model).is_some_and(|lost| lost.rejoin.is_some())
}

const fn page_id(place: Place) -> &'static str {
    match place {
        Place::YourParties => "phone-parties",
        Place::Party => "phone-party",
        Place::PartyMembers | Place::RoomMembers => "phone-members",
        Place::Room => "phone-room",
        Place::Channels => "phone-channels",
        Place::Channel => "phone-chat",
        Place::You => "phone-you",
        Place::Settings(_) => "phone-settings",
    }
}

fn head_row(
    tokens: &Tokens,
    frame: &Frame,
    navigation: &Navigation,
    place: Place,
    head: Head,
) -> Row {
    let plain = (tokens.control, tokens.text);
    let mut words = Column::new()
        .flex(1.0)
        .child(text(head.role, tokens.text, &head.title).id("phone-title"));
    if let Some(line) = &head.line {
        words = words.child(text(TextRole::Caption, tokens.text_muted, line).id("phone-line"));
    }
    let mut row = Row::new()
        .id("phone-head")
        .width(FILL)
        .height(frame.head())
        .padding_left(if place.is_root() {
            TITLE_MARGIN
        } else {
            MARGIN
        })
        .padding_right(if head.line.is_some() || !place.is_root() {
            MARGIN
        } else {
            TITLE_MARGIN
        })
        .spacing(MARGIN)
        .align_items(Alignment::Center);
    if !place.is_root() {
        let button = icon_target(tokens, plain, Icon::Previous)
            .id("phone-back")
            .on_click(navigation.on_press(|navigation| {
                navigation.close_page();
            }));
        row = row.child(button.named(msg::common_back()));
    }
    row = row.child(words);
    if let Some(members) = head.members {
        let button = icon_target(tokens, plain, Icon::Members)
            .id("phone-open-members")
            .on_click(navigation.on_press(move |navigation| {
                navigation.open(members);
            }));
        row = row.child(button.named(msg::control_members()));
    }
    if head.has_menu {
        let button = icon_target(tokens, plain, Icon::More)
            .id("phone-party-more")
            .on_click(navigation.model().command(Command::TogglePartyMenu));
        row = row.child(button.named(msg::control_party_menu()));
    }
    row
}
