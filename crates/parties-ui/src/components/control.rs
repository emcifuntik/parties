//! What a person acts on: one building block for all of it, so that what a
//! press of the mouse does the keyboard does too, and so that nothing the
//! window lets a person do is without a name.
//!
//! [`control`] is the button every control of the window is made from: a
//! stop of Tab that Enter and Space press, with the pointer's hand, the
//! dimming of a press, and a ring while the keyboard is on it. A thing
//! that already answers the keyboard and looks like no button (one's own
//! row, which Enter renames) is a [`stop`].
//!
//! # The ring
//!
//! The toolkit shows it only while the last thing a person used was the
//! keyboard. A press of the mouse never gives a control the focus
//! (`focus_on_press`), and a click that did something takes the focus from
//! whatever had it ([`ShellModel::command`](crate::view_model::ShellModel::command)):
//! a key that is typed after a click lights nothing up and presses
//! nothing. The ring lies inside the edge of the control: a list, a panel
//! and a dialog cut off what reaches past their own edges.
//!
//! # Groups
//!
//! A list, a menu, the tabs of a page, a set of choices are one stop of Tab
//! each ([`Grouped`]): the arrows go through what is in it, Home and End to
//! its ends. Tab enters at the choice in use ([`Said::chosen`]).
//!
//! # Names
//!
//! A control that shows no text says what it does: [`Named::named`] ends
//! its chain of builders and hangs a tooltip on it, which shows after a
//! rest of the pointer and at once under the keyboard. The name, the
//! [`Role`] and the state of a control are kept on its element under the
//! toolkit's own names for them ([`Said`]). They are the one place a screen
//! reader has to be fed from, once the toolkit can.

use std::sync::Arc;

use lurq::{
    app::{
        component::Component,
        ctx::{Ctx, OutsidePress},
        events::{KeyboardEvent, MouseButton, MouseEvent},
    },
    components::{Button, Column, Popup, Row, Slider, Stack, TextInput},
    core::{ElementRef, Signal},
    layout::Alignment,
    node::{
        CursorIcon, Element, FocusGroup, FocusRows, HitTestBehavior,
        border::{Border, BorderPlacement},
        color::Color,
    },
    ui::{Tooltip, TooltipPart},
};

use super::tokens;
use crate::{
    commands::Command,
    theme::{Animated, TextRole, Tokens, tokens::RADIUS_CHIP},
    view_model::ShellModel,
};

/// A control: everything the window lets a person press is made from it.
/// It is laid out as a row is; the caller gives it its look and `on_click`.
pub(crate) fn control(tokens: &Tokens) -> Button {
    stop(tokens).cursor(CursorIcon::Pointer).pressable()
}

/// A [`control`] whose ring is not its own but that of what is in it
/// ([`Animated::ringed_while`]): one larger than what it shows, or one that
/// a picture fills to its edge.
pub(crate) fn control_around() -> Button {
    stop_around().cursor(CursorIcon::Pointer).pressable()
}

/// The [`stop`] to a [`control_around`]: the keyboard stands on it, and a
/// press does nothing now.
pub(crate) fn stop_around() -> Button {
    bare_stop()
}

/// A [`control`] filled with the accent, the one a dialog or a card is for.
/// The ring, which is of the accent as well, would not show on it: this one
/// has the colour of its label.
pub(crate) fn filled(tokens: &Tokens) -> Button {
    ringed_stop(tokens.on_accent)
        .cursor(CursorIcon::Pointer)
        .pressable()
        .background(tokens.accent)
}

/// A [`control`] that does not look like one: for the keyboard it is a stop
/// that Enter presses, and for the pointer the row it was.
pub(crate) fn stop(tokens: &Tokens) -> Button {
    ringed_stop(tokens.focus_ring)
}

/// A [`stop`] that is a bare line of text: its ring stands around the words
/// and not on them.
pub(crate) fn edgeless_stop(tokens: &Tokens) -> Button {
    bare_stop().ringed_apart(tokens.focus_ring)
}

fn ringed_stop(ring: Color) -> Button {
    bare_stop().ringed(ring)
}

fn bare_stop() -> Button {
    Button::empty()
        .align_items(Alignment::Start)
        .tab_index(0)
        .focus_on_press(false)
}

/// What is laid out as a [`control`] and is none: a field that only shows
/// its value where others of its look open a list.
pub(crate) fn still() -> Button {
    Button::empty()
        .align_items(Alignment::Start)
        .focusable(false)
}

/// What a control is, where it is something else than a button, and what
/// something is that is no control and still has a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    /// On or off.
    Switch,
    Checkbox,
    /// One of a set of which one is chosen.
    Radio,
    /// Shows one of several pages in the same place.
    Tab,
    /// A row of a menu.
    MenuItem,
    /// A row of a list of choices, or of things to choose.
    Choice,
    /// A field that opens a list of choices.
    Field,
    /// Lies over the window until it is closed.
    Dialog,
    Image,
    /// Says how far something is.
    Status,
    /// Says that something went wrong.
    Alert,
}

