//! A bulk stream of the client, as the scripted server answers it.

use parties_proto::frame::FrameCodec;
use parties_proto::v2::{self, ClientFrame, Response, response};
use parties_transport::{FrameReader, FrameWriter, RecvStream, SendStream};

use super::soon;

/// A bulk stream on the server, after its request.
pub struct BulkStream {
    pub request: ClientFrame,
    writer: FrameWriter<Response>,
}

impl BulkStream {
    /// Reads the request of a stream that was just accepted.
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

    /// Writes frames of the result.
    pub async fn send(&mut self, frames: &[Response]) {
        for frame in frames {
            soon(self.writer.send(frame))
                .await
                .expect("the bulk stream takes a frame");
        }
    }

    /// Answers a fetch of history with a page: `messages`, oldest first,
    /// which reach the newest message of the channel, and `reached_start`
    /// when nothing is older.
    pub async fn history(mut self, messages: Vec<v2::Message>, reached_start: bool) {
        let page = Response {
            request_id: self.request.request_id,
            status: None,
            payload: Some(response::Payload::FetchHistory(v2::HistoryPage {
                messages,
                reached_start,
                reached_end: true,
            })),
        };
        self.send(&[page]).await;
        self.finish();
    }

    /// Ends the result.
    pub fn finish(mut self) {
        self.writer
            .stream_mut()
            .finish()
            .expect("the bulk stream ends once");
    }
}
