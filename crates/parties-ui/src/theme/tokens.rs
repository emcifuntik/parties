//! Every colour, radius and surface of the Glass design, in one place.
//!
//! Components never write a colour or a radius themselves: they take a
//! [`Tokens`] value (built for the current light) and use its fields. The
//! values are the ones `design.pen` uses; alpha is written as the byte the
//! design source has (`0x99` is 60%).

use lurq::node::color::Color;
use parties_l10n::Language;

use super::{
    color::{Rgb, over, rgba},
    lights::LightId,
    metrics::Fit,
    motion::Motion,
};

/// Corner radius of a glass panel.
pub const RADIUS_PANEL: f32 = 20.0;
/// Corner radius of a block inside a panel, and of the Stream menu.
pub const RADIUS_BLOCK: f32 = 14.0;
/// Corner radius of a control (button, field, row).
pub const RADIUS_CONTROL: f32 = 12.0;
/// Corner radius of a chip, a small tile or a menu row.
pub const RADIUS_CHIP: f32 = 8.0;
/// Corner radius of a floating menu.
pub const RADIUS_MENU: f32 = 16.0;

/// Backdrop blur of a glass panel and of a floating menu.
///
/// The design's `background_blur` radius is passed to lurq's `backdrop_blur`
/// as it stands: lurq takes a design tool's blur radius unchanged (the
/// Gaussian's deviation is half of it).
pub const BLUR_GLASS: f32 = 32.0;
/// Backdrop blur of the switcher, the one chip that sits on the backdrop.
pub const BLUR_CHIP: f32 = 24.0;
/// Whether the surfaces that rest directly on the window backdrop (the three
/// panels and the switcher) blur it, as the design draws them.
///
/// Off: behind them is only the smooth backdrop, where the blur changes no
/// pixel of a panel by more than 3/255 (and the lower edge of the switcher by
/// up to 11/255, where the panels under it bleed into its blur), yet a frame
/// that changes something costs a fifth more with it (measured on this window
/// with lurq 0.61: 1.4 to 1.7 ms of work, 0.19 to 0.23 ms of GPU time).
/// Surfaces that float over content, the menus, always blur. Turn this on if
/// something sharp ever moves behind a panel.
pub const BLUR_ON_BACKDROP: bool = false;

/// A flat surface: fill, 1 px inside border, corner radius.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Surface {
    pub fill: Color,
    pub border: Color,
    pub radius: f32,
}

impl Surface {
    const fn new(fill: u32, border: u32, radius: f32) -> Self {
        Self {
            fill: rgba(fill),
            border: rgba(border),
            radius,
        }
    }

    const fn tinted(tint: Rgb, fill: u8, border: u8, radius: f32) -> Self {
        Self {
            fill: tint.alpha(fill),
            border: tint.alpha(border),
            radius,
        }
    }
}

/// A drop shadow below a floating surface.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    pub color: Color,
    pub offset_y: f32,
    pub blur: f32,
}

/// A glass surface: a translucent fill under a faint vertical sheen, a border
/// that fades from top to bottom, and a blur of what is behind. What floats
/// over content throws a shadow; a panel, which lies beside others on the
/// backdrop, throws none.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glass {
    /// Fill with the sheen flattened into it, at the top edge.
    pub fill_top: Color,
    /// Fill with the sheen flattened into it, at the bottom edge.
    pub fill_bottom: Color,
    pub border_top: Color,
    pub border_bottom: Color,
    pub radius: f32,
    pub shadow: Option<Shadow>,
    /// Radius of the blur of what is behind the surface; 0 is no blur.
    pub backdrop_blur: f32,
}

impl Glass {
    fn new(fill: u32, sheen: (u32, u32), border: (u32, u32), radius: f32) -> Self {
        Self {
            fill_top: over(rgba(sheen.0), rgba(fill)),
            fill_bottom: over(rgba(sheen.1), rgba(fill)),
            border_top: rgba(border.0),
            border_bottom: rgba(border.1),
            radius,
            shadow: None,
            backdrop_blur: BLUR_GLASS,
        }
    }

    /// This surface floating over content: with `shadow` below it.
    const fn throwing(mut self, shadow: Shadow) -> Self {
        self.shadow = Some(shadow);
        self
    }

    /// This surface without its blur.
    const fn unblurred(mut self) -> Self {
        self.backdrop_blur = 0.0;
        self
    }

    /// This surface as one that rests directly on the window backdrop: it
    /// blurs only if [`BLUR_ON_BACKDROP`] says so.
    const fn resting_on_backdrop(self) -> Self {
        if BLUR_ON_BACKDROP {
            self
        } else {
            self.unblurred()
        }
    }

