//! The steady run: members sign in, speak, share, watch, chat, come and go,
//! and for a while everything is measured.

use core::sync::atomic::Ordering;
use core::time::Duration;
use std::collections::HashMap;
use std::sync::Arc;

use tokio::task::JoinSet;
use tokio::time::{MissedTickBehavior, interval};

use crate::client::{Client, Video, now_us};
use crate::histogram::Histogram;
use crate::party::{Group, Party, Shape, counts};
use crate::server::{Options, Server};
use crate::usage::{self, Process, Usage};

/// The numbers of the clients that come and go: above those who stay.
const VISITORS: u32 = 100_000;
/// How long a visitor stays.
const VISIT: Duration = Duration::from_secs(5);

/// The size of a run.
#[derive(Clone, Copy, Debug)]
pub struct Size {
    pub members: u32,
    pub channels: u32,
    pub shape: Shape,
    /// Chat messages a second, all together.
    pub chat: f64,
    /// Visitors a second.
    pub visits: f64,
    pub seconds: u64,
}

/// Runs it, and gives the lines of the report.
pub async fn run(options: &Options, size: Size) -> Result<Vec<(String, String)>, String> {
    let mut party = Party::new(options, size.channels).await?;
    let empty = party.server.usage().ok_or("no usage of the server")?;
    let ramp = now_us();
    let arrivals = party.sign_in(1..size.members).await;
    let ramp = now_us() - ramp;
    let signed_in = party.server.usage().ok_or("the server ended")?;
    let clients: Vec<Arc<Client>> = arrivals.clients.into_iter().map(|(_, c)| c).collect();
    let members = clients.len();
    let mut group = Group::start(&party, clients, size.shape).await?;
    // The first keyframes and the congestion windows are not the steady
    // state.
    tokio::time::sleep(Duration::from_secs(3)).await;

    let before = party.server.metrics().await?;
    party.site.window.open();
    let chat = tokio::spawn(chat(group.clients.clone(), party.text, size.chat));
    let visits = tokio::spawn(visits(
        party.site.clone(),
        party.voice.clone(),
        size.visits,
        Duration::from_secs(size.seconds).saturating_sub(VISIT),
    ));
    let load = sample(&mut party.server, size.seconds).await?;
    party.site.window.close();
    let after = party.server.metrics().await?;
    chat.abort();
    group.stop();
    // What is still on its way arrives, and the last visitors leave.
    tokio::time::sleep(Duration::from_secs(2)).await;
    let (visit_delay, visits_failed) = visits.await.map_err(|error| error.to_string())?;

    let seconds = size.seconds as f64;
    let heard = group.heard();
    let received: u64 = group.clients.iter().map(|c| c.seen().datagrams).sum();
    let grew = |name: &str| after.get(name) - before.get(name);
    let mbits = |bytes: f64| bytes * 8.0 / 1e6 / seconds;
    let video_sent = group.sent.bytes.load(Ordering::Relaxed);
    let frames_sent = group.sent.frames.load(Ordering::Relaxed);
    let watched = if group.shares == 0 {
        0.0
    } else {
        // Every screen has as many viewers as the next.
        group.watching as f64 / group.shares as f64
    };
    let share = |part: f64, whole: f64| {
        if whole == 0.0 {
            "none".to_owned()
        } else {
            format!("{:.2} %", part * 100.0 / whole)
        }
    };
    let mib = |usage: Usage| usage.memory as f64 / 1_048_576.0;
    let commands = grew("parties_world_command_seconds_count");
    let (complaints, first) = party.server.complaints();

    let mut report = vec![
        (
            "Members signed in".to_owned(),
            format!("{members} in {:.1} s", ramp as f64 / 1e6),
        ),
        ("Sign-ins that failed".to_owned(), counts(&arrivals.failed)),
        (
            "Login, everybody at once (p50 / p95 / p99 / max)".to_owned(),
            arrivals.delay.summary(),
        ),
        (
            "Login, visitors while it runs".to_owned(),
            format!("{} of {}", visit_delay.summary(), visit_delay.len()),
        ),
        ("Visits that failed".to_owned(), counts(&visits_failed)),
        (
            "Voice packets a second, in / forwarded".to_owned(),
            format!(
                "{:.0} / {:.0}",
                group.speaking() as f64 * 50.0,
                grew("parties_audio_forwarded_total") / seconds
            ),
        ),
        ("Voice delay".to_owned(), heard.voice_delay.summary()),
        ("Voice loss".to_owned(), heard.voice_loss()),
        (
            "Voice dropped by the server".to_owned(),
            after.grown(&before, "parties_audio_dropped_total"),
        ),
        (
            "Datagrams received by those who stay".to_owned(),
            received.to_string(),
        ),
        (
            "Video sent by the publishers".to_owned(),
            format!(
                "{} screens, {frames_sent} frames, {} keyframes, {:.1} Mbit/s",
                group.shares,
                group.sent.keyframes.load(Ordering::Relaxed),
                mbits(video_sent as f64)
            ),
        ),
        (
            "Video received by the viewers".to_owned(),
            format!(
                "{} viewers, {:.1} Mbit/s; {} of the frames, {} of the bytes; {} cut",
                group.watching,
                mbits(heard.video_bytes as f64),
                share(heard.video_frames as f64, frames_sent as f64 * watched),
                share(heard.video_bytes as f64, video_sent as f64 * watched),
                heard.video_cut
            ),
        ),
        (
            "Video delay, capture to last byte".to_owned(),
            heard.video_delay.summary(),
        ),
        (
            "Video frames limited / refused".to_owned(),
            format!(
                "{} / {}",
                after.grown(&before, "parties_video_limited_total"),
                after.grown(&before, "parties_video_rejected_total")
            ),
        ),
        (
            "Chat, sending to the event at a member".to_owned(),
            format!(
                "{} of {}",
                heard.chat_delay.summary(),
                heard.chat_delay.len()
            ),
        ),
        (
            "Server traffic, in / out".to_owned(),
            format!(
                "{:.1} / {:.1} Mbit/s",
                mbits(grew("parties_ingress_bytes_total")),
                mbits(grew("parties_egress_bytes_total"))
            ),
        ),
        (
            "Server processor, mean / highest second".to_owned(),
            format!(
                "{:.2} / {:.2} cores, {} worker threads",
                load.mean, load.highest, options.threads
            ),
        ),
        (
            "Server memory, empty / signed in / end / most".to_owned(),
            format!(
                "{:.0} / {:.0} / {:.0} / {:.0} MiB",
                mib(empty),
                mib(signed_in),
                mib(load.last),
                load.most as f64 / 1_048_576.0
            ),
        ),
        (
            "World, time a command / longest / longest queue".to_owned(),
            format!(
                "{:.0} us of {commands:.0} / {:.1} ms / {:.0}",
                grew("parties_world_command_seconds_sum") * 1e6 / commands.max(1.0),
                after.get("parties_world_command_seconds_max") * 1e3,
                load.queue
            ),
        ),
        (
            "Outboxes that overflowed".to_owned(),
            format!("{:.0}", grew("parties_outbox_overflows_total")),
        ),
        ("Connections that ended".to_owned(), counts(&heard.lost)),
        (
            "This program's processor".to_owned(),
            format!("{:.2} cores", load.own),
        ),
        (
            "Idle on the whole machine, mean / least in a second".to_owned(),
            format!(
                "{:.1} / {:.1} of {} hardware threads",
                load.idle,
                load.least_idle,
                std::thread::available_parallelism().map_or(0, usize::from)
            ),
        ),
        ("Warnings in the log".to_owned(), complaints.to_string()),
    ];
    report.extend(first.into_iter().map(|line| ("Log".to_owned(), line)));
    Ok(report)
}