impl Role {
    /// The name of the role in the words of ARIA, which the toolkit's
    /// semantic tree uses.
    const fn name(self) -> &'static str {
        match self {
            Self::Switch => "switch",
            Self::Checkbox => "checkbox",
            Self::Radio => "radio",
            Self::Tab => "tab",
            Self::MenuItem => "menuitem",
            Self::Choice => "option",
            Self::Field => "combobox",
            Self::Dialog => "dialog",
            Self::Image => "img",
            Self::Status => "status",
            Self::Alert => "alert",
        }
    }
}

/// What is said about an element to whoever does not see it.
pub(crate) trait Said: Sized {
    /// What it is; without it a [`control`] is a button.
    fn role(self, role: Role) -> Self;
    /// What it is called, for one whose label stands beside it. One with
    /// no label anywhere is [`Named::named`].
    fn called(self, name: &str) -> Self;
    /// Whether a switch or a box is on.
    fn checked(self, on: bool) -> Self;
    /// Whether what it opens is open.
    fn expanded(self, open: bool) -> Self;
    /// Whether it is the one of its group that is in use: where Tab enters
    /// the group, and where a list starts that the keyboard opened.
    fn chosen(self, chosen: bool) -> Self;

    /// A switch that is `on` or not.
    fn switched(self, on: bool) -> Self {
        self.role(Role::Switch).checked(on)
    }

    /// One of a set of choices, and whether it is the one taken.
    fn radio(self, current: bool) -> Self {
        self.role(Role::Radio).checked(current).chosen(current)
    }

    /// What shows a page, and whether it is the page on show.
    fn shows_page(self, current: bool) -> Self {
        self.role(Role::Tab).chosen(current)
    }
}

macro_rules! said {
    ($($builder:ty),* $(,)?) => {$(
        impl Said for $builder {
            fn role(self, role: Role) -> Self {
                self.describe("a11y_role", role.name())
            }

            fn called(self, name: &str) -> Self {
                self.describe("a11y_name", name)
            }

            fn checked(self, on: bool) -> Self {
                self.describe("a11y_checked", if on { "true" } else { "false" })
            }

            fn expanded(self, open: bool) -> Self {
                self.describe("a11y_expanded", if open { "true" } else { "false" })
            }

            fn chosen(self, chosen: bool) -> Self {
                self.describe("a11y_selected", if chosen { "true" } else { "false" })
                    .focus_entry(chosen)
                    .autofocus(chosen)
            }
        }
    )*};
}

said!(Button, Row, Column, Stack, Slider, TextInput);

/// What the arrow keys go through as one stop of Tab.
pub(crate) trait Grouped: Sized {
    /// A list, or a set of choices or of buttons that belong together: the
    /// arrows go to the next and the one before, whichever way it runs.
    fn arrows(self) -> Self;
    /// A menu, or a list of choices that hangs from a field: as
    /// [`Self::arrows`], round from its end to its beginning, and a letter
    /// goes to the next row that begins with it.
    fn menu_arrows(self) -> Self;
}

macro_rules! grouped {
    ($($builder:ty),* $(,)?) => {$(
        impl Grouped for $builder {
            fn arrows(self) -> Self {
                self.focus_group(
                    FocusGroup::both()
                        .one_stop(true)
                        .pages(true)
                        .wrap(false),
                )
            }

            fn menu_arrows(self) -> Self {
                self.describe("a11y_role", "menu").focus_group(
                    FocusGroup::vertical()
                        .one_stop(true)
                        .pages(true)
                        .wrap(true)
                        .typeahead(true),
                )
            }
        }
    )*};
}

grouped!(Row, Column);

/// The rows of a [`grid`]. All of them are built.
struct GridRows(usize);

impl FocusRows for GridRows {
    fn count(&self) -> usize {
        self.0
    }

    fn label(&self, _row: usize) -> Option<String> {
        None
    }

    fn reveal(&self, _row: usize) {}
}

/// Makes `column` a list of `rows` rows that hold several controls each,
/// one stop of Tab: up and down go from row to row and keep to the place
/// in the row, left and right go along a [`grid_row`]. Each control says
/// where it is ([`InGrid::cell`]).
pub(crate) fn grid(column: Column, rows: usize) -> Column {
    column
        .focus_group(
            FocusGroup::vertical()
                .one_stop(true)
                .pages(true)
                .wrap(false),
        )
        .focus_rows(Arc::new(GridRows(rows)))
}

/// Makes `row` a row of a [`grid`], along which left and right go.
pub(crate) fn grid_row(row: Row) -> Row {
    row.focus_group(FocusGroup::horizontal().wrap(false))
}

