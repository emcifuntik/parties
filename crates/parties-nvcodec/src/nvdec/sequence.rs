//! What to do when the parser announces a sequence: keep the decoder, or
//! build a new one.
//!
//! This is the policy of `encdec/src/nvidia/nvdec_sequence_policy.h` and of
//! the head of the C++ decoder's sequence callback, as pure code. It matters
//! because sequence headers repeat (AV1 sends one with every keyframe, and
//! the encoders of this project repeat theirs on purpose): rebuilding the
//! decoder for each costs about a quarter of a second, so a repeated header
//! must be recognised as such.

/// How many surfaces beyond the parser's minimum the mapped-output decoder
/// is created with.
pub const MAPPED_SURFACE_HEADROOM: u32 = 4;

/// How many surfaces beyond the parser's minimum the opaque-output decoder
/// asks for, before [`MAX_REGISTERED_SURFACES`] caps it.
pub const OPAQUE_SURFACE_HEADROOM: u32 = 16;

/// The most decode surfaces that can be registered with a decoder
/// (`MAX_NUM_REGISTERED_DECODE_SURFACES` of the SDK).
pub const MAX_REGISTERED_SURFACES: u32 =
    crate::sys::cuvid::MAX_NUM_REGISTERED_DECODE_SURFACES as u32;

/// The decoder that exists, as far as the policy cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SequenceState {
    /// Whether a decoder exists at all.
    pub decoder_active: bool,
    /// The visible width it outputs.
    pub width: u32,
    /// The visible height it outputs.
    pub height: u32,
    /// The coded width it was created for.
    pub coded_width: u32,
    /// The coded height it was created for.
    pub coded_height: u32,
    /// Where the visible area starts in the coded picture, horizontally.
    pub crop_x: u32,
    /// Where the visible area starts in the coded picture, vertically.
    pub crop_y: u32,
    /// Bits per sample.
    pub bit_depth: u32,
    /// How many decode surfaces it has.
    pub decode_surfaces: u32,
}

/// What a sequence header asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SequenceFormat {
    /// The visible width.
    pub width: u32,
    /// The visible height.
    pub height: u32,
    /// The coded width.
    pub coded_width: u32,
    /// The coded height.
    pub coded_height: u32,
    /// Where the visible area starts in the coded picture, horizontally.
    pub crop_x: u32,
    /// Where the visible area starts in the coded picture, vertically.
    pub crop_y: u32,
    /// Bits per sample.
    pub bit_depth: u32,
    /// The fewest decode surfaces the parser needs.
    pub minimum_decode_surfaces: u32,
}

/// The visible rectangle a stream declares inside its coded picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DisplayArea {
    /// The left edge.
    pub left: i32,
    /// The top edge.
    pub top: i32,
    /// One past the right edge.
    pub right: i32,
    /// One past the bottom edge.
    pub bottom: i32,
}

impl DisplayArea {
    /// Whether the rectangle encloses anything. A stream that declares none
    /// shows its whole coded picture.
    #[must_use]
    pub const fn is_set(&self) -> bool {
        self.right > self.left && self.bottom > self.top
    }
}

impl SequenceFormat {
    /// The format a sequence header describes, or `None` for a header with
    /// no picture in it, which is ignored.
    ///
    /// The visible size is the display area when the stream declares one,
    /// the coded size otherwise; a negative origin counts as zero.
    #[must_use]
    pub const fn from_stream(
        coded_width: u32,
        coded_height: u32,
        display_area: DisplayArea,
        bit_depth: u32,
        minimum_decode_surfaces: u32,
    ) -> Option<Self> {
        if coded_width == 0 || coded_height == 0 {
            return None;
        }
        let mut format = Self {
            width: coded_width,
            height: coded_height,
            coded_width,
            coded_height,
            crop_x: 0,
            crop_y: 0,
            bit_depth,
            minimum_decode_surfaces,
        };
        if display_area.is_set() {
            format.crop_x = if display_area.left > 0 {
                display_area.left as u32
            } else {
                0
            };
            format.crop_y = if display_area.top > 0 {
                display_area.top as u32
            } else {
                0
            };
            // Both differences are positive (`is_set`) and fit in `u32`
            // even at the extremes of `i32`.
            format.width = display_area.right.abs_diff(display_area.left);
            format.height = display_area.bottom.abs_diff(display_area.top);
        }
        Some(format)
    }