/// Members chat in turn.
async fn chat(clients: Vec<Arc<Client>>, channel: u64, rate: f64) {
    if rate <= 0.0 || clients.is_empty() {
        return;
    }
    let mut ticks = interval(Duration::from_secs_f64(1.0 / rate));
    ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
    for client in clients.iter().cycle() {
        ticks.tick().await;
        let client = Arc::clone(client);
        tokio::spawn(async move { client.chat(channel).await });
    }
}

/// People come, join a voice channel, stay a while and leave.
async fn visits(
    site: crate::client::Site,
    channels: Vec<u64>,
    rate: f64,
    during: Duration,
) -> (Histogram, HashMap<String, u32>) {
    let (mut delay, mut failed) = (Histogram::default(), HashMap::new());
    if rate <= 0.0 {
        return (delay, failed);
    }
    let mut ticks = interval(Duration::from_secs_f64(1.0 / rate));
    ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let end = tokio::time::Instant::now() + during;
    // Half of the visitors were here before.
    let known = (rate * during.as_secs_f64() / 2.0).ceil().max(1.0) as u32;
    let mut running = JoinSet::new();
    for visit in 0_u32.. {
        ticks.tick().await;
        if tokio::time::Instant::now() >= end {
            break;
        }
        let (site, channel) = (site.clone(), channels[visit as usize % channels.len()]);
        running.spawn(async move {
            let start = now_us();
            let client = Client::sign_in(&site, VISITORS + visit % known)
                .await
                .map_err(|error| error.to_string())?;
            let took = now_us() - start;
            client.join_voice(channel).await?;
            tokio::time::sleep(VISIT).await;
            client.leave();
            Ok::<_, String>(took)
        });
    }
    while let Some(visit) = running.join_next().await {
        match visit {
            Ok(Ok(took)) => delay.add(took),
            Ok(Err(error)) => *failed.entry(error).or_default() += 1,
            Err(_) => {}
        }
    }
    (delay, failed)
}

