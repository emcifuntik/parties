//! The streams the client opens beside the control stream.

use parties_proto::frame::FrameCodec;
use parties_proto::stream::StreamType;
use parties_proto::v2::ClientFrame;
use parties_transport::{FrameReader, FrameWriter, RecvStream, SendStream};

use super::{BulkStream, Peer, soon};

impl Peer {
    /// The next stream the client opens, whatever it is for. Streams that
    /// are opened at the same time come in any order.
    pub async fn any_stream(&self) -> (StreamType, SendStream, RecvStream) {
        let incoming = soon(self.connection.accept_stream())
            .await
            .expect("the connection is good");
        soon(incoming.accept())
            .await
            .expect("the stream has a type")
    }
}

impl BulkStream {
    /// Reads the request of a bulk stream.
    pub async fn read(send: SendStream, recv: RecvStream) -> Self {
        let mut reader = FrameReader::<ClientFrame>::new(recv, FrameCodec::BULK);
        let request = soon(reader.next())
            .await
            .expect("the bulk stream is good")
            .expect("the client sends its request");
        Self {
            request,
            writer: FrameWriter::new(send, FrameCodec::BULK),
        }
    }
}