/// A control in a [`grid`].
pub(crate) trait InGrid: Sized {
    /// Its row, and its place in the row.
    fn cell(self, row: usize, column: usize) -> Self;
}

macro_rules! in_grid {
    ($($builder:ty),* $(,)?) => {$(
        impl InGrid for $builder {
            fn cell(self, row: usize, column: usize) -> Self {
                self.focus_row(row).focus_column(column)
            }
        }
    )*};
}

in_grid!(Button, Column);

/// Makes `column`, which is there to be read, a stop: the keyboard goes to
/// it, brings it into view, and opens its menu. A press of the mouse on it
/// lets the keyboard go, as one on anything else that takes none does.
pub(crate) fn readable(tokens: &Tokens, model: &ShellModel, column: Column) -> Column {
    let model = model.clone();
    column
        .tab_index(0)
        .focusable(true)
        .focus_on_press(false)
        .ringed_apart(tokens.focus_ring)
        .on_mouse_down(move |event: MouseEvent| {
            if event.button == MouseButton::Left {
                model.let_go(&event);
            }
        })
}

/// Lets the keyboard into `content`, a layer that the mouse opened: the
/// focus stays where it is, and the first arrow or Tab goes into it. Once
/// `open` says no, the layer only fades away and hears nothing.
pub(crate) fn entered_by_keys(
    ctx: &Ctx,
    open: impl Fn() -> bool + Send + Sync + 'static,
    content: Stack,
) -> Stack {
    let (inside, focus) = (ElementRef::new(), ctx.focus_handle());
    content
        .ref_element(inside.clone())
        .on_key_down(move |event: KeyboardEvent| {
            let enters = matches!(
                event.key.as_str(),
                "ArrowDown" | "ArrowUp" | "Home" | "End" | "Tab"
            );
            if enters && !event.focus_within && !event.composing && open() {
                event.prevent_default();
                event.stop_propagation();
                focus.focus_visible(&inside);
            }
        })
}

/// The menu or the list `content`, to hang from `anchor` while `open`, as the
/// keyboard uses it. Opened by a key it takes the focus, and gives it back to what
/// opened it as it closes; opened by the mouse it is [`entered_by_keys`]. Tab
/// does not leave it.
///
/// A press beside it closes it and does what it is on as well: the rule,
/// and the presses the toolkit does not close it for, are in
/// `view_model::menus`.
///
/// `content` needs an id of its own: it is how the toolkit knows it again
/// at the next render of what it hangs in. Without one it opens anew then.
pub(crate) fn hangs(
    ctx: &Ctx,
    model: &ShellModel,
    anchor: ElementRef,
    open: Signal<bool>,
    content: Stack,
) -> Popup {
    let (shown, inside) = (open.clone(), model.clone());
    let content = entered_by_keys(ctx, move || shown.get_untracked(), content)
        .on_mouse_down(move |event: MouseEvent| inside.note_side_button(&event));
    Popup::new(anchor, content)
        // As it stands, a popup lets a press through its content, which
        // then hears of none.
        .hit_test(HitTestBehavior::Auto)
        .open_signal(open)
        .outside_press(OutsidePress::PassThrough)
        .takes_focus(model.pressed_by_key())
        .tab_after_anchor(true)
        .traps_tab(true)
}

/// Makes `stack`, which the pointer drags about, a stop that the arrows
/// move: `by` is told which way, one step right or down being 1.
pub(crate) fn dragged(
    tokens: &Tokens,
    stack: Stack,
    by: impl Fn(f32, f32) + Send + Sync + 'static,
) -> Stack {
    stack
        .tab_index(0)
        .focusable(true)
        .focus_on_press(false)
        .ringed(tokens.focus_ring)
        .on_key_down(move |event: KeyboardEvent| {
            if let (true, Some((right, down))) = (event.focus_within, arrow(&event)) {
                event.prevent_default();
                event.stop_propagation();
                by(right, down);
            }
        })
}

/// Which way the arrow `event` points, one step right or down being 1;
/// `None` for every other key.
pub(crate) fn arrow(event: &KeyboardEvent) -> Option<(f32, f32)> {
    match event.key.as_str() {
        "ArrowLeft" => Some((-1.0, 0.0)),
        "ArrowRight" => Some((1.0, 0.0)),
        "ArrowUp" => Some((0.0, -1.0)),
        "ArrowDown" => Some((0.0, 1.0)),
        _ => None,
    }
}

/// Whether `event` is the key that opens a menu: the menu key, or
/// Shift+F10.
pub(crate) fn is_menu_key(event: &KeyboardEvent) -> bool {
    event.key == "ContextMenu" || (event.key == "F10" && event.shift && !event.ctrl)
}