/// What the server took while it was measured.
struct Load {
    mean: f64,
    highest: f64,
    own: f64,
    /// Hardware threads that had nothing to do. Near zero, something else
    /// on the machine took part in the numbers.
    idle: f64,
    least_idle: f64,
    last: Usage,
    most: u64,
    queue: f64,
}

/// Looks at the server once a second.
async fn sample(server: &mut Server, seconds: u64) -> Result<Load, String> {
    let ended = "the server ended";
    let own = usage::read(&Process::Myself).unwrap_or_default();
    let first = server.usage().ok_or(ended)?;
    let start = now_us();
    let (mut last, mut last_at) = (first, start);
    let mut load = Load {
        mean: 0.0,
        highest: 0.0,
        own: 0.0,
        idle: 0.0,
        least_idle: f64::INFINITY,
        last,
        most: first.memory,
        queue: 0.0,
    };
    let cores = |from: Usage, to: Usage, micros: u64| {
        (to.processor.saturating_sub(from.processor)).as_secs_f64() * 1e6 / micros.max(1) as f64
    };
    let free = |from: Duration, to: Duration, micros: u64| {
        to.saturating_sub(from).as_secs_f64() * 1e6 / micros.max(1) as f64
    };
    let idle_first = usage::idle().unwrap_or_default();
    let mut idle_last = idle_first;
    let mut ticks = interval(Duration::from_secs(1));
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    ticks.tick().await;
    for _ in 0..seconds {
        ticks.tick().await;
        let idle = usage::idle().unwrap_or_default();
        load.least_idle = load
            .least_idle
            .min(free(idle_last, idle, now_us() - last_at));
        idle_last = idle;
        let (now, at) = (server.usage().ok_or(ended)?, now_us());
        load.highest = load.highest.max(cores(last, now, at - last_at));
        load.most = load.most.max(now.memory);
        (last, last_at) = (now, at);
        load.queue = load
            .queue
            .max(server.metrics().await?.get("parties_world_queue"));
    }
    load.last = last;
    load.mean = cores(first, last, last_at - start);
    load.idle = free(idle_first, idle_last, last_at - start);
    let own_now = usage::read(&Process::Myself).unwrap_or_default();
    load.own = cores(own, own_now, now_us() - start);
    Ok(load)
}

/// The sizes of doc 11, section 9.1.
pub const fn preset(name: &str) -> Option<Size> {
    let video = Video {
        kbits: 6000,
        frames: 60,
    };
    Some(match name.as_bytes() {
        b"small" => Size {
            members: 50,
            channels: 4,
            shape: Shape {
                speakers: 3,
                shares: 2,
                viewers: 5,
                video,
            },
            chat: 1.0,
            visits: 0.5,
            seconds: 60,
        },
        b"medium" => Size {
            members: 250,
            channels: 10,
            shape: Shape {
                speakers: 4,
                shares: 8,
                viewers: 8,
                video,
            },
            chat: 5.0,
            visits: 1.0,
            seconds: 60,
        },
        b"large" => Size {
            members: 1000,
            channels: 20,
            shape: Shape {
                speakers: 4,
                shares: 20,
                viewers: 8,
                video,
            },
            chat: 10.0,
            visits: 2.0,
            seconds: 60,
        },
        _ => return None,
    })
}
