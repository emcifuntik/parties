//! Beyond the ceilings: what the server does with more than it takes, and
//! whether a group of members who behave notices.
//!
//! Every probe says what the server refused and how. The group speaks and
//! shares all the while; at the end its packets are counted.

use core::net::Ipv4Addr;
use core::sync::atomic::{AtomicU64, Ordering};
use core::time::Duration;
use std::collections::HashMap;
use std::sync::Arc;

use parties_proto::bytes::Bytes;
use parties_proto::v2::{self, client_frame::Body};
use tokio::net::UdpSocket;
use tokio::task::JoinSet;

use crate::client::{Client, Sent, Site, Video, bind, connect, now_us};
use crate::party::{Group, Party, Shape, counts};
use crate::server::Options;
use crate::usage;

/// The address of those who come all from one address: 127.0.90.1. The
/// others use the addresses of their numbers, far below.
const CROWD: Ipv4Addr = Ipv4Addr::new(127, 0, 90, 1);
/// Where the silent connections come from: 127.0.91.x.
const SILENT: [u8; 3] = [127, 0, 91];

/// Runs every probe against a server that takes `options.max_connections`.
pub async fn run(options: &Options) -> Result<Vec<(String, String)>, String> {
    let mut party = Party::new(options, 2).await?;
    let members = party.sign_in(1..17).await;
    let clients = members
        .clients
        .into_iter()
        .map(|(_, client)| client)
        .collect();
    let group = Group::start(
        &party,
        clients,
        Shape {
            speakers: 2,
            shares: 1,
            viewers: 3,
            video: Video {
                kbits: 6000,
                frames: 60,
            },
        },
    )
    .await?;
    tokio::time::sleep(Duration::from_secs(2)).await;
    party.site.window.open();
    let before = party.server.metrics().await?;
    let start = party.server.usage().ok_or("the server ended")?;
    let least_idle = Arc::new(AtomicU64::new(u64::MAX));
    let watch = tokio::spawn(watch_idle(Arc::clone(&least_idle)));

    let mut report = Vec::new();
    let mut note = |name: &str, outcome: String| report.push((name.to_owned(), outcome));
    note("40 clients from one address", crowd(&party.site).await);
    note(
        "Half as many clients again as the server takes",
        too_many(&party, options.max_connections).await,
    );
    note(
        "300 connections that never say hello",
        silent(&party.site).await,
    );
    note(
        "A member who asks 2000 times in a row",
        requests(&party.site).await,
    );
    note(
        "A member who speaks 1000 packets a second",
        loud(&party).await,
    );
    note("A member who shares 48 Mbit/s", wide(&party).await);
    note(
        "20,000 datagrams of noise at the port",
        noise(&party.site).await,
    );
    note("A member who sends noise", noisy_member(&party.site).await);
    note(
        "A viewer who reads nothing for 10 s",
        deaf(&party, &group).await,
    );
    let probed = party.server.usage().ok_or("the server ended")?;

    // Afterwards everybody gets in as before.
    let later = party.sign_in(400..432).await;
    note(
        "32 sign-ins afterwards",
        format!(
            "{} admitted, failed: {}, {}",
            later.clients.len(),
            counts(&later.failed),
            later.delay.summary()
        ),
    );
    drop(later);
    party.site.window.close();
    watch.abort();
    tokio::time::sleep(Duration::from_secs(2)).await;
    let after = party.server.metrics().await?;
    let heard = group.heard();
    note("The group: voice loss", heard.voice_loss());
    note(
        "The group: voice delay (p50 / p95 / p99 / max)",
        heard.voice_delay.summary(),
    );
    note(
        "The group: video frames",
        format!(
            "{} of {}",
            heard.video_frames,
            group.sent.frames.load(Ordering::Relaxed) * group.watching as u64
        ),
    );
    note("The group: connections that ended", counts(&heard.lost));
    note("Admission", after.grown(&before, "parties_admission_total"));
    note(
        "Voice dropped",
        after.grown(&before, "parties_audio_dropped_total"),
    );
    note(
        "Video limited",
        after.grown(&before, "parties_video_limited_total"),
    );
    note(
        "Server memory, before / after the probes",
        format!(
            "{:.0} / {:.0} MiB",
            start.memory as f64 / 1_048_576.0,
            probed.memory as f64 / 1_048_576.0
        ),
    );
    note(
        "Idle on the whole machine, least in a second",
        idle_text(&least_idle),
    );
    note("Server runs", party.server.runs().to_string());
    let (complaints, first) = party.server.complaints();
    note("Warnings in the log", complaints.to_string());
    for line in first {
        note("Log", line);
    }
    Ok(report)
}

/// Keeps in `least` the smallest number of hardware threads, in
/// thousandths, that a second of this left idle.
pub async fn watch_idle(least: Arc<AtomicU64>) {
    let mut last = (usage::idle(), now_us());
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let now = (usage::idle(), now_us());
        if let (Some(from), Some(to)) = (last.0, now.0) {
            let idle = to.saturating_sub(from).as_micros() as u64;
            least.fetch_min(idle * 1000 / (now.1 - last.1).max(1), Ordering::Relaxed);
        }
        last = now;
    }
}

