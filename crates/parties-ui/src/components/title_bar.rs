//! The title bar: brand, switcher (Home, Settings, the parties, "+"), the
//! update that is ready, if any, and the window buttons. It sits inside lurq's window chrome, which makes the
//! bar a drag region; every control here swallows its press so it does not
//! start a drag.
//!
//! A press on a window button is never only the press that closes an
//! open menu or list: one press closes the window whatever is open in
//! it. The toolkit gives a press beside a menu to what it landed on only
//! when that is something a popup is declared for, so each button
//! declares one that never opens ([`ShellModel::closed_list_signal`]).
//!
//! On macOS the window buttons are at the left end, and are the system's
//! own three lights: the toolkit puts those where the bar marks its
//! buttons, which then draws none. In full screen there are none at all:
//! the system brings its own bar down at the top of the screen.

use lurq::{
    app::{component::Component, ctx::Ctx, events::MouseEvent, window::WindowHandle},
    components::{Button, Popup, Rect, Row, Spacer, Stack},
    layout::{Alignment, layout_kind::Justify},
    node::{CursorIcon, Element, WindowControl, color::Color},
};

use super::{
    avatar::party_picture,
    control::{Grouped, Named, Role, Said, control, filled},
    icon::{Icon, icon},
    icon_button,
    surface::{FILL, surfaced},
    swallow_press, tokens,
};
use crate::{
    commands::Command,
    model::{PartyIcon, PartyTab, Switcher, View},
    msg,
    theme::{
        Animated, Enter, TextRole, Tokens,
        metrics::{TITLE_BAR_HEIGHT, WINDOW_BUTTONS_LEFT},
        motion,
        tokens::RADIUS_CHIP,
        typography::text,
    },
    view_model::{ShellModel, WindowButton},
};

/// Side of a switcher tile and height of the wide item.
const ITEM: f32 = 28.0;
/// Size of a window button.
const WINDOW_BUTTON: (f32, f32) = (40.0, 36.0);
/// Size of the place of a light of macOS: as far from the next as the
/// system has them.
const LIGHT: (f32, f32) = (22.0, 36.0);
/// From the padding of the bar to the lights.
const LIGHTS_INSET: f32 = 6.0;

pub(crate) struct TitleBar;

impl Component for TitleBar {
    type Props = ShellModel;

    fn create(_ctx: &mut Ctx) -> Self {
        Self
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let model = ctx.props::<ShellModel>().clone();
        let switcher = model.switcher();
        let window = ctx.window();

        // During the first run there is nowhere to switch to and nothing
        // that would wait for a restart: the bar holds the brand and the
        // window buttons.
        let first_run = model.onboarding_shown();
        let mut lead = Row::new()
            .padding_left(if WINDOW_BUTTONS_LEFT { 14.0 } else { 8.0 })
            .spacing(14.0)
            .align_items(Alignment::Center)
            .child(brand(&tokens, &model));
        if !first_run {
            lead = lead.child(switcher_bar(&tokens, &model, &switcher));
        }
        let mut bar = Row::new()
            .id("title-bar")
            .width(FILL)
            .height(TITLE_BAR_HEIGHT)
            .padding_horizontal(8.0)
            .align_items(Alignment::Center);
        if WINDOW_BUTTONS_LEFT && !window.is_full_screen {
            bar = bar
                .child(Spacer::new().width(LIGHTS_INSET))
                .child(window_lights(&tokens, &model, &window));
        }
        bar = bar.child(lead).child(Spacer::new().flex(1.0));
        if let Some(version) = model.update_ready().filter(|_| !first_run) {
            bar = bar
                // Also a chip that takes all the room keeps off the switcher.
                .child(Spacer::new().width(8.0))
                .child(update_chip(&tokens, &model, &version))
                .child(Spacer::new().width(7.0));
        }
        if WINDOW_BUTTONS_LEFT {
            return bar;
        }
        bar.child(window_buttons(&tokens, &model, &window))
    }
}

/// An update that is ready: what it is, and the button that restarts into
/// it.
fn update_chip(tokens: &Tokens, model: &ShellModel, version: &str) -> Row {
    surfaced!(
        Row::new()
            .id("update-chip")
            .height(36.0)
            .padding_left(12.0)
            .padding_right(4.0)
            .spacing(10.0)
            // The version of a feature may be long: its text gives way.
            .flex_shrink(1.0)
            .align_items(Alignment::Center),
        tokens.switcher
    )
    .child(icon(Icon::Update, 16.0, tokens.accent))
    .child(text(TextRole::Label, tokens.text, &msg::update_ready(version)).id("update-text"))
    .child(
        filled(tokens)
            .id("update-restart")
            .height(ITEM)
            .padding_horizontal(10.0)
            .align_items(Alignment::Center)
            .rounded(RADIUS_CHIP)
            .on_mouse_down(swallow_press)
            .on_click(model.command(Command::RestartToUpdate))
            .child(text(
                TextRole::CaptionStrong,
                tokens.on_accent,
                msg::common_restart_to_update(),
            )),
    )
}