    /// This surface with nothing showing through it.
    pub fn opaque(mut self) -> Self {
        self.fill_top = opaque(self.fill_top);
        self.fill_bottom = opaque(self.fill_bottom);
        self
    }

    /// This surface as a solid one of the colour it has over black: what a
    /// panel looks like where the backdrop behind it is darkest.
    fn solid(mut self) -> Self {
        let black = rgba(0x0000_00FF);
        self.fill_top = over(self.fill_top, black);
        self.fill_bottom = over(self.fill_bottom, black);
        self
    }
}

fn opaque(color: Color) -> Color {
    Color::new(color.r(), color.g(), color.b(), 255)
}

/// One radial wash of the backdrop, in fractions of the window: an ellipse of
/// `size` (full width and height) around `center`, fading through `stops`
/// (colour, position from the centre to the edge).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wash {
    pub center: (f32, f32),
    pub size: (f32, f32),
    pub stops: [(Color, f32); 3],
}

/// The window backdrop: a base colour and two washes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Backdrop {
    pub base: Color,
    pub wash_top_left: Wash,
    pub wash_bottom_right: Wash,
}

/// The resolved tokens of one light.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tokens {
    pub light: LightId,
    /// How much the interface moves: all of [`motion`](super::motion), or
    /// fades only. It travels with the colours so that every view has it.
    pub motion: Motion,
    /// How much room the window gives: it travels with the colours for
    /// the same reason.
    pub fit: Fit,
    /// The language of the texts: a view reads them when it is rendered,
    /// so a new language has to render every view, as a new light does.
    pub language: Language,
    pub backdrop: Backdrop,

    // Accent.
    pub accent: Color,
    /// Text and icons tinted with the accent, on a dark surface.
    pub accent_text: Color,
    /// Labels and icons on an accent fill.
    pub on_accent: Color,
    /// The "New messages" rule.
    pub accent_line: Color,
    /// The ring of the control the keyboard is on.
    pub focus_ring: Color,

    // Text.
    pub text: Color,
    /// Running message text.
    pub text_body: Color,
    pub text_secondary: Color,
    pub text_muted: Color,
    pub text_faint: Color,
    /// The state line of an offline member.
    pub text_offline: Color,

    // State.
    pub online: Color,
    pub idle: Color,
    pub do_not_disturb: Color,
    pub danger_label: Color,
    pub danger_icon: Color,
    /// The ring that separates a presence dot from the avatar. The design
    /// uses one fixed dark colour close to a panel over the backdrop.
    pub presence_ring: Color,

    /// What dims the window under a dialog.
    pub scrim: Color,
    /// What lies under the viewer of a picture: the view behind it must not
    /// be read beside the picture.
    pub viewer_scrim: Color,
    /// The picture being adjusted: what is behind it, what dims the part
    /// the round frame leaves out, and the line of the frame.
    pub crop_backdrop: Color,
    pub crop_dim: Color,
    pub crop_ring: Color,

    // Lines.
    pub hairline: Color,
    pub divider: Color,
    /// The thumb of a scrollbar; its track is not drawn.
    pub scrollbar_thumb: Color,

    // Glass.
    pub panel: Glass,
    /// The chat panel: more opaque, for reading.
    pub panel_reading: Glass,
    pub menu: Glass,
    pub menu_stream: Glass,

    // Surfaces inside a panel.
    pub block: Surface,
    pub block_lit: Surface,
    pub row_selected: Surface,
    pub row_hover: Surface,
    pub menu_row_current: Surface,
    pub menu_row_live: Surface,
    pub control: Surface,
    pub control_hover: Surface,
    pub control_danger: Surface,
    pub control_lit: Surface,
    pub field: Surface,
    pub composer: Surface,
    pub switcher: Surface,
    /// Radius of the blur of what is behind the switcher; 0 is no blur.
    pub switcher_blur: f32,
    pub pill_active: Surface,
    pub tile_party: Surface,
    pub tile: Surface,
    pub tile_on: Surface,
    pub chip: Surface,
    pub chip_mine: Surface,
    pub card: Surface,
    pub image_border: Color,
    pub send: Surface,
    /// A sunken area inside a card: the camera preview.
    pub well: Surface,
    /// A note that something is as it should be: a key that matches.
    pub positive: Surface,
    /// A chip or a button that lies on a picture: dark enough to read on
    /// anything.
    pub overlay_chip: Surface,
    /// A card or a bar of controls that lies on a picture: denser than the
    /// chip, because it holds small text and nothing blurs what is under it.
    pub overlay_panel: Surface,
    /// A switch that is off: its track and its knob. On, the track is the
    /// accent and the knob is `on_accent`.
    pub switch_track: Color,
    pub switch_knob: Color,
    /// A level meter: a bar that is not reached, a bar under the level the
    /// voice is sent from, and a bar above it.
    pub meter_off: Color,
    pub meter_below: Color,
    pub meter_above: Color,
    /// The thumb of a slider. Its track is `switch_track`, its fill the accent.
    pub slider_thumb: Color,
    /// The cursor parking slot of a stream on the whole screen: what fills
    /// it, which nothing shows through, and its dashed line.
    pub parking: Color,
    pub parking_line: Color,

    /// The colours a role can take, in the order of the swatches of the
    /// role editor: amber, pink, blue, violet, teal, green, red, grey. The
    /// same in every light: a role keeps its colour.
    pub role_colors: [Color; 8],

    // Monogram avatars (a member without a picture).
    pub monogram_top: Color,
    pub monogram_bottom: Color,
    pub monogram_border: Color,
}

