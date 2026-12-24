//! Whether a session sends its microphone and plays what it receives.
//!
//! One function of everything that can close a path, so that the rule is in
//! one place and a table test covers it. A deafened user does not transmit.

/// Everything that decides whether voice flows on a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Conditions {
    /// The session has the microphone: at most one session of the engine
    /// does (decision D-14).
    pub owner: bool,
    /// The session is signed in.
    pub connected: bool,
    /// The server lists the session in a voice room: its own voice state
    /// is in the mirror.
    pub in_room: bool,
    /// The user asked to go elsewhere, and the server has not taken them
    /// there yet: for them they are not in the room any more.
    pub leaving: bool,
    /// The server gave the microphone a track.
    pub track: bool,
    /// The user muted themselves.
    pub muted: bool,
    /// The user deafened themselves.
    pub deafened: bool,
    /// A moderator muted the member on this server.
    pub server_muted: bool,
    /// A moderator deafened the member on this server.
    pub server_deafened: bool,
    /// The input gate is open: the push-to-talk key is held, or voice
    /// activation found speech.
    pub gate_open: bool,
}

/// The two paths of a session's voice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Paths {
    /// Captured audio leaves as datagrams.
    pub send: bool,
    /// Received audio reaches the mixer.
    pub play: bool,
}

/// The rule.
pub(crate) const fn paths(conditions: Conditions) -> Paths {
    let present = conditions.owner && conditions.connected && conditions.in_room;
    Paths {
        send: present
            && conditions.track
            && !conditions.leaving
            && !conditions.muted
            // Deafened implies muted at the microphone.
            && !conditions.deafened
            && !conditions.server_muted
            && conditions.gate_open,
        play: present && !conditions.deafened && !conditions.server_deafened,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session that sends and plays.
    const OPEN: Conditions = Conditions {
        owner: true,
        connected: true,
        in_room: true,
        leaving: false,
        track: true,
        muted: false,
        deafened: false,
        server_muted: false,
        server_deafened: false,
        gate_open: true,
    };

    #[test]
    fn the_gating_table() {
        let table: [(&str, Conditions, bool, bool); 13] = [
            ("in a room, talking", OPEN, true, true),
            (
                "on the way out of it",
                Conditions {
                    leaving: true,
                    ..OPEN
                },
                false,
                true,
            ),
            (
                "muted",
                Conditions {
                    muted: true,
                    ..OPEN
                },
                false,
                true,
            ),
            (
                "server-muted, whatever the user wants",
                Conditions {
                    server_muted: true,
                    ..OPEN
                },
                false,
                true,
            ),
            (
                "deafened: hears nothing and says nothing",
                Conditions {
                    deafened: true,
                    ..OPEN
                },
                false,
                false,
            ),
            (
                "server-deafened: hears nothing, may talk",
                Conditions {
                    server_deafened: true,
                    ..OPEN
                },
                true,
                false,
            ),
            (
                "not in a room",
                Conditions {
                    in_room: false,
                    ..OPEN
                },
                false,
                false,
            ),
            (
                "the gate is closed",
                Conditions {
                    gate_open: false,
                    ..OPEN
                },
                false,
                true,
            ),
            (
                "no track for the microphone",
                Conditions {
                    track: false,
                    ..OPEN
                },
                false,
                true,
            ),
            (
                "another session has the microphone",
                Conditions {
                    owner: false,
                    ..OPEN
                },
                false,
                false,
            ),
            (
                "not connected",
                Conditions {
                    connected: false,
                    ..OPEN
                },
                false,
                false,
            ),
            (
                "muted and server-deafened",
                Conditions {
                    muted: true,
                    server_deafened: true,
                    ..OPEN
                },
                false,
                false,
            ),
            (
                "server-muted and deafened",
                Conditions {
                    server_muted: true,
                    deafened: true,
                    ..OPEN
                },
                false,
                false,
            ),
        ];
        for (name, conditions, send, play) in table {
            assert_eq!(paths(conditions), Paths { send, play }, "{name}");
        }
    }

    #[test]
    fn nothing_but_every_condition_opens_the_send_path() {
        // All 1024 combinations: sending needs each of the ten to be right.
        for bits in 0u32..1024 {
            let bit = |index: u32| bits & (1 << index) != 0;
            let conditions = Conditions {
                owner: bit(0),
                connected: bit(1),
                in_room: bit(2),
                track: bit(3),
                muted: bit(4),
                deafened: bit(5),
                server_muted: bit(6),
                server_deafened: bit(7),
                gate_open: bit(8),
                leaving: bit(9),
            };
            let paths = paths(conditions);
            let present = bit(0) && bit(1) && bit(2);
            assert_eq!(
                paths.send,
                present && bit(3) && !bit(4) && !bit(5) && !bit(6) && bit(8) && !bit(9),
                "{conditions:?}"
            );
            assert_eq!(paths.play, present && !bit(5) && !bit(7), "{conditions:?}");
        }
    }
}
