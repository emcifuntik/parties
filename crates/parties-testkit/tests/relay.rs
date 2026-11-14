//! The impairment relay: the link model without sockets, then the relay on
//! the loopback interface.

use core::time::Duration;
use std::net::UdpSocket;
use std::time::Instant;

use parties_testkit::relay::{ImpairedRelay, LinkImpairment, LinkModel, LinkRng, Outage};

const PACKET: [u8; 1000] = [0xAB; 1000];

/// Feeds `count` packets, one every `spacing_us`, pumping as it goes, and
/// returns the release time of every packet that came out, with its first
/// two bytes as a sequence number.
fn run(link: &mut LinkModel, count: u16, spacing_us: i64, until_us: i64) -> Vec<(i64, u16)> {
    let mut out = Vec::new();
    let mut now = 0;
    for seq in 0..count {
        let mut packet = PACKET;
        packet[..2].copy_from_slice(&seq.to_le_bytes());
        link.ingest(&packet, now);
        link.pump(now, |bytes| {
            out.push((now, u16::from_le_bytes([bytes[0], bytes[1]])));
        });
        now += spacing_us;
    }
    while now <= until_us {
        link.pump(now, |bytes| {
            out.push((now, u16::from_le_bytes([bytes[0], bytes[1]])));
        });
        now += 250;
    }
    out
}

#[test]
fn a_link_without_impairment_passes_every_packet_at_once_and_in_order() {
    let mut link = LinkModel::new(1);
    let out = run(&mut link, 100, 1000, 100_000);
    assert_eq!(out.len(), 100);
    assert!(
        out.iter()
            .enumerate()
            .all(|(i, &(at, seq))| { usize::from(seq) == i && at == i64::from(seq) * 1000 })
    );
    let stats = link.stats();
    assert_eq!(
        (stats.offered, stats.forwarded, stats.dropped()),
        (100, 100, 0)
    );
    assert_eq!(stats.forwarded_bytes, 100_000);
}

#[test]
fn delay_holds_every_packet_for_its_time() {
    let mut link = LinkModel::new(1);
    link.set(LinkImpairment::impair(0.0, 30, 0, 0.0));
    let out = run(&mut link, 50, 1000, 200_000);
    assert_eq!(out.len(), 50);
    for &(at, seq) in &out {
        let sent = i64::from(seq) * 1000;
        assert!(
            at >= sent + 30_000,
            "packet {seq} left after {} us",
            at - sent
        );
        assert!(
            at <= sent + 30_250,
            "packet {seq} left after {} us",
            at - sent
        );
    }
}

#[test]
fn jitter_delays_within_its_range_and_reorders() {
    let mut link = LinkModel::new(3);
    link.set(LinkImpairment::impair(0.0, 20, 10, 0.0));
    let out = run(&mut link, 500, 500, 400_000);
    assert_eq!(out.len(), 500);
    for &(at, seq) in &out {
        let waited = at - i64::from(seq) * 500;
        assert!((20_000..=30_500).contains(&waited), "{waited}");
    }
    let reordered = out.windows(2).filter(|pair| pair[1].1 < pair[0].1).count();
    assert!(reordered > 50, "only {reordered} packets out of order");
}

#[test]
fn random_loss_drops_about_its_share() {
    let mut link = LinkModel::new(5);
    link.set(LinkImpairment::impair(0.10, 0, 0, 0.0));
    let out = run(&mut link, 10_000, 100, 1_100_000);
    let stats = link.stats();
    assert_eq!(stats.random_drops + stats.forwarded, 10_000);
    assert_eq!(out.len() as u64, stats.forwarded);
    assert!((850..1150).contains(&stats.random_drops), "{stats:?}");
}