const CLEAR: u32 = 0x0000_0000;
const DANGER: Rgb = Rgb::hex(0xFF5A52);

impl Tokens {
    /// The tokens of `light`.
    pub fn for_light(light: LightId) -> Self {
        let colors = light.light();
        let accent = colors.accent;
        let panel = Glass::new(
            0x0E12_1899,
            (0xFFFF_FF12, 0xFFFF_FF08),
            (0xFFFF_FF2B, 0xFFFF_FF0F),
            RADIUS_PANEL,
        );
        Self {
            light,
            motion: Motion::Full,
            fit: Fit::DESIGN,
            language: Language::ENGLISH,
            backdrop: Backdrop {
                base: colors.base.opaque(),
                wash_top_left: Wash {
                    center: (0.24, -0.08),
                    size: (1.5, 1.7),
                    stops: [
                        (colors.wash_top_left.opaque(), 0.0),
                        (colors.wash_top_left_mid.alpha(0x99), 0.45),
                        (colors.wash_top_left_mid.alpha(0x00), 1.0),
                    ],
                },
                wash_bottom_right: Wash {
                    center: (0.96, 1.1),
                    size: (1.2, 1.3),
                    stops: [
                        (colors.wash_bottom_right.opaque(), 0.0),
                        (colors.wash_bottom_right.alpha(0x80), 0.5),
                        (colors.wash_bottom_right.alpha(0x00), 1.0),
                    ],
                },
            },

            accent: accent.opaque(),
            accent_text: accent.mix(Rgb::WHITE, 0.23).opaque(),
            on_accent: rgba(0x0A0A_0CFF),
            accent_line: accent.alpha(0x73),
            focus_ring: accent.mix(Rgb::WHITE, 0.23).opaque(),

            text: rgba(0xF4F4_F6FF),
            text_body: rgba(0xE6E6_E9FF),
            text_secondary: rgba(0xCDCD_D0FF),
            text_muted: rgba(0xA8A8_ADFF),
            text_faint: rgba(0x9F9F_A5FF),
            text_offline: rgba(0x9292_98FF),

            online: rgba(0x59D4_99FF),
            idle: rgba(0xFFC5_33FF),
            do_not_disturb: DANGER.opaque(),
            danger_label: rgba(0xFF93_8DFF),
            danger_icon: rgba(0xFF7A_73FF),
            presence_ring: rgba(0x1217_1DFF),

            scrim: rgba(0x0507_0A99),
            viewer_scrim: rgba(0x0507_0AE6),
            crop_backdrop: rgba(0x080B_0FFF),
            crop_dim: rgba(0x0507_0A8C),
            crop_ring: rgba(0xFFFF_FFF2),

            hairline: rgba(0xFFFF_FF14),
            divider: rgba(0xFFFF_FF24),
            scrollbar_thumb: rgba(0xFFFF_FF29),

            panel: panel.resting_on_backdrop(),
            panel_reading: Glass::new(
                0x0B0E_13D9,
                (0xFFFF_FF0F, 0xFFFF_FF05),
                (0xFFFF_FF2B, 0xFFFF_FF0F),
                RADIUS_PANEL,
            )
            .resting_on_backdrop(),
            menu: Glass::new(
                0x1217_1FE6,
                (0xFFFF_FF12, 0xFFFF_FF08),
                (0xFFFF_FF2B, 0xFFFF_FF0F),
                RADIUS_MENU,
            )
            .throwing(Shadow {
                color: rgba(0x0803_0573),
                offset_y: 16.0,
                blur: 40.0,
            }),
            menu_stream: Glass::new(
                0x1217_1FF2,
                (0xFFFF_FF14, 0xFFFF_FF08),
                (0xFFFF_FF3D, 0xFFFF_FF14),
                RADIUS_BLOCK,
            )
            .throwing(Shadow {
                color: rgba(0x0407_0A99),
                offset_y: 12.0,
                blur: 32.0,
            }),

            block: Surface::new(0xFFFF_FF0A, 0xFFFF_FF1A, RADIUS_BLOCK),
            block_lit: Surface::tinted(accent, 0x14, 0x33, RADIUS_BLOCK),
            row_selected: Surface::tinted(accent, 0x1F, 0x33, RADIUS_CONTROL),
            row_hover: Surface::new(0xFFFF_FF0D, CLEAR, RADIUS_CONTROL),
            menu_row_current: Surface::new(0xFFFF_FF14, CLEAR, RADIUS_CHIP),
            menu_row_live: Surface::tinted(accent, 0x1F, 0x00, RADIUS_CHIP),
            control: Surface::new(0xFFFF_FF14, 0xFFFF_FF1F, RADIUS_CONTROL),
            control_hover: Surface::new(0xFFFF_FF1F, 0xFFFF_FF29, RADIUS_CONTROL),
            control_danger: Surface::tinted(DANGER, 0x24, 0x4D, RADIUS_CONTROL),
            control_lit: Surface::tinted(accent, 0x26, 0x66, RADIUS_CONTROL),
            field: Surface::new(0xFFFF_FF0F, 0xFFFF_FF1A, RADIUS_CONTROL),
            composer: Surface::new(0xFFFF_FF0F, 0xFFFF_FF24, RADIUS_CONTROL),
            switcher: Surface::new(0xFFFF_FF0F, 0xFFFF_FF1A, RADIUS_CONTROL),
            switcher_blur: if BLUR_ON_BACKDROP { BLUR_CHIP } else { 0.0 },
            pill_active: Surface::tinted(accent, 0x26, 0x66, RADIUS_CHIP),
            tile_party: Surface::tinted(accent, 0x26, 0x4D, RADIUS_CONTROL),
            tile: Surface::new(0xFFFF_FF14, CLEAR, RADIUS_CHIP),
            tile_on: Surface::new(0xFFFF_FF1A, 0xFFFF_FF14, RADIUS_CONTROL),
            chip: Surface::new(0xFFFF_FF0F, 0xFFFF_FF1A, RADIUS_CHIP),
            chip_mine: Surface::tinted(accent, 0x1F, 0x66, RADIUS_CHIP),
            card: Surface::new(0xFFFF_FF0F, 0xFFFF_FF1A, RADIUS_CONTROL),
            image_border: rgba(0xFFFF_FF1F),
            send: Surface {
                fill: accent.opaque(),
                border: accent.opaque(),
                radius: RADIUS_CHIP,
            },
            well: Surface::new(0x0000_0059, 0xFFFF_FF1A, RADIUS_BLOCK),
            positive: Surface::new(0x59D4_991A, 0x59D4_994D, RADIUS_CONTROL),
            overlay_chip: Surface::new(0x0B0E_13CC, 0xFFFF_FF1F, RADIUS_CHIP),
            overlay_panel: Surface::new(0x0B0E_13EB, 0xFFFF_FF1F, RADIUS_BLOCK),
            switch_track: rgba(0xFFFF_FF29),
            switch_knob: rgba(0xE6E6_E9FF),
            meter_off: rgba(0xFFFF_FF1A),
            meter_below: accent.alpha(0x73),
            meter_above: accent.opaque(),
            slider_thumb: rgba(0xF4F4_F6FF),
            parking: rgba(0x1A1D_24FF),
            parking_line: rgba(0xFFFF_FF38),

            role_colors: [
                rgba(0xF5B9_42FF),
                rgba(0xF472_B6FF),
                rgba(0x60A5_FAFF),
                rgba(0xA78B_FAFF),
                rgba(0x2DD4_BFFF),
                rgba(0x4ADE_80FF),
                rgba(0xF871_71FF),
                rgba(0x9CA3_AFFF),
            ],

            monogram_top: rgba(0xFFFF_FF33),
            monogram_bottom: rgba(0xFFFF_FF14),
            monogram_border: rgba(0xFFFF_FF29),
        }
    }