/// Whether `event` asks for the menu of the element that hears it.
fn asks_for_menu(event: &KeyboardEvent) -> bool {
    is_menu_key(event) && event.focus_within
}

/// What has a menu of its own under the right button.
pub(crate) trait HasMenu: Sized {
    /// Sends `command`, which opens the menu, on a press of the right
    /// button and on the menu key. The press closes what is open first: a
    /// menu goes from one place to another in the one press.
    fn has_menu(self, model: &ShellModel, command: Command) -> Self;
}

macro_rules! has_menu {
    ($($builder:ty),* $(,)?) => {$(
        impl HasMenu for $builder {
            fn has_menu(self, model: &ShellModel, command: Command) -> Self {
                let (press, key) = (model.clone(), model.clone());
                let by_key = command.clone();
                self.on_mouse_down(move |event: MouseEvent| {
                    if event.button == MouseButton::Right {
                        event.stop_propagation();
                        press.pressed(&event);
                        press.let_go(&event);
                        press.close_popups();
                        press.close_chat_drawer();
                        press.menu_asked_at(Some((event.x, event.y)));
                        press.dispatch(command.clone());
                    }
                })
                .on_key_down(move |event: KeyboardEvent| {
                    if asks_for_menu(&event) {
                        event.prevent_default();
                        event.stop_propagation();
                        key.key_pressed();
                        key.menu_asked_at(None);
                        key.dispatch(by_key.clone());
                    }
                })
            }
        }
    )*};
}

has_menu!(Button, Column, Row, Stack);

/// Opacity of a control that has nothing to act on (no room joined).
pub(crate) const INERT: f32 = 0.4;

/// A control that can do nothing now.
pub(crate) trait Off {
    /// Takes no focus; the caller gives it no `on_click` and draws it dim.
    /// Not the toolkit's `disabled`: a press on such an element moves the
    /// slider that stands on the same line, if there is one.
    fn off(self) -> Self;
}

impl Off for Button {
    fn off(self) -> Self {
        self.describe("a11y_disabled", "true")
            .focusable(false)
            .cursor(CursorIcon::Default)
            .class("inert")
    }
}

/// A control that waits for the end of what it began.
pub(crate) trait Waits {
    /// Does nothing now, and keeps the keyboard: what took it away would
    /// send whoever pressed the control elsewhere. The caller gives it no
    /// `on_click`.
    fn waits(self) -> Self;
}

impl Waits for Button {
    fn waits(self) -> Self {
        self.describe("a11y_disabled", "true").class("inert")
    }
}

/// The end of the chain of a control that shows no text.
pub(crate) trait Named: Sized {
    /// Calls it `name`, and shows the name as a tooltip.
    fn named(self, name: &str) -> Element {
        self.named_if(name, true)
    }

    /// The same for one that shows its name as a text some of the time:
    /// the tooltip is there while `hidden`.
    fn named_if(self, name: &str, hidden: bool) -> Element;
}

macro_rules! named {
    ($($builder:ty),* $(,)?) => {$(
        impl Named for $builder {
            fn named_if(self, name: &str, hidden: bool) -> Element {
                Element::component::<NamedControl>(NamedProps {
                    name: name.to_owned(),
                    hidden,
                    control: self.called(name).into(),
                })
            }
        }
    )*};
}

named!(Button, Stack);

#[derive(Clone)]
struct NamedProps {
    name: String,
    /// Whether the name is nowhere to be read but in the tooltip.
    hidden: bool,
    control: Element,
}

/// The control is built anew by every render of what holds it, so it is
/// never the one it was.
impl PartialEq for NamedProps {
    fn eq(&self, _: &Self) -> bool {
        false
    }
}

/// A control and the tooltip that says its name.
struct NamedControl;

impl Component for NamedControl {
    type Props = NamedProps;

    fn create(_ctx: &mut Ctx) -> Self {
        Self
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let NamedProps {
            name,
            hidden,
            control,
        } = ctx.props::<NamedProps>().clone();
        tooltip(&tokens, &name)
            .disabled(!hidden)
            .mount(ctx, control)
    }
}

/// The widest a tooltip gets before it wraps.
const TOOLTIP_WIDTH: f32 = 360.0;

/// A tooltip that says `words`, in the look of a menu.
pub(crate) fn tooltip(tokens: &Tokens, words: &str) -> Tooltip {
    let (menu, color) = (tokens.menu.opaque(), tokens.text);
    Tooltip::new(words)
        .max_width(TOOLTIP_WIDTH)
        .style(TooltipPart::Panel, move |panel| {
            panel
                .background(menu.fill_top)
                .foreground(color)
                .border(Border::new(1.0, menu.border_top, BorderPlacement::Inside))
                .radius(RADIUS_CHIP)
        })
        .style(TooltipPart::Label, |label| {
            label.typography(TextRole::Caption.typography_style())
        })
}
