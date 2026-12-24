//! Where the audio datagrams of a session go.

use parties_proto::media::AudioHeader;
use parties_transport::Connection;

/// Where the voice datagrams of a session go: its connection. It is a
/// trait so that the send path runs in a test without one.
pub(crate) trait DatagramSink {
    /// How many bytes the datagram send buffer has free.
    fn free_space(&self) -> usize;

    /// Hands one audio datagram over. `false` when it was not taken.
    fn send(&self, header: &AudioHeader, payload: &[u8]) -> bool;
}

impl DatagramSink for Connection {
    fn free_space(&self) -> usize {
        self.datagram_send_buffer_space()
    }

    fn send(&self, header: &AudioHeader, payload: &[u8]) -> bool {
        // The one copy of the payload on this path, into the buffer the
        // transport takes ownership of.
        self.send_audio(header, payload).is_ok()
    }
}