#[test]
fn bursty_loss_comes_in_runs() {
    let mut link = LinkModel::new(9);
    link.set(LinkImpairment::bursty(0));
    let out = run(&mut link, 20_000, 100, 2_100_000);
    let stats = link.stats();
    // In the bad state about 6 % of the time, losing 80 % there.
    assert!((500..1700).contains(&stats.burst_drops), "{stats:?}");
    assert!((40..180).contains(&stats.random_drops), "{stats:?}");
    // Losses are neighbours far more often than independent loss would be.
    let lost: Vec<u16> = {
        let got: std::collections::BTreeSet<u16> = out.iter().map(|&(_, seq)| seq).collect();
        (0..20_000).filter(|seq| !got.contains(seq)).collect()
    };
    let adjacent = lost
        .windows(2)
        .filter(|pair| pair[1] == pair[0] + 1)
        .count();
    assert!(adjacent * 2 > lost.len(), "{adjacent} of {}", lost.len());
}

#[test]
fn the_cap_carries_its_rate_and_drops_what_does_not_fit_the_queue() {
    // 800 kbit/s is 100 packets of 1000 bytes a second; 400 are offered.
    let mut link = LinkModel::new(1);
    link.set(LinkImpairment::impair(0.0, 0, 0, 800_000.0));
    assert_eq!(link.impairment().queue_bytes, 20_000, "200 ms of the rate");
    let out = run(&mut link, 2000, 2500, 5_500_000);
    let stats = link.stats();
    assert_eq!(stats.queue_drops + stats.forwarded, 2000);
    // Five seconds at 100 packets a second, plus the queue and the bucket.
    assert!((515..=530).contains(&stats.forwarded), "{stats:?}");
    // Packets leave in order, 10 ms apart once the bucket is empty.
    assert!(out.windows(2).all(|pair| pair[0].1 < pair[1].1));
    let last = out.len() - 1;
    let spacing = (out[last].0 - out[last - 100].0) / 100;
    assert!((9_900..=10_100).contains(&spacing), "{spacing}");
    // A queued packet waits no longer than the queue is deep: 200 ms.
    for &(at, seq) in &out {
        let waited = at - i64::from(seq) * 2500;
        assert!(waited <= 203_000, "packet {seq} waited {waited} us");
    }
}

#[test]
fn a_cap_that_is_removed_releases_its_queue() {
    let mut link = LinkModel::new(1);
    link.set(LinkImpairment::impair(0.0, 0, 0, 80_000.0));
    for _ in 0..2 {
        link.ingest(&PACKET, 0);
    }
    assert_eq!(link.queued_bytes(), 2000);
    link.set(LinkImpairment::NONE);
    let mut released = 0;
    link.pump(1, |_| released += 1);
    assert_eq!(released, 2);
    assert_eq!(link.queued_bytes(), 0);
}

#[test]
fn an_outage_drops_everything_while_it_lasts() {
    let mut link = LinkModel::new(1);
    link.set(LinkImpairment::NONE.with_outage(Outage {
        starts_after: Duration::from_millis(100),
        lasts: Duration::from_millis(200),
    }));
    // One packet every 10 ms for half a second.
    let out = run(&mut link, 50, 10_000, 500_000);
    let stats = link.stats();
    assert_eq!(stats.outage_drops, 20);
    let got: Vec<u16> = out.iter().map(|&(_, seq)| seq).collect();
    let expected: Vec<u16> = (0..10).chain(30..50).collect();
    assert_eq!(got, expected);
}

#[test]
fn the_same_seed_takes_the_same_path() {
    let impairment = LinkImpairment {
        jitter_ms: 5,
        ..LinkImpairment::bursty(20)
    };
    let path = |seed| {
        let mut link = LinkModel::new(seed);
        link.set(impairment);
        run(&mut link, 3000, 300, 1_000_000)
    };
    assert_eq!(path(42), path(42));
    assert_ne!(path(42), path(43));
}

