//! How loud the music is that a member shares into the room of the user, in
//! their sheet for as long as the user hears it.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use lurq::{
    app::{
        events::MouseEvent,
        window::{Haptic, WindowHandle},
    },
    components::{Column, Row, Slider},
    layout::Alignment,
    node::Element,
};

use super::{UNCHANGED, Volume};
use crate::{
    commands::Command,
    components::{
        control::{Named, Said},
        icon::Icon,
        phone::{
            buttons::icon_target,
            sheet_parts::SPACE,
            slider::{deaf_slider, slider_title, slides},
        },
        surface::FILL,
    },
    model::MusicHeard,
    msg,
    theme::{Animated, Enter, Exit, Tokens},
    view_model::ShellModel,
};

/// The slider of the music, for as long as that plays, and the finger on it.
#[derive(Clone, Default)]
pub(super) struct MusicVolume {
    /// How often music ended while the sheet was up.
    times: u32,
    volume: Volume,
    /// The music ended: what the finger does that is still on its slider is
    /// about nothing.
    is_over: Arc<AtomicBool>,
}

impl MusicVolume {
    /// Goes on with whether the music `plays`. Music that begins again has a
    /// slider of its own.
    pub(super) fn follow(&mut self, plays: bool) {
        if !plays {
            self.is_over.store(true, Ordering::Relaxed);
        } else if self.is_over.load(Ordering::Relaxed) {
            *self = Self {
                times: self.times.wrapping_add(1),
                ..Self::default()
            };
        }
    }

    /// The key of the row: one that is on its way out does not become the next
    /// one again, with the finger that is on it.
    pub(super) fn key(&self) -> String {
        format!("music-{}", self.times)
    }

    pub(super) fn row(
        &self,
        tokens: &Tokens,
        model: &ShellModel,
        window: &WindowHandle,
        heard: &MusicHeard,
        is_up: bool,
    ) -> Column {
        let value = if heard.muted {
            tokens.text_faint
        } else {
            tokens.text_muted
        };
        let title = slider_title(
            tokens,
            ("phone-member-music-volume", msg::member_music_volume()),
            (&msg::common_percent(heard.volume), value),
        );
        let track = Column::new()
            .flex(1.0)
            .child(self.track(tokens, model, window, heard, is_up));
        let track = if heard.muted {
            deaf_slider(track)
        } else {
            track
        };
        let sets = Row::new()
            .width(FILL)
            .spacing(SPACE)
            .align_items(Alignment::Center)
            .child(track)
            .child(mute(tokens, model, window, heard));
        Column::new()
            .id("phone-member-music")
            .width(FILL)
            .entering(tokens.motion, Enter::Fade)
            .leaving(tokens.motion, Exit::Fade)
            .child(title)
            .child(sets)
    }

    fn track(
        &self,
        tokens: &Tokens,
        model: &ShellModel,
        window: &WindowHandle,
        heard: &MusicHeard,
        is_up: bool,
    ) -> Slider {
        let Volume { value, is_held } = &self.volume;
        if is_up && value.get_untracked() != heard.volume {
            value.set(heard.volume);
        }
        let (model, window) = (model.clone(), window.clone());
        let (set, is_over, owner) = (value.clone(), Arc::clone(&self.is_over), heard.owner);
        slides(
            tokens,
            ("phone-member-music-volume", msg::control_music_volume()),
            (value.clone(), (0, MusicHeard::VOLUME_MAX)),
            is_held,
            move |percent| {
                if !is_up || is_over.load(Ordering::Relaxed) {
                    return;
                }
                let volume = set.get_untracked();
                model.music_volume_signal(owner).set(volume);
                model.dispatch(Command::SetMusicVolume(owner, volume));
                if percent == UNCHANGED {
                    window.haptic(Haptic::Selection);
                }
            },
        )
    }
}

fn mute(tokens: &Tokens, model: &ShellModel, window: &WindowHandle, heard: &MusicHeard) -> Element {
    let (look, glyph) = if heard.muted {
        (
            (tokens.control_danger, tokens.danger_icon),
            Icon::SpeakerOff,
        )
    } else {
        ((tokens.control, tokens.text), Icon::Speaker)
    };
    let mutes = model.command(Command::SetMusicMuted(heard.owner, !heard.muted));
    let window = window.clone();
    icon_target(tokens, look, glyph)
        .switched(heard.muted)
        .id("phone-member-music-mute")
        .on_click(move |event: MouseEvent| {
            window.haptic(Haptic::Selection);
            mutes(event);
        })
        .named(msg::control_mute_music())
}
