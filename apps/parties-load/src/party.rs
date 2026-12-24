//! What both runs need: a server with its settings and channels made, and a
//! group of members in it who speak, share and watch.

use core::sync::atomic::AtomicU64;
use core::time::Duration;
use std::collections::HashMap;
use std::sync::Arc;

use parties_proto::v2::{self, client_frame::Body, response::Payload};
use parties_transport::ServerTrust;
use parties_transport::handshake::client::JoinCredential;
use tokio::sync::Semaphore;
use tokio::task::{AbortHandle, JoinSet};

use crate::client::{
    Arrived, CLIENTS_PER_ADDRESS, Client, Sent, Site, Video, Window, address_of, now_us,
};
use crate::histogram::Histogram;
use crate::server::{Options, Server};

/// Handshakes at once from one address: below the 8 the server allows.
const LOGINS_PER_ADDRESS: usize = 6;
/// Handshakes at once in all: people do not arrive in one millisecond.
const LOGINS_AT_ONCE: usize = 32;
/// A voice packet every 20 ms.
pub const VOICE_PERIOD: Duration = Duration::from_millis(20);

/// A server and its owner.
pub struct Party {
    pub server: Server,
    pub site: Site,
    /// Only held: the owner stays connected as long as the party lasts.
    _owner: Client,
    pub voice: Vec<u64>,
    pub text: u64,
}

impl Party {
    /// Starts a server, claims it, opens it to everybody, and makes `voice`
    /// voice channels and a text channel.
    pub async fn new(options: &Options, voice: u32) -> Result<Self, String> {
        let server = Server::start(options).await?;
        let site = Site {
            address: server.address,
            trust: ServerTrust::key_hash(*server.first_code.key_hash()),
            window: Arc::new(Window::default()),
        };
        let secret = server
            .first_code
            .join_code()
            .ok_or("the first code has no secret")?
            .clone();
        let owner =
            Client::sign_in_from(&site, 0, address_of(0), Some(JoinCredential::Code(secret)))
                .await
                .map_err(|error| format!("the owner: {error}"))?;
        let revision = owner.ready.settings.as_ref().map_or(0, |s| s.revision);
        owner
            .ok(Body::UpdateServerSettings(v2::UpdateServerSettings {
                base_revision: revision,
                join_policy: Some(v2::JoinPolicy::Open.into()),
                ..v2::UpdateServerSettings::default()
            }))
            .await?;
        let mut channels = Vec::new();
        for number in 0..=voice {
            let kind = if number == voice {
                v2::ChannelKind::Text
            } else {
                v2::ChannelKind::Voice
            };
            let made = owner
                .ok(Body::CreateChannel(v2::CreateChannel {
                    kind: kind.into(),
                    name: format!("load-{number}"),
                    ..v2::CreateChannel::default()
                }))
                .await?;
            match made {
                Some(Payload::CreateChannel(result)) => {
                    channels.push(result.channel.ok_or("no channel")?.id);
                }
                other => return Err(format!("not a channel: {other:?}")),
            }
        }
        let text = channels.pop().ok_or("no text channel")?;
        Ok(Self {
            server,
            site,
            _owner: owner,
            voice: channels,
            text,
        })
    }

    /// Signs in the clients `numbers`; how long each took, and who failed.
    pub async fn sign_in(&self, numbers: impl Iterator<Item = u32>) -> Arrivals {
        let mut addresses: HashMap<u32, Arc<Semaphore>> = HashMap::new();
        let all = Arc::new(Semaphore::new(LOGINS_AT_ONCE));
        let mut logins = JoinSet::new();
        for number in numbers {
            let address = Arc::clone(
                addresses
                    .entry(number / CLIENTS_PER_ADDRESS)
                    .or_insert_with(|| Arc::new(Semaphore::new(LOGINS_PER_ADDRESS))),
            );
            let (site, all) = (self.site.clone(), Arc::clone(&all));
            logins.spawn(async move {
                let _turn = address.acquire().await;
                let _place = all.acquire().await;
                let start = now_us();
                let client = Client::sign_in(&site, number).await;
                (number, now_us() - start, client)
            });
        }
        let mut arrivals = Arrivals::default();
        while let Some(login) = logins.join_next().await {
            let Ok((number, took, client)) = login else {
                continue;
            };
            match client {
                Ok(client) => {
                    arrivals.delay.add(took);
                    arrivals.clients.push((number, Arc::new(client)));
                }
                Err(error) => *arrivals.failed.entry(error.to_string()).or_default() += 1,
            }
        }
        arrivals.clients.sort_by_key(|(number, _)| *number);
        arrivals
    }
}

#[derive(Default)]
pub struct Arrivals {
    pub clients: Vec<(u32, Arc<Client>)>,
    pub delay: Histogram,
    /// How often each kind of failure came.
    pub failed: HashMap<String, u32>,
}

/// Who does what in the voice channels.
#[derive(Clone, Copy, Debug)]
pub struct Shape {
    /// Members who speak without a pause, in every channel.
    pub speakers: usize,
    /// Screens shared, spread over the channels.
    pub shares: usize,
    /// Who watches each of them.
    pub viewers: usize,
    pub video: Video,
}

/// Members in voice channels at work.
pub struct Group {
    pub clients: Vec<Arc<Client>>,
    /// The channel of each client, and the voice tracks spoken in each.
    channel_of: Vec<usize>,
    voice_tracks: Vec<Vec<(usize, u32)>>,
    pub shares: usize,
    /// How many viewers all screens have together.
    pub watching: usize,
    pub sent: Arc<Sent>,
    pub voice_sent: Arc<AtomicU64>,
    tasks: Vec<AbortHandle>,
    pub screen_tracks: Vec<u32>,
}

