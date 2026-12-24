//! Where the frames of a share leave: each on a stream of its own.

use super::{
    Arc, Connection, Counters, JoinSet, MAX_FRAMES_IN_FLIGHT, Outflow, OutgoingFrame, StreamError,
    StreamResetCode, VIDEO_SEND_TIMEOUT, bump, mpsc, now_us, timeout,
};
use tokio::sync::watch;

/// Sends the frames of one share, each on a stream of its own, until the
/// pipeline is gone. Frames under way then are abandoned: their streams
/// are reset, and nobody waits for their fate any more.
pub(super) async fn egress(
    connection: Connection,
    mut frames: mpsc::Receiver<OutgoingFrame>,
    counters: Arc<Counters>,
    outflow: Arc<Outflow>,
    leaving: watch::Receiver<bool>,
) {
    let mut flights = JoinSet::new();
    loop {
        tokio::select! {
            frame = frames.recv() => {
                let Some(frame) = frame else { break };
                if flights.len() >= MAX_FRAMES_IN_FLIGHT {
                    bump(&counters.frames_shed);
                    frame.completion.failed();
                    continue;
                }
                flights.spawn(send_frame(
                    connection.clone(),
                    frame,
                    Arc::clone(&counters),
                    Arc::clone(&outflow),
                    leaving.clone(),
                ));
            }
            Some(_) = flights.join_next(), if !flights.is_empty() => {}
        }
    }
}

/// Sends one frame and reports its fate, once. A user who is `leaving` the
/// room sends nothing there: a frame that is under way then is given up, and
/// so is every later one, until they stay after all.
async fn send_frame(
    connection: Connection,
    frame: OutgoingFrame,
    counters: Arc<Counters>,
    outflow: Arc<Outflow>,
    mut leaving: watch::Receiver<bool>,
) {
    if *leaving.borrow() {
        bump(&counters.frames_shed);
        frame.completion.failed();
        return;
    }
    let len = frame.len();
    let OutgoingFrame {
        header,
        prefix,
        payload,
        completion,
        ..
    } = frame;
    outflow.sent(len, now_us());
    let sending = timeout(VIDEO_SEND_TIMEOUT, async {
        let mut writer = connection
            .forward_video_frame(prefix, header.is_keyframe())
            .await?;
        writer.write(payload).await?;
        writer.finish()?;
        writer.acknowledged().await
    });
    let sent = tokio::select! {
        sent = sending => Some(sent),
        _ = leaving.wait_for(|leaving| *leaving) => None,
    };
    if matches!(sent, Some(Ok(Ok(())))) {
        bump(&counters.frames_delivered);
        completion.delivered();
    } else {
        // Dropping the writer resets the stream.
        bump(&counters.frames_failed);
        if matches!(
            sent,
            Some(Ok(Err(StreamError::Stopped(
                StreamResetCode::LimitExceeded
            ))))
        ) {
            // The server holds the share to a limit of the user's roles
            // and this frame was over it, or the track waits for a
            // keyframe after such a frame. It is not the network's doing:
            // counted apart, and the pipeline holds instead of making its
            // next frame a keyframe.
            bump(&counters.frames_refused);
            outflow.stopped(&header, now_us());
            completion.refused();
        } else {
            completion.failed();
        }
    }
}
