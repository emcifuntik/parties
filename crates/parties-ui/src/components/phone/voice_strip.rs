//! The voice strip over the tabs: the user is in a voice room, wherever in
//! the application they are.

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
    frame::{BAR_HEIGHT, GAP, MARGIN},
    navigation::Navigation,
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
        let mut leave = icon_target(&tokens, danger, Icon::Leave).id("phone-strip-leave");
        // The engine comes back to the room by itself, and to leave it now
        // would not keep it from that.
        leave = if lost {
            leave.opacity(INERT).off()
        } else {
            leave.on_click(felt(&model, &window, Command::LeaveRoom, Haptic::Light))
        };

        let row = Row::new()
            .size(FILL, FILL)
            .padding_left(MARGIN)
            .padding_right(GAP)
            .spacing(MARGIN)
            .align_items(Alignment::Center)
            .child(room_button(&tokens, &navigation, &me, lost))
            .child(mic.named(msg::voice_mic()))
            .child(leave.named(msg::voice_leave()));
        glass(&tokens.panel_reading, row)
            .id("phone-voice-strip")
            .width(FILL)
            .height(BAR_HEIGHT)
    }
}

/// Whether the party the user talks in is lost.
pub(super) fn is_lost(model: &ShellModel, me: &SelfState) -> bool {
    me.room.as_ref().is_some_and(|room| {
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

/// The picture and the words, which open the room.
fn room_button(tokens: &Tokens, navigation: &Navigation, me: &SelfState, lost: bool) -> Button {
    let look = AvatarLook::plain(PICTURE).speaking(speaks(navigation.model(), me));
    let (color, place) = if lost {
        (tokens.idle, msg::phone_trying_again().to_owned())
    } else {
        (tokens.text_muted, me.place())
    };
    control(tokens)
        .id("phone-strip-room")
        .flex(1.0)
        .height(FILL)
        .spacing(MARGIN)
        .align_items(Alignment::Center)
        .rounded(RADIUS_CONTROL)
        .on_click(navigation.on_press(Navigation::open_own_room))
        .child(avatar(tokens, &me.avatar, look))
        .child(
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