#[test]
fn the_generator_is_uniform_enough() {
    let mut rng = LinkRng::new(1);
    let mut buckets = [0u32; 10];
    for _ in 0..100_000 {
        let value = rng.uniform();
        assert!((0.0..1.0).contains(&value));
        buckets[(value * 10.0) as usize] += 1;
    }
    assert!(
        buckets
            .iter()
            .all(|&count| (9_500..10_500).contains(&count)),
        "{buckets:?}"
    );
}

// ---------------------------------------------------------------------------
// On sockets
// ---------------------------------------------------------------------------

/// An echo server on the loopback interface, a relay in front of it and a
/// client socket.
fn echo_rig() -> (ImpairedRelay, UdpSocket, std::thread::JoinHandle<()>) {
    let server = UdpSocket::bind("127.0.0.1:0").expect("a socket");
    server
        .set_read_timeout(Some(Duration::from_secs(3)))
        .expect("a timeout");
    let address = server.local_addr().expect("an address");
    let echo = std::thread::spawn(move || {
        let mut buffer = [0u8; 2048];
        // Ends when nothing arrived for three seconds.
        while let Ok((len, from)) = server.recv_from(&mut buffer) {
            let _ = server.send_to(&buffer[..len], from);
        }
    });
    let relay = ImpairedRelay::start(address, 1).expect("a relay");
    let client = UdpSocket::bind("127.0.0.1:0").expect("a socket");
    client.connect(relay.front_addr()).expect("connected");
    client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("a timeout");
    (relay, client, echo)
}

#[test]
fn the_relay_carries_datagrams_both_ways_and_delays_them() {
    let (relay, client, echo) = echo_rig();
    let mut buffer = [0u8; 2048];

    // Untouched: a round trip takes a few milliseconds at most.
    let mut direct = Vec::new();
    for seq in 0..20u8 {
        let start = Instant::now();
        client.send(&[seq; 100]).expect("sent");
        let len = client.recv(&mut buffer).expect("echoed");
        assert_eq!(&buffer[..len], &[seq; 100]);
        direct.push(start.elapsed());
    }
    direct.sort_unstable();
    assert!(direct[10] < Duration::from_millis(10), "{direct:?}");

    // 30 ms each way: a round trip takes 60 ms and a little.
    relay.set_both(LinkImpairment::impair(0.0, 30, 0, 0.0));
    let mut delayed = Vec::new();
    for seq in 0..20u8 {
        let start = Instant::now();
        client.send(&[seq; 100]).expect("sent");
        let len = client.recv(&mut buffer).expect("echoed");
        assert_eq!(&buffer[..len], &[seq; 100]);
        delayed.push(start.elapsed());
    }
    delayed.sort_unstable();
    assert!(delayed[0] >= Duration::from_millis(60), "{delayed:?}");
    assert!(delayed[10] < Duration::from_millis(75), "{delayed:?}");

    let (up, down) = (relay.uplink_stats(), relay.downlink_stats());
    assert_eq!((up.offered, up.forwarded), (40, 40));
    assert_eq!((down.offered, down.forwarded), (40, 40));
    drop(relay);
    drop(client);
    echo.join().expect("the echo thread ends");
}

#[test]
fn the_relay_loses_what_its_link_loses() {
    let (relay, client, echo) = echo_rig();
    relay.set_uplink(LinkImpairment::impair(1.0, 0, 0, 0.0));
    client
        .set_read_timeout(Some(Duration::from_millis(200)))
        .expect("a timeout");
    client.send(&[1; 100]).expect("sent");
    let mut buffer = [0u8; 2048];
    assert!(client.recv(&mut buffer).is_err(), "nothing comes back");
    assert_eq!(relay.uplink_stats().random_drops, 1);

    relay.clear();
    client.send(&[2; 100]).expect("sent");
    let len = client.recv(&mut buffer).expect("echoed");
    assert_eq!(&buffer[..len], &[2; 100]);
    drop(relay);
    drop(client);
    echo.join().expect("the echo thread ends");
}
