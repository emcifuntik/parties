//! The Updates card of the App and notifications page: which releases the
//! client updates to, the version that runs and what is known about a newer
//! one, and the button that goes with it. A client without an updater has no
//! such card.
//!
//! "Features" lies over the card, in the end of its title line, and only
//! while a key is held (`docs/design/specs/update-features.md`): it takes no
//! room, so that nothing of the page moves with the key. Its place is always
//! there (`FeaturesPlace`); the button comes and goes in it.

use std::sync::atomic::{AtomicBool, Ordering};

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::{Button, Row, Stack},
    core::ElementRef,
    layout::{Alignment, layout_kind::Justify},
    node::{Element, HitTestBehavior},
};

use super::{
    control::{Grouped, Said, control},
    icon::Icon,
    party_settings::plain_button,
    settings::CARD_PADDING,
    settings_app::{ROW, TALL_ROW, setting, settings_card},
    settings_voice::{icon_text_button, radio_mark},
    surface::{FILL, surfaced},
    tokens,
};
use crate::{
    commands::Command,
    model::{UpdateChannel, UpdateState, Updates},
    msg,
    theme::{
        Animated, Enter, Exit, Surface, TextRole, Tokens, tokens::RADIUS_CONTROL, typography::text,
    },
    view_model::ShellModel,
};

const CHOICE_WIDTH: f32 = 104.0;
/// The button "Features" and how far under the edge of the card it begins:
/// its middle is the middle of the title line.
const FEATURES: f32 = 34.0;
const FEATURES_TOP: f32 = 21.0;

/// One update channel, as a small card with a radio mark.
fn channel_choice(
    tokens: &Tokens,
    model: &ShellModel,
    channel: UpdateChannel,
    current: bool,
) -> Button {
    let surface = if current {
        Surface {
            radius: RADIUS_CONTROL,
            ..tokens.block_lit
        }
    } else {
        tokens.card
    };
    let choice = surfaced!(
        control(tokens)
            .radio(current)
            .id(format!("app-channel-{}", channel.slug()))
            .min_width(CHOICE_WIDTH)
            .height(TALL_ROW)
            .padding_horizontal(12.0)
            .spacing(10.0)
            .align_items(Alignment::Center)
            .on_click(model.command(Command::SetUpdateChannel(channel))),
        surface
    )
    .child(radio_mark(tokens, current))
    .child(text(TextRole::Label, tokens.text, channel.label()));
    if current {
        choice.class("current")
    } else {
        choice
    }
}

/// The line under "Channel": which feature goes before the channel, or that
/// it is no more.
fn channel_hint(updates: &Updates) -> String {
    if let Some(feature) = &updates.feature {
        msg::app_update_channel_feature(feature.as_str())
    } else if let Some(feature) = &updates.removed {
        msg::app_update_channel_removed(feature.as_str(), updates.channel.label())
    } else {
        msg::app_update_channel_hint().to_owned()
    }
}

/// The card, with `features` over the end of its title line.
pub(crate) fn updates_card(
    tokens: &Tokens,
    model: &ShellModel,
    version: &str,
    updates: &Updates,
    features: Element,
) -> Stack {
    // With a feature neither of the two is what the client gets: a press on
    // either of them leaves it.
    let mut channels = Row::new().spacing(8.0).arrows();
    for channel in UpdateChannel::ALL {
        let current = updates.feature.is_none() && channel == updates.channel;
        channels = channels.child(channel_choice(tokens, model, channel, current));
    }
    let button = match updates.state {
        UpdateState::Ready(_) => {
            icon_text_button(tokens, Icon::Update, msg::common_restart_to_update())
                .id("app-restart-to-update")
                .on_click(model.command(Command::RestartToUpdate))
        }
        _ => icon_text_button(tokens, Icon::Refresh, msg::app_check_now())
            .id("app-check-now")
            .on_click(model.command(Command::CheckForUpdates)),
    };
    settings_card(
        tokens,
        "settings-updates",
        msg::app_updates(),
        vec![
            (
                setting(
                    tokens,
                    (msg::app_update_channel(), &channel_hint(updates)),
                    TextRole::Caption,
                    channels,
                    TALL_ROW,
                )
                .id("app-update-channel")
                .into(),
                TALL_ROW,
            ),
            (
                setting(
                    tokens,
                    (&msg::app_version(version), &updates.state.sentence()),
                    TextRole::Caption,
                    button.ref_element(model.update_button()),
                    ROW,
                )
                .id("app-updates")
                .into(),
                ROW,
            ),
        ],
    )
    .child(features)
}

/// Where the button "Features" is while its key is held.
///
/// The keyboard is not lost with the button: when the key goes up while the
/// button has it, or when a dialog closes that a key opened, it goes to the
/// button that is there, "Features" or the one of the version.
pub(crate) struct FeaturesPlace {
    button: ElementRef,
    /// What the last render showed.
    held: AtomicBool,
    dialog_open: AtomicBool,
}

impl Component for FeaturesPlace {
    type Props = ShellModel;

    fn create(_ctx: &mut Ctx) -> Self {
        Self {
            button: ElementRef::new(),
            held: AtomicBool::new(false),
            dialog_open: AtomicBool::new(false),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let model = ctx.props::<ShellModel>().clone();
        let held = model.features_key_held();
        let dialog_open = model.features_open();
        let goes = self.held.swap(held, Ordering::Relaxed) && !held;
        let closes = self.dialog_open.swap(dialog_open, Ordering::Relaxed) && !dialog_open;
        let had_focus = goes && self.button.focus_signal().get_untracked();
        if had_focus || closes && model.layer_by_key() {
            if held {
                ctx.focus(&self.button);
            } else {
                ctx.focus(&model.update_button());
            }
        }
        let place = Row::new()
            .id("app-features-place")
            .key("app-features-place")
            .absolute(0.0, FEATURES_TOP, FILL, FEATURES)
            .padding_horizontal(CARD_PADDING)
            .justify(Justify::End)
            .hit_test(HitTestBehavior::ContentOnly)
            .keeps_leaving();
        if !held {
            return place;
        }
        place.child(
            plain_button(&tokens, "app-features", msg::features_open())
                .key("app-features")
                .height(FEATURES)
                .ref_element(self.button.clone())
                .entering(tokens.motion, Enter::Fade)
                .leaving(tokens.motion, Exit::Fade)
                .on_click(model.command(Command::OpenFeatures)),
        )
    }
}