    /// How many surfaces a decoder with mapped output is created with.
    #[must_use]
    pub const fn mapped_surfaces(&self) -> u32 {
        self.minimum_decode_surfaces
            .saturating_add(MAPPED_SURFACE_HEADROOM)
    }

    /// How many surfaces a decoder with opaque output registers.
    #[must_use]
    pub const fn opaque_surfaces(&self) -> u32 {
        let wanted = self
            .minimum_decode_surfaces
            .saturating_add(OPAQUE_SURFACE_HEADROOM);
        if wanted > MAX_REGISTERED_SURFACES {
            MAX_REGISTERED_SURFACES
        } else {
            wanted
        }
    }
}

impl SequenceState {
    /// The state after a decoder was created for `format` with
    /// `decode_surfaces` surfaces.
    #[must_use]
    pub const fn created(format: &SequenceFormat, decode_surfaces: u32) -> Self {
        Self {
            decoder_active: true,
            width: format.width,
            height: format.height,
            coded_width: format.coded_width,
            coded_height: format.coded_height,
            crop_x: format.crop_x,
            crop_y: format.crop_y,
            bit_depth: format.bit_depth,
            decode_surfaces,
        }
    }
}

/// Whether the decoder that exists can decode the sequence that starts.
///
/// It can when nothing about the picture changed and it has at least the
/// surfaces the parser needs. "At least" is the point: the decoder is
/// created with headroom, the headroom can be cut by the registration
/// limit, and asking for minimum plus headroom here would make a decoder
/// near that limit fail the test for ever and be rebuilt on every frame.
#[must_use]
pub const fn can_reuse_decoder(state: &SequenceState, format: &SequenceFormat) -> bool {
    state.decoder_active
        && state.width == format.width
        && state.height == format.height
        && state.coded_width == format.coded_width
        && state.coded_height == format.coded_height
        && state.crop_x == format.crop_x
        && state.crop_y == format.crop_y
        && state.bit_depth == format.bit_depth
        && state.decode_surfaces >= format.minimum_decode_surfaces
}

#[cfg(test)]
mod tests {
    use super::*;

    // The cases of tests/nvdec_sequence_policy_test.cpp.
    const STATE: SequenceState = SequenceState {
        decoder_active: true,
        width: 3840,
        height: 2160,
        coded_width: 3840,
        coded_height: 2176,
        crop_x: 0,
        crop_y: 0,
        bit_depth: 8,
        decode_surfaces: 32,
    };
    const REPEATED: SequenceFormat = SequenceFormat {
        width: 3840,
        height: 2160,
        coded_width: 3840,
        coded_height: 2176,
        crop_x: 0,
        crop_y: 0,
        bit_depth: 8,
        minimum_decode_surfaces: 30,
    };

    #[test]
    fn a_30_surface_sequence_reuses_a_32_surface_decoder() {
        assert!(can_reuse_decoder(&STATE, &REPEATED));
    }

    #[test]
    fn a_decoder_with_too_few_surfaces_is_recreated() {
        let too_many = SequenceFormat {
            minimum_decode_surfaces: 33,
            ..REPEATED
        };
        assert!(!can_reuse_decoder(&STATE, &too_many));
    }

    #[test]
    fn a_visible_resolution_change_recreates_the_decoder() {
        let resized = SequenceFormat {
            width: 2560,
            ..REPEATED
        };
        assert!(!can_reuse_decoder(&STATE, &resized));
        let taller = SequenceFormat {
            height: 2176,
            ..REPEATED
        };
        assert!(!can_reuse_decoder(&STATE, &taller));
        let coded = SequenceFormat {
            coded_height: 2160,
            ..REPEATED
        };
        assert!(!can_reuse_decoder(&STATE, &coded));
        let wider = SequenceFormat {
            coded_width: 4096,
            ..REPEATED
        };
        assert!(!can_reuse_decoder(&STATE, &wider));
    }