fn brand(tokens: &Tokens, model: &ShellModel) -> Row {
    Row::new()
        .spacing(8.0)
        .align_items(Alignment::Center)
        .child(
            // Until Settings > Appearance exists, a click on the mark steps
            // through the lights. It is the only control for the light in
            // this window.
            control(tokens)
                .id("brand-mark")
                .size(20.0, 20.0)
                .align_items(Alignment::Center)
                .justify(Justify::Center)
                .rounded(RADIUS_CHIP)
                .background(tokens.accent)
                .on_mouse_down(swallow_press)
                .on_click(model.command(Command::CycleLight))
                .child(icon(Icon::Brand, 13.0, tokens.on_accent))
                .named(msg::control_next_light()),
        )
        .child(text(TextRole::Heading, tokens.text, crate::l10n::APP))
}

const fn party_icon(icon: PartyIcon) -> Icon {
    match icon {
        PartyIcon::Moon => Icon::PartyMoon,
        PartyIcon::Film => Icon::PartyFilm,
        PartyIcon::Shield => Icon::PartyShield,
        PartyIcon::Server => Icon::PartyServer,
    }
}

/// The most the name of the party in view takes of the switcher: a longer
/// one ends in an ellipsis there, and is whole in the left panel.
const PARTY_NAME_MOST: f32 = 220.0;

fn switcher_bar(tokens: &Tokens, model: &ShellModel, switcher: &Switcher) -> Row {
    let mut bar = surfaced!(
        Row::new()
            .id("switcher")
            .arrows()
            .height(36.0)
            .padding(4.0)
            .spacing(2.0)
            .align_items(Alignment::Center),
        tokens.switcher
    )
    .backdrop_blur(tokens.switcher_blur)
    .child(
        view_item(
            tokens,
            Icon::Home,
            msg::title_home(),
            switcher.view == View::Home,
        )
        .id("switch-home")
        .on_click(model.command(Command::ShowView(View::Home)))
        .named_if(msg::title_home(), switcher.view != View::Home),
    )
    .child(
        view_item(
            tokens,
            Icon::Settings,
            msg::title_settings(),
            switcher.view == View::Settings,
        )
        .id("switch-settings")
        .on_click(model.command(Command::ShowView(View::Settings)))
        .named_if(msg::title_settings(), switcher.view != View::Settings),
    )
    .child(Rect::new(1.0, 16.0).background(tokens.divider));

    for party in &switcher.parties {
        let connected = switcher.connected == Some(party.id);
        let in_view = switcher.view == View::Party(party.id);
        bar = bar.child(
            party_item(tokens, party, connected, in_view)
                .id(format!("switch-party-{}", party.id.0))
                .on_click(model.command(Command::ShowView(View::Party(party.id))))
                .named_if(&party.name, !in_view),
        );
    }

    // "+" asks for a join code, like "Join a party" on Home.
    bar.child(
        tile(tokens, Icon::Plus, 14.0, tokens.text_secondary)
            .id("switch-add")
            .on_click(model.command(Command::JoinWithCode))
            .named(msg::home_join_with_code()),
    )
}

/// A switcher item that is one icon.
fn tile(tokens: &Tokens, glyph: Icon, icon_size: f32, color: Color) -> Button {
    icon_button(
        tokens,
        glyph,
        icon_size,
        color,
        (ITEM, ITEM),
        RADIUS_CHIP,
        tokens.tile.fill,
    )
    .role(Role::Tab)
    .on_mouse_down(swallow_press)
}

/// The item of the view the window is on: the icon with its label.
fn wide_item(contents: Button) -> Button {
    contents
        .height(ITEM)
        .padding_left(7.0)
        .padding_right(8.0)
        .spacing(7.0)
        .align_items(Alignment::Center)
        .on_mouse_down(swallow_press)
}

/// What an item shows only while its view is the one in the window: it
/// fades in beside the icon, which was there before.
fn in_view_only(tokens: &Tokens, content: impl Into<Element>) -> Row {
    Row::new()
        .align_items(Alignment::Center)
        .entering(tokens.motion, Enter::Fade)
        .child(content)
}

/// Home or Settings: a tile, or the wide item with its label when in view.
/// The fill of the item in view blends in from the tile it was.
fn view_item(tokens: &Tokens, glyph: Icon, label: &str, in_view: bool) -> Button {
    if !in_view {
        return tile(tokens, glyph, 16.0, tokens.text_secondary);
    }
    wide_item(
        control(tokens)
            .shows_page(true)
            .rounded(tokens.tile.radius)
            .background(tokens.tile.fill)
            .transition(motion::fill())
            .child(icon(glyph, 16.0, tokens.text))
            .child(in_view_only(
                tokens,
                text(TextRole::Label, tokens.text, label),
            )),
    )
}