/// What [`watch_idle`] found.
pub fn idle_text(least: &AtomicU64) -> String {
    match least.load(Ordering::Relaxed) {
        u64::MAX => "unknown".to_owned(),
        millis => format!("{:.1} hardware threads", millis as f64 / 1000.0),
    }
}

/// The outcome of many sign-ins at once.
async fn outcomes(mut logins: JoinSet<Result<Client, String>>) -> (Vec<Client>, String) {
    let mut admitted = Vec::new();
    let mut failed = HashMap::new();
    while let Some(login) = logins.join_next().await {
        match login {
            Ok(Ok(client)) => admitted.push(client),
            Ok(Err(error)) => *failed.entry(error).or_default() += 1,
            Err(_) => {}
        }
    }
    let text = format!("{} admitted; {}", admitted.len(), counts(&failed));
    (admitted, text)
}

async fn crowd(site: &Site) -> String {
    let mut logins = JoinSet::new();
    for number in 0..40 {
        let site = site.clone();
        logins.spawn(async move {
            // One after another: more than 8 handshakes at once from an
            // address are refused for another reason.
            tokio::time::sleep(Duration::from_millis(60) * number).await;
            Client::sign_in_from(&site, 1000 + number, CROWD, None)
                .await
                .map_err(|error| error.to_string())
        });
    }
    outcomes(logins).await.1
}

async fn too_many(party: &Party, ceiling: u32) -> String {
    let arrivals = party.sign_in(2000..2000 + ceiling * 3 / 2).await;
    format!(
        "{} admitted; {}",
        arrivals.clients.len(),
        counts(&arrivals.failed)
    )
}

async fn silent(site: &Site) -> String {
    let mut connections = JoinSet::new();
    for number in 0..300_u32 {
        let site = site.clone();
        let [a, b, c] = SILENT;
        let address = Ipv4Addr::new(a, b, c, (1 + number / 6) as u8);
        connections.spawn(async move {
            let endpoint = bind(address).map_err(|error| error.to_string())?;
            let start = now_us();
            let server = connect(&site, &endpoint)
                .await
                .map_err(|error| error.to_string())?;
            // Not a word; the server ends it.
            let lost = server.closed().await;
            let seconds = (now_us() - start) as f64 / 1e6;
            Err::<(), _>(format!("ended after {seconds:.0} s: {lost}"))
        });
    }
    // Longer than the server gives a connection before its place may go.
    tokio::time::sleep(Duration::from_secs(3)).await;
    let during = match Client::sign_in(site, 3000).await {
        Ok(_) => "admitted".to_owned(),
        Err(error) => error.to_string(),
    };
    let mut ended = HashMap::new();
    while let Some(connection) = connections.join_next().await {
        if let Ok(Err(reason)) = connection {
            *ended.entry(reason).or_default() += 1;
        }
    }
    let after = match Client::sign_in(site, 3001).await {
        Ok(_) => "admitted".to_owned(),
        Err(error) => error.to_string(),
    };
    format!(
        "{}; a member meanwhile: {during}; afterwards: {after}",
        counts(&ended)
    )
}

/// A request that changes nothing.
fn presence() -> Body {
    Body::SetPresence(v2::SetPresence {
        presence: v2::Presence::Online.into(),
    })
}

