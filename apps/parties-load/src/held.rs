//! Viewers who take a share and read nothing of it.
//!
//! The server holds a frame until the last viewer it went to has it, and
//! all that it holds of one publisher counts against 16 MiB
//! (`MAX_BUFFERED_VIDEO_INGRESS`). When they are used up, frames of the
//! publisher are dropped on the way in: for everybody. This measures
//! whether viewers can bring that about.

use core::sync::atomic::{AtomicU64, Ordering};
use core::time::Duration;
use std::sync::Arc;

use parties_proto::v2::{self, client_frame::Body};

use crate::beyond::{idle_text, publisher, watch_idle, witness};
use crate::client::{Client, Sent, Video};
use crate::party::Party;
use crate::server::Options;

/// How long each part takes.
const PART: Duration = Duration::from_secs(15);
/// How long the server keeps a frame for a viewer at most (twice its
/// `VIDEO_FRAME_TIMEOUT`).
const KEPT: Duration = Duration::from_secs(10);
/// What such a viewer lets the server send before it has to wait.
const WINDOW: u64 = 256 * 1024;

pub async fn run(
    options: &Options,
    viewers: u32,
    kbits: u32,
    turn: Duration,
) -> Result<Vec<(String, String)>, String> {
    let mut party = Party::new(options, 1).await?;
    let viewer = witness(&party, 1).await?;
    let (client, track) = publisher(&party, 2, v2::TrackKind::Screen).await?;
    // More than a member may send without a role.
    let role = client
        .ready
        .roles
        .iter()
        .find(|role| role.name == "Streamer")
        .ok_or("no role Streamer")?
        .id;
    let user_id = client.ready.me.as_ref().ok_or("no member")?.user_id;
    party
        .owner
        .ok(Body::AssignRole(v2::AssignRole {
            user_id,
            role_id: role,
        }))
        .await?;
    viewer.subscribe(track).await?;
    party.site.window.open();
    let sent = Sent::new(&party.site.window);
    let video = Video { kbits, frames: 60 };
    let task = client.share(track, video, Arc::clone(&sent));

    let mut deaf = Vec::new();
    for number in 0..viewers {
        let client = Client::sign_in_narrow(&party.site, 100 + number, WINDOW)
            .await
            .map_err(|error| error.to_string())?;
        client.join_voice(party.voice[0]).await?;
        client.stop_reading_video();
        deaf.push(client);
    }
    let mut report = Vec::new();
    let alone = part(&mut party, &viewer, track, &sent, async {
        tokio::time::sleep(PART).await;
    });
    report.push(("One viewer who reads".to_owned(), alone.await?));

    let stay = part(&mut party, &viewer, track, &sent, async {
        for client in &deaf {
            ask(client.subscribe(track)).await;
        }
        tokio::time::sleep(PART).await;
        for client in &deaf {
            ask(client.unsubscribe(track)).await;
        }
    });
    report.push((format!("{viewers} more who read nothing"), stay.await?));
    tokio::time::sleep(KEPT).await;

    // One after the other takes the stream, and leaves it before the
    // server has to give up on what waits.
    let turns = part(&mut party, &viewer, track, &sent, async {
        let end = tokio::time::Instant::now() + PART;
        for client in deaf.iter().cycle() {
            if tokio::time::Instant::now() >= end {
                break;
            }
            ask(client.subscribe(track)).await;
            tokio::time::sleep(turn).await;
            ask(client.unsubscribe(track)).await;
        }
    });
    report.push((
        format!(
            "The same {viewers}, each for {} ms in turn",
            turn.as_millis()
        ),
        turns.await?,
    ));
    task.abort();
    report.push(("Server runs".to_owned(), party.server.runs().to_string()));
    Ok(report)
}

/// Sends a request and does not wait long for the answer: it comes over the
/// connection whose window the unread frames fill.
async fn ask(request: impl Future<Output = Result<(), String>>) {
    let _ = tokio::time::timeout(Duration::from_millis(20), request).await;
}

/// What `viewer` got of the frames that were sent during `work`.
async fn part(
    party: &mut Party,
    viewer: &Client,
    track: u32,
    sent: &Sent,
    work: impl Future<Output = ()>,
) -> Result<String, String> {
    let arrived = || {
        viewer
            .seen()
            .video
            .get(&track)
            .copied()
            .unwrap_or_default()
            .count
    };
    let before = party.server.metrics().await?;
    let least_idle = Arc::new(AtomicU64::new(u64::MAX));
    let watch = tokio::spawn(watch_idle(Arc::clone(&least_idle)));
    let (frames, got) = (sent.frames.load(Ordering::Relaxed), arrived());
    work.await;
    watch.abort();
    let (frames, got) = (
        sent.frames.load(Ordering::Relaxed) - frames,
        arrived() - got,
    );
    let after = party.server.metrics().await?;
    let grew = |name: &str| after.get(name) - before.get(name);
    let memory = party.server.usage().ok_or("the server ended")?.memory;
    Ok(format!(
        "{frames} frames sent, {got} reached the viewer who reads; dropped on the way in {:.0}, over a role limit {:.0}; server memory {:.0} MiB; {} left idle",
        grew("parties_video_rejected_total"),
        grew("parties_video_limited_total"),
        memory as f64 / 1_048_576.0,
        idle_text(&least_idle)
    ))
}
