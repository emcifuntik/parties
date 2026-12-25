//! The voice strip over the tabs: the user is in a voice room, or on the way
//! into one, wherever in the application they are.

use lurq::{
    app::{
        component::Component,
        ctx::Ctx,
        events::MouseEvent,
        window::{Haptic, WindowHandle},
    },
    components::{Button, Column, Row},
    layout::Alignment,
    node::Element,
};

use super::{
    buttons::icon_target,
    frame::{BAR_HEIGHT, Frame, GAP, MARGIN},
    navigation::Navigation,
    voice_notice::VoiceNotice,
};
use crate::{
    commands::Command,
    components::{
        avatar::{AvatarLook, avatar},
        control::{INERT, Named, Off, Said, control},
        icon::Icon,
        surface::{FILL, glass},
        tokens,
    },
    model::{RoomActivity, SelfState},
    msg,
    theme::{TextRole, Tokens, tokens::RADIUS_CONTROL, typography::text},
    view_model::ShellModel,
};

/// Side of the picture of the user.
const PICTURE: f32 = 36.0;

pub(super) struct VoiceStrip;

impl Component for VoiceStrip {
    type Props = Navigation;

    fn create(_ctx: &mut Ctx) -> Self {
        Self
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let navigation = ctx.props::<Navigation>().clone();
        let model = navigation.model().clone();
        let window = ctx.window();
        let me = model.me();
        let lost = is_lost(&model, &me);
        // Beside the tabs the words need all the room there is.
        let has_picture = !Frame::of(ctx).low;

        let mut mic = mic_button(&tokens, &me).id("phone-strip-mic");
        mic = if lost || me.server_muted {
            mic.opacity(INERT).off()
        } else {
            mic.on_click(felt(
                &model,
                &window,
                Command::ToggleMute,
                Haptic::Selection,
            ))
        };
        let danger = (tokens.control_danger, tokens.danger_icon);
        // Also while the party is lost: the engine comes back to the room by
        // itself, unless the room is given up.
        let leave = icon_target(&tokens, danger, Icon::Leave)
            .id("phone-strip-leave")
            .on_click(felt(&model, &window, Command::GiveUpRoom, Haptic::Light));

        let row = Row::new()
            .size(FILL, FILL)
            .padding_left(MARGIN)
            .padding_right(GAP)
            .spacing(MARGIN)
            .align_items(Alignment::Center)
            .child(room_button(&tokens, &navigation, &me, (lost, has_picture)))
            .child(mic.named(msg::voice_mic()))
            .child(leave.named(msg::voice_leave()));
        glass(&tokens.panel_reading, row)
            .id("phone-voice-strip")
            .width(FILL)
            .height(BAR_HEIGHT)
    }
}

/// Whether the party the user talks in, or is on the way to, is lost.
pub(super) fn is_lost(model: &ShellModel, me: &SelfState) -> bool {
    let room = me.room_ahead().or(me.room.as_ref());
    room.is_some_and(|room| {
        model
            .reconnecting()
            .is_some_and(|lost| lost.is_of(room.party_id))
    })
}

/// [`ShellModel::command`] with a tap of the device that the finger feels.
pub(super) fn felt(
    model: &ShellModel,
    window: &WindowHandle,
    command: Command,
    haptic: Haptic,
) -> impl Fn(MouseEvent) + Send + Sync + 'static {
    let (send, window) = (model.command(command), window.clone());
    move |event: MouseEvent| {
        window.haptic(haptic);
        send(event);
    }
}

/// Whether the user is heard in a room of the party in front.
fn speaks(model: &ShellModel, me: &SelfState) -> bool {
    model
        .voice_rooms()
        .iter()
        .flat_map(|room| &room.members)
        .any(|member| member.user == me.user && member.activity == RoomActivity::Speaking)
}

/// The picture, where there is room for it, and the words: they open the room.
fn room_button(
    tokens: &Tokens,
    navigation: &Navigation,
    me: &SelfState,
    (lost, has_picture): (bool, bool),
) -> Button {
    let (color, place) = if lost {
        (tokens.idle, msg::phone_trying_again().to_owned())
    } else if let Some(notice) = VoiceNotice::of(me) {
        (notice.color(tokens), notice.words().to_owned())
    } else {
        (tokens.text_muted, me.place())
    };
    let mut button = control(tokens)
        .id("phone-strip-room")
        .flex(1.0)
        .height(FILL)
        .spacing(MARGIN)
        .align_items(Alignment::Center)
        // The ring of who speaks hangs over the picture.
        .overflow_visible()
        .rounded(RADIUS_CONTROL)
        .on_click(navigation.on_press(Navigation::open_own_room));
    if has_picture {
        let is_heard = me.going_into.is_none() && speaks(navigation.model(), me);
        let look = AvatarLook::plain(PICTURE).speaking(is_heard);
        button = button.child(avatar(tokens, &me.avatar, look));
    }
    button.child(
        Column::new()
            .flex(1.0)
            .child(text(TextRole::BodyStrong, tokens.text, &me.name).id("phone-strip-name"))
            .child(text(TextRole::Caption, color, &place).id("phone-strip-place")),
    )
}

/// The microphone as it is: the caller says what a press does.
pub(super) fn mic_button(tokens: &Tokens, me: &SelfState) -> Button {
    let off = me.muted || me.server_muted;
    let button = if off {
        let danger = (tokens.control_danger, tokens.danger_icon);
        icon_target(tokens, danger, Icon::MicOff).class("off")
    } else {
        icon_target(tokens, (tokens.control, tokens.text), Icon::Mic)
    };
    button.switched(!off)
}