    #[test]
    fn a_crop_change_recreates_the_decoder() {
        let recropped = SequenceFormat {
            crop_y: 8,
            ..REPEATED
        };
        assert!(!can_reuse_decoder(&STATE, &recropped));
        let shifted = SequenceFormat {
            crop_x: 2,
            ..REPEATED
        };
        assert!(!can_reuse_decoder(&STATE, &shifted));
    }

    #[test]
    fn a_bit_depth_change_recreates_the_decoder() {
        let deeper = SequenceFormat {
            bit_depth: 10,
            ..REPEATED
        };
        assert!(!can_reuse_decoder(&STATE, &deeper));
    }

    #[test]
    fn nothing_is_reused_before_a_decoder_exists() {
        let none = SequenceState {
            decoder_active: false,
            ..STATE
        };
        assert!(!can_reuse_decoder(&none, &REPEATED));
        assert!(!can_reuse_decoder(
            &SequenceState::default(),
            &SequenceFormat::default()
        ));
    }

    #[test]
    fn the_visible_size_follows_the_display_area() {
        // 1080p is coded as 1088 rows; the stream crops the last eight.
        let area = DisplayArea {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let format = SequenceFormat::from_stream(1920, 1088, area, 8, 9).expect("a picture");
        assert_eq!((format.width, format.height), (1920, 1080));
        assert_eq!((format.coded_width, format.coded_height), (1920, 1088));
        assert_eq!((format.crop_x, format.crop_y), (0, 0));

        // An offset origin is the crop.
        let area = DisplayArea {
            left: 8,
            top: 4,
            right: 648,
            bottom: 484,
        };
        let format = SequenceFormat::from_stream(656, 496, area, 8, 4).expect("a picture");
        assert_eq!((format.width, format.height), (640, 480));
        assert_eq!((format.crop_x, format.crop_y), (8, 4));

        // No display area: the whole coded picture is shown.
        let format = SequenceFormat::from_stream(1280, 720, DisplayArea::default(), 8, 4)
            .expect("a picture");
        assert_eq!((format.width, format.height), (1280, 720));

        // A negative origin counts as zero, and nothing overflows.
        let area = DisplayArea {
            left: i32::MIN,
            top: -1,
            right: i32::MAX,
            bottom: 1,
        };
        let format = SequenceFormat::from_stream(16, 16, area, 8, 1).expect("a picture");
        assert_eq!((format.crop_x, format.crop_y), (0, 0));
        assert_eq!((format.width, format.height), (u32::MAX, 2));

        // A header without a picture is ignored.
        assert_eq!(
            SequenceFormat::from_stream(0, 720, DisplayArea::default(), 8, 4),
            None
        );
        assert_eq!(
            SequenceFormat::from_stream(1280, 0, DisplayArea::default(), 8, 4),
            None
        );
    }

    #[test]
    fn a_created_decoder_is_reused_for_the_sequence_it_was_created_for() {
        let format = SequenceFormat::from_stream(
            1920,
            1088,
            DisplayArea {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
            8,
            9,
        )
        .expect("a picture");
        assert_eq!(format.mapped_surfaces(), 13);
        assert_eq!(format.opaque_surfaces(), 25);
        for surfaces in [format.mapped_surfaces(), format.opaque_surfaces()] {
            let state = SequenceState::created(&format, surfaces);
            assert!(can_reuse_decoder(&state, &format));
        }
    }

    #[test]
    fn the_registration_limit_never_blocks_reuse() {
        // The regression the C++ comment describes: a sequence that needs
        // 30 surfaces gets 32, not 46, and must still be reused.
        let format = SequenceFormat {
            minimum_decode_surfaces: 30,
            ..REPEATED
        };
        assert_eq!(format.opaque_surfaces(), MAX_REGISTERED_SURFACES);
        let state = SequenceState::created(&format, format.opaque_surfaces());
        assert!(can_reuse_decoder(&state, &format));
        // Even a stream that asks for more than can be registered does not
        // overflow the count.
        let greedy = SequenceFormat {
            minimum_decode_surfaces: u32::MAX,
            ..REPEATED
        };
        assert_eq!(greedy.opaque_surfaces(), MAX_REGISTERED_SURFACES);
        assert_eq!(greedy.mapped_surfaces(), u32::MAX);
    }
}
