// Reference driver for the differential test of crates/parties-media
// (crates/parties-media/tests/differential.rs, which says how to build and
// run this).
//
// Reads one operation per line on stdin, runs it against the C++ units in
// common/ that parties-media ports, and prints one line of results per
// operation. The Rust test generates the scripts, runs the same operations
// against the port and compares the lines.
//
// A line is "<unit> <operation> <arguments...>". The units:
//   H  video_common.h and the static helpers of VideoSendController
//   D  DatagramSendBacklog          T  video_backlog_threshold_bytes
//   G  ViewerVideoGate              B  TokenBucket
//   E  RateEstimator                C  Coalescer
//   R  VideoFrameReorderBuffer      P  VideoPlayoutClock
//   V  VideoReceiveRouter (playout off)
//   S  VideoSendController
// Doubles travel as the decimal value of their 64 bits, so that both sides
// compute with exactly the same numbers. "<unit> new ..." starts a script
// with a fresh object.
//
// This file needs nothing but the C++ standard library and the headers and
// sources of the units themselves, which compile on their own.

#include <parties/datagram_backlog.h>
#include <parties/video_backlog.h>
#include <parties/video_common.h>
#include <parties/video_frame_reorder.h>
#include <parties/video_playout.h>
#include <parties/video_receive_router.h>
#include <parties/video_send_controller.h>

#include <algorithm>
#include <cinttypes>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <iostream>
#include <memory>
#include <optional>
#include <sstream>
#include <string>
#include <utility>
#include <vector>

using namespace parties;