async fn requests(site: &Site) -> String {
    let client = match Client::sign_in(site, 3010).await {
        Ok(client) => client,
        Err(error) => return error.to_string(),
    };
    let mut answers: HashMap<String, u32> = HashMap::new();
    for _ in 0..2000 {
        let answer = client.request(presence()).await;
        let name = match answer {
            Ok(v2::Response { status: None, .. }) => "answered".to_owned(),
            Ok(v2::Response {
                status: Some(status),
                ..
            }) => format!("{:?}", status.code()),
            Err(error) => {
                *answers.entry(error).or_default() += 1;
                break;
            }
        };
        *answers.entry(name).or_default() += 1;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let lost = client.seen().lost.clone();
    format!(
        "{}; then: {}",
        counts(&answers),
        lost.as_deref().unwrap_or("still connected")
    )
}

/// A member who publishes a track in the first voice channel.
pub async fn publisher(
    party: &Party,
    number: u32,
    kind: v2::TrackKind,
) -> Result<(Arc<Client>, u32), String> {
    let client = Client::sign_in(&party.site, number)
        .await
        .map_err(|error| error.to_string())?;
    client.join_voice(party.voice[0]).await?;
    let track = client.publish(kind).await?;
    Ok((Arc::new(client), track))
}

/// A member who hears or watches `track` for as long as it is kept.
pub async fn witness(party: &Party, number: u32) -> Result<Client, String> {
    let client = Client::sign_in(&party.site, number)
        .await
        .map_err(|error| error.to_string())?;
    client.join_voice(party.voice[0]).await?;
    Ok(client)
}

async fn loud(party: &Party) -> String {
    let probe = async {
        let witness = witness(party, 3021).await?;
        let (client, track) = publisher(party, 3020, v2::TrackKind::Voice).await?;
        let sent = Arc::default();
        // The timer of the system is coarser than a millisecond; the ticks
        // that were missed come at once.
        let task = client.speak(track, Duration::from_millis(1), Arc::clone(&sent));
        tokio::time::sleep(Duration::from_secs(5)).await;
        task.abort();
        tokio::time::sleep(Duration::from_millis(500)).await;
        let heard = witness.seen().voice.get(&track).map_or(0, |a| a.count);
        let lost = client.seen().lost.clone();
        Ok::<_, String>(format!(
            "{} sent in 5 s, {heard} reached a listener; {}",
            sent.load(Ordering::Relaxed),
            lost.as_deref().unwrap_or("still connected")
        ))
    };
    probe.await.unwrap_or_else(|error| error)
}

async fn wide(party: &Party) -> String {
    let probe = async {
        let viewer = witness(party, 3031).await?;
        let (client, track) = publisher(party, 3030, v2::TrackKind::Screen).await?;
        viewer.subscribe(track).await?;
        let sent = Sent::new(&party.site.window);
        let task = client.share(
            track,
            Video {
                kbits: 48_000,
                frames: 60,
            },
            Arc::clone(&sent),
        );
        tokio::time::sleep(Duration::from_secs(8)).await;
        task.abort();
        tokio::time::sleep(Duration::from_millis(500)).await;
        let arrived = viewer.seen().video.get(&track).copied().unwrap_or_default();
        let told = client.seen().frames_refused;
        Ok::<_, String>(format!(
            "{} frames written, {} reached a viewer ({:.1} Mbit/s); the publisher was told {told} times",
            sent.frames.load(Ordering::Relaxed),
            arrived.count,
            // Eight bits to a byte, and eight seconds.
            arrived.bytes as f64 / 1e6
        ))
    };
    probe.await.unwrap_or_else(|error| error)
}

/// Bytes that look like nothing in particular.
fn random(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mixed = (*state ^ (*state >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    mixed ^ (mixed >> 27)
}

fn some_bytes(state: &mut u64, most: u64) -> Vec<u8> {
    let len = 1 + random(state) % most;
    (0..len).map(|_| random(state) as u8).collect()
}

async fn noise(site: &Site) -> String {
    let Ok(socket) = UdpSocket::bind((CROWD, 0)).await else {
        return "no socket".to_owned();
    };
    let mut state = 1;
    let (mut sent, mut answered) = (0, 0);
    let mut answer = [0; 2048];
    for number in 0..20_000 {
        let mut bytes = some_bytes(&mut state, 1400);
        match number % 4 {
            // The form of a long QUIC header, version 1, and of a short one.
            0 => {
                bytes[0] |= 0xC0;
                bytes.splice(1..bytes.len().min(5), [0, 0, 0, 1]);
            }
            1 => bytes[0] = bytes[0] & 0x3F | 0x40,
            _ => {}
        }
        sent += u32::from(socket.send_to(&bytes, site.address).await.is_ok());
        while socket.try_recv_from(&mut answer).is_ok() {
            answered += 1;
        }
        if number % 100 == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
    let after = Client::sign_in(site, 3040).await;
    format!(
        "{sent} sent, {answered} answered; a sign-in after it: {}",
        after.map_or_else(|error| error.to_string(), |_| "admitted".to_owned())
    )
}

async fn noisy_member(site: &Site) -> String {
    let client = match Client::sign_in(site, 3050).await {
        Ok(client) => client,
        Err(error) => return error.to_string(),
    };
    let mut state = 2;
    let mut datagrams = 0;
    for number in 0..5000 {
        let bytes = Bytes::from(some_bytes(&mut state, 1000));
        datagrams += u32::from(client.connection.send_datagram(bytes).is_ok());
        if number % 50 == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
    let answer = client.request(presence()).await;
    let lost = client.seen().lost.clone();
    format!(
        "{datagrams} datagrams; a request after them: {}",
        match (answer, lost) {
            (_, Some(lost)) => lost,
            (Ok(answer), None) if answer.status.is_none() => "answered".to_owned(),
            (Ok(answer), None) => format!("{:?}", answer.status),
            (Err(error), None) => error,
        }
    )
}

async fn deaf(party: &Party, group: &Group) -> String {
    let probe = async {
        let client = witness(party, 3060).await?;
        client.stop_reading_video();
        for track in &group.screen_tracks {
            client.subscribe(*track).await?;
        }
        let before = party.server.metrics().await?;
        tokio::time::sleep(Duration::from_secs(10)).await;
        let after = party.server.metrics().await?;
        let forwarded = after.get("parties_video_forwarded_total")
            - before.get("parties_video_forwarded_total");
        let answer = client
            .request(presence())
            .await
            .map(|_| "answered".to_owned())
            .unwrap_or_else(|error| error);
        Ok::<_, String>(format!(
            "{forwarded:.0} frames forwarded to all viewers in 10 s; a request of it: {answer}"
        ))
    };
    probe.await.unwrap_or_else(|error| error)
}