    /// These tokens for a window with solid panels ("Reduce transparency"):
    /// nothing is blurred and nothing shows through a panel or a menu. A
    /// panel keeps the colour its fill has over black, so the light of the
    /// backdrop stays between the panels and not under them.
    pub fn without_backdrop_blur(mut self) -> Self {
        self.panel = self.panel.unblurred().solid();
        self.panel_reading = self.panel_reading.unblurred().solid();
        self.menu = self.menu.unblurred().opaque();
        self.menu_stream = self.menu_stream.unblurred().opaque();
        self.switcher_blur = 0.0;
        self
    }

    /// These tokens for a window that gives the room `fit` says.
    pub const fn with_fit(mut self, fit: Fit) -> Self {
        self.fit = fit;
        self
    }

    /// These tokens for a window with texts in `language`.
    pub const fn with_language(mut self, language: Language) -> Self {
        self.language = language;
        self
    }

    /// These tokens for a window that moves as `motion` says.
    pub const fn with_motion(mut self, motion: Motion) -> Self {
        self.motion = motion;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_floats_throws_a_shadow_and_what_lies_beside_another_none() {
        for light in LightId::ALL {
            let glass = Tokens::for_light(light);
            for tokens in [glass, glass.without_backdrop_blur()] {
                assert_eq!(tokens.panel.shadow, None);
                assert_eq!(tokens.panel_reading.shadow, None);
                assert!(tokens.menu.shadow.is_some() && tokens.menu_stream.shadow.is_some());
            }
        }
    }

    #[test]
    fn night_tokens_match_the_brief() {
        let tokens = Tokens::for_light(LightId::Night);
        assert_eq!(tokens.accent, rgba(0x8FDC_FFFF));
        assert_eq!(tokens.accent_text, rgba(0xA9E4_FFFF));
        assert_eq!(tokens.backdrop.base, rgba(0x090B_0FFF));
        assert_eq!(tokens.block_lit.fill, rgba(0x8FDC_FF14));
        assert_eq!(tokens.row_selected.border, rgba(0x8FDC_FF33));
    }

    #[test]
    fn only_accent_and_backdrop_follow_the_light() {
        let night = Tokens::for_light(LightId::Night);
        let ember = Tokens::for_light(LightId::Ember);
        assert_ne!(night.accent, ember.accent);
        assert_ne!(night.backdrop, ember.backdrop);
        assert_eq!(night.text, ember.text);
        assert_eq!(night.panel.fill_top, ember.panel.fill_top);
        assert_eq!(night.control_danger, ember.control_danger);
    }

    #[test]
    fn glass_blurs_its_backdrop_as_the_design_does() {
        let tokens = Tokens::for_light(LightId::Night);
        // Floating surfaces always blur what is under them.
        for glass in [tokens.menu, tokens.menu_stream] {
            assert_eq!(glass.backdrop_blur, 32.0);
        }
        // Surfaces resting on the backdrop follow the one switch.
        let (resting, switcher) = if BLUR_ON_BACKDROP {
            (32.0, 24.0)
        } else {
            (0.0, 0.0)
        };
        for glass in [tokens.panel, tokens.panel_reading] {
            assert_eq!(glass.backdrop_blur, resting);
        }
        assert_eq!(tokens.switcher_blur, switcher);
        // The menus are translucent: 7% white over #12171F at 90% and 8%
        // white over it at 95%, at the top edge.
        assert_eq!(tokens.menu.fill_top.a(), 232);
        assert_eq!(tokens.menu_stream.fill_top.a(), 243);
    }

    #[test]
    fn without_blur_the_panels_and_the_menus_are_solid() {
        let blurred = Tokens::for_light(LightId::Night);
        let plain = blurred.without_backdrop_blur();
        for glass in [
            plain.panel,
            plain.panel_reading,
            plain.menu,
            plain.menu_stream,
        ] {
            assert_eq!(glass.backdrop_blur, 0.0);
        }
        assert_eq!(plain.switcher_blur, 0.0);
        for glass in [
            plain.panel,
            plain.panel_reading,
            plain.menu,
            plain.menu_stream,
        ] {
            assert_eq!((glass.fill_top.a(), glass.fill_bottom.a()), (255, 255));
        }
        // A solid panel is the translucent one over black: darker, and the
        // same hue.
        let (was, is) = (blurred.panel.fill_top, plain.panel.fill_top);
        assert!(is.r() < was.r() && is.g() < was.g() && is.b() < was.b());
        assert_eq!(is, over(was, rgba(0x0000_00FF)));
    }
}