/// A party: lit in the accent while connected, wide with its name while in view.
fn party_item(tokens: &Tokens, party: &PartyTab, connected: bool, in_view: bool) -> Button {
    let glyph = party_icon(party.icon);
    // The picture the party chose stands where its icon would.
    let mark = |size: f32, color: Color| -> Element {
        match &party.picture {
            Some(picture) => party_picture(picture, size + 4.0, 5.0).into(),
            None => icon(glyph, size, color).into(),
        }
    };
    if !in_view {
        let color = if connected {
            tokens.accent
        } else if party.reachable {
            tokens.text_secondary
        } else {
            tokens.text_faint
        };
        let item = match &party.picture {
            Some(_) => control(tokens)
                .role(Role::Tab)
                .size(ITEM, ITEM)
                .align_items(Alignment::Center)
                .justify(Justify::Center)
                .rounded(RADIUS_CHIP)
                .hover_fill(tokens.tile.fill)
                .on_mouse_down(swallow_press)
                .child(mark(16.0, color)),
            None => tile(tokens, glyph, 16.0, color),
        };
        return if connected {
            surfaced!(item, tokens.pill_active)
        } else {
            item
        };
    }
    let surface = if connected {
        tokens.pill_active
    } else {
        tokens.tile
    };
    let icon_color = if connected {
        tokens.accent
    } else {
        tokens.text
    };
    wide_item(
        surfaced!(control(tokens).shows_page(true), surface)
            .child(mark(15.0, icon_color))
            .child(in_view_only(
                tokens,
                text(TextRole::Label, tokens.text, &party.name).max_width(PARTY_NAME_MOST),
            ))
            .child(in_view_only(
                tokens,
                icon(Icon::CaretDown, 11.0, tokens.text_secondary),
            )),
    )
}

fn window_buttons(tokens: &Tokens, model: &ShellModel, window: &WindowHandle) -> Row {
    let [minimise, maximise, close] = each_window_button(tokens, model, window, WINDOW_BUTTON);
    Row::new()
        .align_items(Alignment::Center)
        .arrows()
        .child(minimise)
        .child(maximise)
        .child(close)
}

/// The buttons as macOS has them: close first. Where the system draws them
/// itself, only their places; without it (a window that is not shown yet, a
/// test) they are drawn as on the other systems.
fn window_lights(tokens: &Tokens, model: &ShellModel, window: &WindowHandle) -> Row {
    let marks = [
        ("window-close", WindowControl::Close),
        ("window-minimise", WindowControl::Minimize),
        ("window-maximise", WindowControl::Maximize),
    ];
    let row = Row::new().align_items(Alignment::Center);
    if window.native_controls {
        return marks.into_iter().fold(row, |row, (id, control)| {
            row.child(
                Stack::new()
                    .id(id)
                    .size(LIGHT.0, LIGHT.1)
                    .window_control(control),
            )
        });
    }
    let [minimise, maximise, close] = each_window_button(tokens, model, window, LIGHT);
    row.arrows().child(close).child(minimise).child(maximise)
}

/// The buttons that minimise, maximise and close the window, each `size`
/// large.
fn each_window_button(
    tokens: &Tokens,
    model: &ShellModel,
    window: &WindowHandle,
    size: (f32, f32),
) -> [Element; 3] {
    let button = |which: WindowButton, glyph: Icon, icon_size: f32, hover: Color| {
        // Each takes presses, and leaves the keyboard where it is.
        let anchor = model.window_button(which);
        let button = icon_button(
            tokens,
            glyph,
            icon_size,
            tokens.text_secondary,
            size,
            RADIUS_CHIP,
            hover,
        )
        .cursor(CursorIcon::Default)
        .on_mouse_down(swallow_press)
        .ref_element(anchor.clone())
        .child(Popup::new(anchor, Stack::new()).open_signal(model.closed_list_signal()));
        if !WINDOW_BUTTONS_LEFT {
            return button;
        }
        // Where the toolkit puts the lights of the system. On Windows the
        // mark means something else (the system takes the presses).
        button.window_control(match which {
            WindowButton::Minimise => WindowControl::Minimize,
            WindowButton::Maximise => WindowControl::Maximize,
            WindowButton::Close => WindowControl::Close,
        })
    };
    let maximized = window.is_maximized;
    let (minimise, maximise, close) = (window.clone(), window.clone(), window.clone());
    [
        button(
            WindowButton::Minimise,
            Icon::Minimise,
            14.0,
            tokens.tile.fill,
        )
        .id("window-minimise")
        .on_click(move |_: MouseEvent| minimise.set_minimized(true))
        .named(msg::control_minimise()),
        button(
            WindowButton::Maximise,
            if maximized {
                Icon::Restore
            } else {
                Icon::Maximise
            },
            13.0,
            tokens.tile.fill,
        )
        .id("window-maximise")
        .on_click(move |_: MouseEvent| maximise.set_maximized(!maximized))
        .named(if maximized {
            msg::control_restore()
        } else {
            msg::control_maximise()
        }),
        button(
            WindowButton::Close,
            Icon::Close,
            14.0,
            tokens.control_danger.border,
        )
        .id("window-close")
        // `request_close` lets a close handler veto it (unsent text,
        // an active call); `close` would not ask.
        .on_click(move |_: MouseEvent| close.request_close())
        .named(msg::common_close()),
    ]
}