namespace {

double bits_to_double(uint64_t bits) {
    double d;
    std::memcpy(&d, &bits, sizeof d);
    return d;
}

uint64_t double_to_bits(double d) {
    uint64_t bits;
    std::memcpy(&bits, &d, sizeof bits);
    return bits;
}

struct In {
    std::istringstream ss;
    explicit In(const std::string& line) : ss(line) {}
    std::string word() { std::string w; ss >> w; return w; }
    int64_t i64() { int64_t v = 0; ss >> v; return v; }
    uint64_t u64() { uint64_t v = 0; ss >> v; return v; }
    uint32_t u32() { return static_cast<uint32_t>(u64()); }
    double f64() { return bits_to_double(u64()); }
    bool flag() { return u64() != 0; }
};

std::unique_ptr<DatagramSendBacklog> dgram;
ViewerVideoGate gate;
TokenBucket bucket;
RateEstimator estimator{1.0};
Coalescer coalescer{0};
std::unique_ptr<VideoFrameReorderBuffer> reorder;
std::unique_ptr<VideoPlayoutClock> playout;
std::unique_ptr<VideoSendController> send;

struct RouterEvent { uint32_t stream; std::string text; };
std::vector<RouterEvent> router_events;
std::unique_ptr<VideoReceiveRouter> router;

std::vector<uint8_t> frame_with_header(uint32_t seq, bool key, size_t len) {
    VideoFrameHeader hdr;
    hdr.frame_seq = seq;
    hdr.timestamp = seq;
    hdr.flags = key ? VIDEO_FLAG_KEYFRAME : 0;
    hdr.width = 1920;
    hdr.height = 1080;
    hdr.codec = 1;
    std::vector<uint8_t> buf((std::max)(len, VIDEO_FRAME_HEADER_SIZE), 0xAB);
    hdr.write(buf.data());
    return buf;
}

VideoFrameHeader header_of(uint32_t seq, bool key) {
    VideoFrameHeader hdr;
    hdr.frame_seq = seq;
    hdr.flags = key ? VIDEO_FLAG_KEYFRAME : 0;
    return hdr;
}

void dgram_state(std::ostream& out, const char* result, int64_t now) {
    out << result << ' ' << dgram->queued() << ' ' << dgram->head_wait_us(now) << ' ' << dgram->dropped();
}

void run_dgram(In& in, std::ostream& out) {
    const std::string op = in.word();
    if (op == "new") {
        DatagramBacklogLimits limits;
        limits.max_queued = static_cast<int32_t>(in.i64());
        limits.max_delay_us = in.i64();
        limits.holdoff_us = in.i64();
        dgram = std::make_unique<DatagramSendBacklog>(limits);
        out << "ok";
    } else if (op == "admit") {
        const int64_t now = in.i64();
        const bool ok = dgram->admit(now);
        dgram_state(out, ok ? "1" : "0", now);
    } else if (op == "queued") {
        const int64_t now = in.i64();
        dgram->on_queued(now);
        dgram_state(out, "-", now);
    } else if (op == "failed") {
        const int64_t now = in.i64();
        dgram->on_send_failed();
        dgram_state(out, "-", now);
    } else if (op == "dequeued") {
        const int64_t now = in.i64();
        const int64_t waited = in.i64();
        dgram->on_dequeued(now, waited);
        dgram_state(out, "-", now);
    } else if (op == "reset") {
        const int64_t now = in.i64();
        dgram->reset();
        dgram_state(out, "-", now);
    }
}

void run_threshold(In& in, std::ostream& out) {
    const double rate = in.f64();
    const uint32_t min_rtt = in.u32();
    const int64_t headroom = in.i64();
    const uint32_t srtt = in.u32();
    const uint32_t loss = in.u32();
    out << video_backlog_threshold_bytes(rate) << ' '
        << video_backlog_threshold_bytes(rate, min_rtt, headroom) << ' '
        << video_backlog_threshold_bytes(rate, min_rtt, headroom, srtt, loss);
}

void run_gate(In& in, std::ostream& out) {
    const std::string op = in.word();
    if (op == "new") {
        gate = ViewerVideoGate{};
        out << "ok";
    } else if (op == "admit") {
        const int64_t outstanding = in.i64();
        const int64_t threshold = in.i64();
        const bool key = in.flag();
        bool needs = false;
        const bool fwd = gate.admit(outstanding, threshold, key, &needs);
        out << fwd << ' ' << needs << ' ' << gate.awaiting_keyframe;
    } else if (op == "allow") {
        out << gate.allow_keyframe_request(in.i64());
    } else if (op == "require") {
        gate.awaiting_keyframe = true;
        out << gate.awaiting_keyframe;
    }
}

void run_bucket(In& in, std::ostream& out) {
    const std::string op = in.word();
    if (op == "new") {
        const double rate = in.f64();
        const double burst = in.f64();
        bucket = TokenBucket(rate, burst);
        out << "ok";
    } else if (op == "take") {
        const int64_t now = in.i64();
        const double cost = in.f64();
        out << bucket.try_take(now, cost);
    }
}

void run_estimator(In& in, std::ostream& out) {
    const std::string op = in.word();
    if (op == "new") {
        estimator = RateEstimator(in.f64());
        out << "ok";
    } else if (op == "add") {
        const int64_t now = in.i64();
        const uint64_t bytes = in.u64();
        estimator.add(now, static_cast<size_t>(bytes));
        out << estimator.ready() << ' ' << double_to_bits(estimator.bytes_per_second(123.0));
    }
}

void run_coalescer(In& in, std::ostream& out) {
    const std::string op = in.word();
    if (op == "new") {
        coalescer = Coalescer(in.i64());
        out << "ok";
    } else if (op == "allow") {
        out << coalescer.allow(in.i64());
    }
}

void run_reorder(In& in, std::ostream& out) {
    const std::string op = in.word();
    if (op == "new") {
        VideoFrameReorderConfig cfg;
        cfg.min_hold_ms = in.u32();
        cfg.max_hold_ms = in.u32();
        cfg.rtt_hold_factor = in.u32();
        cfg.hold_extra_ms = in.u32();
        cfg.max_held_frames = static_cast<size_t>(in.u64());
        cfg.max_bytes = static_cast<size_t>(in.u64());
        reorder = std::make_unique<VideoFrameReorderBuffer>(cfg);
        out << "ok";
        return;
    }
    std::string events;
    auto deliver = [&events](const VideoFrameHeader& hdr, std::vector<uint8_t>&&) {
        if (!events.empty()) events += ',';
        events += 'D' + std::to_string(hdr.frame_seq);
    };
    auto lost = [&events](uint32_t seq) {
        if (!events.empty()) events += ',';
        events += 'L' + std::to_string(seq);
    };
    int64_t now = 0;
    if (op == "rtt") {
        reorder->set_rtt(in.u32());
        now = in.i64();
    } else if (op == "started") {
        const uint32_t seq = in.u32();
        const bool key = in.flag();
        now = in.i64();
        reorder->on_frame_started(header_of(seq, key), now);
    } else if (op == "frame") {
        const uint32_t seq = in.u32();
        const bool key = in.flag();
        const size_t len = static_cast<size_t>(in.u64());
        now = in.i64();
        reorder->on_frame(header_of(seq, key), std::vector<uint8_t>(len), now, deliver, lost);
    } else if (op == "aborted") {
        const uint32_t seq = in.u32();
        now = in.i64();
        reorder->on_frame_aborted(seq, now, deliver, lost);
    } else if (op == "poll") {
        now = in.i64();
        reorder->poll(now, deliver, lost);
    } else if (op == "reset") {
        now = in.i64();
        reorder->reset();
    }
    out << (events.empty() ? "-" : events) << ' ' << reorder->held_frames() << ' ' << reorder->held_bytes()
        << ' ' << reorder->has_baseline() << ' ' << reorder->needs_keyframe() << ' '
        << reorder->keyframe_in_flight(now) << ' ' << reorder->should_request_keyframe(now) << ' '
        << reorder->last_delivered() << ' ' << reorder->hold_us();
}

void run_playout(In& in, std::ostream& out) {
    const std::string op = in.word();
    if (op == "new") {
        VideoPlayoutConfig cfg;
        cfg.max_delay_ms = in.u32();
        cfg.window_ms = in.u32();
        cfg.percentile = in.f64();
        cfg.decay_ms_per_s = in.u32();
        playout = std::make_unique<VideoPlayoutClock>(cfg);
        out << "ok";
    } else if (op == "time") {
        const bool has_ts = in.flag();
        VideoFrameHeader hdr;
        hdr.timestamp = in.u32();
        hdr.flags = has_ts ? VIDEO_FLAG_CAPTURE_TIME : 0;
        const int64_t arrival = in.i64();
        const int64_t at = playout->playout_time(hdr, arrival);
        out << at << ' ' << playout->delay_us();
    } else if (op == "reset") {
        playout->reset();
        out << "- " << playout->delay_us();
    }
}

void run_router(In& in, std::ostream& out) {
    const std::string op = in.word();
    if (op == "new") {
        VideoReceiveRouterConfig cfg;
        cfg.reorder.min_hold_ms = in.u32();
        cfg.reorder.max_hold_ms = in.u32();
        cfg.reorder.rtt_hold_factor = in.u32();
        cfg.reorder.hold_extra_ms = in.u32();
        cfg.reorder.max_held_frames = static_cast<size_t>(in.u64());
        cfg.reorder.max_bytes = static_cast<size_t>(in.u64());
        cfg.base_backoff_ms = in.u32();
        cfg.max_backoff_ms = in.u32();
        cfg.playout = false;
        router = std::make_unique<VideoReceiveRouter>(
            [](uint32_t stream, const VideoFrameHeader& hdr, std::vector<uint8_t>&&) {
                router_events.push_back({stream, "D" + std::to_string(stream) + ":" + std::to_string(hdr.frame_seq)});
            },
            [](uint32_t stream) {
                router_events.push_back({stream, "R" + std::to_string(stream)});
            },
            cfg);
        out << "ok";
        return;
    }
    router_events.clear();
    int64_t now = 0;
    if (op == "open") {
        const uint32_t stream = in.u32();
        const bool timed = in.flag();
        now = in.i64();
        router->open(stream, timed ? now : 0);
    } else if (op == "close") {
        const uint32_t stream = in.u32();
        now = in.i64();
        router->close(stream);
    } else if (op == "closeall") {
        now = in.i64();
        router->close_all();
    } else if (op == "rtt") {
        router->set_rtt(in.u32());
        now = in.i64();
    } else if (op == "started") {
        const uint32_t stream = in.u32();
        const uint32_t seq = in.u32();
        const bool key = in.flag();
        now = in.i64();
        router->on_frame_started(stream, header_of(seq, key), now);
    } else if (op == "frame") {
        const uint32_t stream = in.u32();
        const uint32_t seq = in.u32();
        const bool key = in.flag();
        const size_t len = static_cast<size_t>(in.u64());
        now = in.i64();
        router->on_frame(stream, frame_with_header(seq, key, len), now);
    } else if (op == "aborted") {
        const uint32_t stream = in.u32();
        const uint32_t seq = in.u32();
        const bool have = in.flag();
        now = in.i64();
        router->on_frame_aborted(stream, seq, have, now);
    } else if (op == "request") {
        const uint32_t stream = in.u32();
        now = in.i64();
        router->request_keyframe(stream, now);
    } else if (op == "tick") {
        const uint32_t mask = in.u32();
        now = in.i64();
        router->tick(now, [mask](uint32_t stream) { return (mask >> stream) & 1u; });
    }
    // The C++ visits its streams in hash order; compare per stream.
    std::stable_sort(router_events.begin(), router_events.end(),
                     [](const RouterEvent& a, const RouterEvent& b) { return a.stream < b.stream; });
    if (router_events.empty()) out << '-';
    for (size_t i = 0; i < router_events.size(); ++i) {
        if (i) out << ',';
        out << router_events[i].text;
    }
    for (uint32_t stream = 1; stream <= 3; ++stream) {
        const auto stats = router->stats(stream);
        out << " | " << router->is_open(stream) << ' ' << router->should_request_keyframe(stream, now) << ' '
            << stats.frames_delivered << ' ' << stats.keyframes_delivered << ' ' << stats.requests_sent << ' '
            << stats.requests_paced;
    }
}

VideoSendControllerConfig read_send_config(In& in) {
    VideoSendControllerConfig cfg;
    cfg.target_bitrate_bps = in.u32();
    cfg.min_bitrate_bps = in.u32();
    cfg.queue_budget_ms = in.u32();
    cfg.congestion_queue_ms = in.u32();
    cfg.admission_drop_ratio = in.f64();
    cfg.window_ms = in.u32();
    cfg.congested_windows = in.u32();
    cfg.clean_windows = in.u32();
    cfg.decrease_factor = in.f64();
    cfg.goodput_factor = in.f64();
    cfg.increase_factor = in.f64();
    cfg.default_rtt_us = in.u32();
    cfg.min_reconfigure_ms = in.u32();
    cfg.min_reconfigure_delta = in.f64();
    return cfg;
}

void run_send(In& in, std::ostream& out) {
    const std::string op = in.word();
    std::string result = "-";
    if (op == "new") {
        send = std::make_unique<VideoSendController>(read_send_config(in));
    } else if (op == "resetwith") {
        send->reset(read_send_config(in));
    } else if (op == "enq") {
        send->on_enqueued(static_cast<size_t>(in.u64()));
    } else if (op == "done") {
        send->on_completed(static_cast<size_t>(in.u64()));
    } else if (op == "fail") {
        send->on_send_failed(0);
    } else if (op == "encdrop") {
        send->on_encoder_drop();
    } else if (op == "admit") {
        result = send->admit_frame(0) ? "1" : "0";
    } else if (op == "stats") {
        const int64_t now = in.i64();
        const uint32_t rtt = in.u32();
        const uint64_t suspected = in.u64();
        const uint64_t spurious = in.u64();
        const uint64_t sent = in.u64();
        send->on_connection_stats(now, rtt, suspected, spurious, sent);
    } else if (op == "tick") {
        send->tick(in.i64());
    } else if (op == "target") {
        send->set_target_bitrate(in.u32());
    } else if (op == "reset") {
        send->reset();
    } else if (op == "clear") {
        send->clear_outstanding();
    } else if (op == "takebr") {
        const auto v = send->take_bitrate_update();
        result = v ? std::to_string(*v) : "none";
    } else if (op == "takekf") {
        result = send->take_keyframe_request() ? "1" : "0";
    }
    const auto s = send->stats();
    out << result << ' ' << send->bitrate_bps() << ' ' << send->outstanding_bytes() << ' ' << s.rtt_us << ' '
        << s.queue_delay_ms << ' ' << s.goodput_bps << ' ' << double_to_bits(s.loss_ratio) << ' '
        << s.admission_drops << ' ' << s.send_failures << ' ' << s.decreases;
}

void run_helpers(In& in, std::ostream& out) {
    const std::string op = in.word();
    if (op == "seq") {
        const uint32_t a = in.u32();
        const uint32_t b = in.u32();
        out << video_seq_newer(a, b) << ' ' << video_seq_distance(a, b);
    } else if (op == "qdelay") {
        const int64_t outstanding = in.i64();
        const uint32_t bitrate = in.u32();
        const uint32_t rtt = in.u32();
        out << VideoSendController::queue_delay_ms(outstanding, bitrate, rtt);
    } else if (op == "inflight") {
        const uint32_t rtt = in.u32();
        const double loss = in.f64();
        out << VideoSendController::in_flight_time_us(rtt, loss);
    }
}

} // namespace

int main() {
    std::ios::sync_with_stdio(false);
    std::string line;
    std::ostringstream out;
    while (std::getline(std::cin, line)) {
        if (!line.empty() && line.back() == '\r') line.pop_back();
        if (line.empty()) continue;
        In in(line);
        const std::string unit = in.word();
        if (unit == "D") run_dgram(in, out);
        else if (unit == "T") run_threshold(in, out);
        else if (unit == "G") run_gate(in, out);
        else if (unit == "B") run_bucket(in, out);
        else if (unit == "E") run_estimator(in, out);
        else if (unit == "C") run_coalescer(in, out);
        else if (unit == "R") run_reorder(in, out);
        else if (unit == "P") run_playout(in, out);
        else if (unit == "V") run_router(in, out);
        else if (unit == "S") run_send(in, out);
        else if (unit == "H") run_helpers(in, out);
        else out << "?";
        out << '\n';
        if (out.tellp() > (1 << 20)) {
            std::cout << out.str();
            out.str({});
        }
    }
    std::cout << out.str();
    return 0;
}