impl Drop for Group {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Group {
    /// Puts `clients` into the voice channels in turn and starts them.
    pub async fn start(
        party: &Party,
        clients: Vec<Arc<Client>>,
        shape: Shape,
    ) -> Result<Self, String> {
        let channels = party.voice.len();
        let channel_of: Vec<usize> = (0..clients.len()).map(|index| index % channels).collect();
        let mut joins = JoinSet::new();
        for (client, channel) in clients.iter().zip(&channel_of) {
            let (client, channel) = (Arc::clone(client), party.voice[*channel]);
            joins.spawn(async move { client.join_voice(channel).await });
        }
        while let Some(joined) = joins.join_next().await {
            joined.map_err(|error| error.to_string())??;
        }

        let mut group = Self {
            voice_tracks: vec![Vec::new(); channels],
            channel_of,
            shares: 0,
            watching: 0,
            sent: Sent::new(&party.site.window),
            voice_sent: Arc::default(),
            tasks: Vec::new(),
            screen_tracks: Vec::new(),
            clients,
        };
        for channel in 0..channels {
            let members: Vec<usize> = (channel..group.clients.len()).step_by(channels).collect();
            for index in members.iter().copied().take(shape.speakers) {
                let client = &group.clients[index];
                let track = client.publish(v2::TrackKind::Voice).await?;
                group.voice_tracks[channel].push((index, track));
                group
                    .tasks
                    .push(client.speak(track, VOICE_PERIOD, Arc::clone(&group.voice_sent)));
            }
            // The members after the speakers share, the ones after them
            // watch.
            let shares = (channel..shape.shares).step_by(channels).count();
            let mut others = members.iter().copied().skip(shape.speakers);
            let sharers: Vec<usize> = others.by_ref().take(shares).collect();
            let rest: Vec<usize> = others.collect();
            for (number, sharer) in sharers.into_iter().enumerate() {
                let track = group.clients[sharer].publish(v2::TrackKind::Screen).await?;
                group.screen_tracks.push(track);
                group.shares += 1;
                for viewer in 0..shape.viewers.min(rest.len()) {
                    let viewer = rest[(number * shape.viewers + viewer) % rest.len()];
                    group.clients[viewer].subscribe(track).await?;
                    group.watching += 1;
                }
                group.tasks.push(group.clients[sharer].share(
                    track,
                    shape.video,
                    Arc::clone(&group.sent),
                ));
            }
        }
        Ok(group)
    }

    /// Everybody falls silent and stops sharing.
    pub fn stop(&mut self) {
        for task in self.tasks.drain(..) {
            task.abort();
        }
    }

    /// How many members speak.
    pub fn speaking(&self) -> usize {
        self.voice_tracks.iter().map(Vec::len).sum()
    }

    /// What the members of the group received inside the window.
    pub fn heard(&self) -> Heard {
        let mut heard = Heard::default();
        // The packets of a track that the listener with the longest stretch
        // of it could have received: all others could have, too.
        let mut spans: HashMap<u32, u64> = HashMap::new();
        for client in &self.clients {
            for (track, arrived) in &client.seen().voice {
                let span = spans.entry(*track).or_default();
                *span = (*span).max(arrived.span());
            }
        }
        for (index, client) in self.clients.iter().enumerate() {
            let seen = client.seen();
            for (speaker, track) in &self.voice_tracks[self.channel_of[index]] {
                if *speaker == index {
                    continue;
                }
                let arrived = seen.voice.get(track).copied().unwrap_or_default();
                heard.voice_expected += spans.get(track).copied().unwrap_or(0);
                heard.voice_received += arrived.count;
                heard.voice_silent += u64::from(arrived.count == 0);
            }
            heard.voice_delay.merge(&seen.voice_delay);
            heard.video_delay.merge(&seen.video_delay);
            heard.chat_delay.merge(&seen.chat_delay);
            for arrived in seen.video.values() {
                let arrived: &Arrived = arrived;
                heard.video_frames += arrived.count;
                heard.video_bytes += arrived.bytes;
            }
            heard.video_cut += seen.video_cut;
            heard.frames_refused += seen.frames_refused;
            if let Some(lost) = &seen.lost {
                *heard.lost.entry(lost.clone()).or_default() += 1;
            }
        }
        heard
    }
}

/// What a group received, added up.
#[derive(Debug, Default)]
pub struct Heard {
    pub voice_delay: Histogram,
    pub voice_expected: u64,
    pub voice_received: u64,
    /// Listeners who heard nothing at all of a speaker.
    pub voice_silent: u64,
    pub video_delay: Histogram,
    pub video_frames: u64,
    pub video_bytes: u64,
    pub video_cut: u64,
    pub chat_delay: Histogram,
    pub frames_refused: u64,
    /// Connections that ended, by reason.
    pub lost: HashMap<String, u32>,
}

impl Heard {
    pub fn voice_loss(&self) -> String {
        if self.voice_expected == 0 {
            return "nothing was sent".to_owned();
        }
        let lost = self.voice_expected.saturating_sub(self.voice_received);
        format!(
            "{:.3} % ({lost} of {}), {} pairs silent",
            lost as f64 * 100.0 / self.voice_expected as f64,
            self.voice_expected,
            self.voice_silent
        )
    }
}

/// "reason: count" for every entry, or "none".
pub fn counts(map: &HashMap<String, u32>) -> String {
    if map.is_empty() {
        return "none".to_owned();
    }
    let mut parts: Vec<String> = map
        .iter()
        .map(|(reason, count)| format!("{count} × {reason}"))
        .collect();
    parts.sort();
    parts.join("; ")
}
