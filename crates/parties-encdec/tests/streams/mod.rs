//! Streams that the tests of the decoders of the systems (VideoToolbox,
//! MediaCodec) make or hold, and the software decoders to compare with.
//! Not a test target.

use parties_encdec::backends::openh264::{OpenH264Decoder, OpenH264Encoder};
use parties_encdec::backends::software_av1::SoftwareAv1Decoder;
use parties_encdec::{
    Codec, DecoderConfig, EncodedFrame, EncoderConfig, GpuFrame, I420Frame, VideoDecoder,
    VideoEncoder,
};
use rav1e::prelude::{ChromaSampling, Config, Context, EncoderStatus, FrameType};

/// A picture whose three planes all move with `t`.
fn picture(width: u32, height: u32, t: usize) -> I420Frame {
    let (w, h) = (width as usize, height as usize);
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let plane = |w: usize, h: usize, value: &dyn Fn(usize, usize) -> usize| -> Vec<u8> {
        (0..h)
            .flat_map(|row| (0..w).map(move |column| (column, row)))
            .map(|(column, row)| (16 + value(column, row) % 200) as u8)
            .collect()
    };
    let y = plane(w, h, &|column, row| (column * 3 + row * 2 + t * 7) / 4);
    let u = plane(cw, ch, &|column, _| (column * 5 + t * 3) / 4);
    let v = plane(cw, ch, &|_, row| (row * 5 + t * 11) / 4);
    I420Frame::from_planes(width, height, &y, w, &u, &v, cw).expect("a valid picture")
}

/// A keyframe and `count - 1` delta frames of H.264.
pub fn h264(width: u32, height: u32, count: usize) -> Vec<EncodedFrame> {
    let mut encoder = OpenH264Encoder::new(&EncoderConfig {
        fps: 30,
        bitrate: 4_000_000,
        preferred_codec: Codec::H264,
        ..EncoderConfig::new(width, height)
    })
    .expect("the encoder");
    (0..count)
        .filter_map(|index| {
            let source = GpuFrame::from_i420(picture(width, height, index), 1000 + index as i64);
            encoder.encode(&source, index == 0).expect("encodes")
        })
        .collect()
}

/// A keyframe and `count - 1` delta frames of AV1.
pub fn av1(width: u32, height: u32, count: usize) -> Vec<EncodedFrame> {
    let mut config = rav1e::prelude::EncoderConfig::with_speed_preset(10);
    config.width = width as usize;
    config.height = height as usize;
    config.chroma_sampling = ChromaSampling::Cs420;
    config.low_latency = true;
    config.min_key_frame_interval = 0;
    config.max_key_frame_interval = 1000;
    config.quantizer = 80;
    let mut context: Context<u8> = Config::new()
        .with_encoder_config(config)
        .with_threads(1)
        .new_context()
        .expect("a valid encoder configuration");
    for index in 0..count {
        let source = picture(width, height, index);
        let mut frame = context.new_frame();
        let stride = width as usize;
        for (plane, (samples, stride)) in frame.planes.iter_mut().zip([
            (source.y(), stride),
            (source.u(), stride.div_ceil(2)),
            (source.v(), stride.div_ceil(2)),
        ]) {
            plane.copy_from_raw_u8(samples, stride, 1);
        }
        context.send_frame(frame).expect("takes the frame");
    }
    context.flush();
    let mut stream = Vec::new();
    loop {
        match context.receive_packet() {
            Ok(packet) => stream.push(EncodedFrame {
                codec: Codec::Av1,
                keyframe: packet.frame_type == FrameType::KEY,
                timestamp: 1000 + packet.input_frameno as i64,
                data: packet.data,
            }),
            Err(EncoderStatus::Encoded) => {}
            Err(EncoderStatus::LimitReached) => return stream,
            Err(status) => panic!("the encoder failed: {status:?}"),
        }
    }
}

/// The software decoder of `codec`, which is not H.265.
pub fn software(codec: Codec) -> Box<dyn VideoDecoder> {
    let config = DecoderConfig::new(codec);
    match codec {
        Codec::H264 => Box::new(OpenH264Decoder::new(&config).expect("the software decoder")),
        _ => Box::new(SoftwareAv1Decoder::new(&config).expect("the software decoder")),
    }
}

/// Four fields of one colour each, 320x180: a keyframe and two delta frames
/// by libx265, as hexadecimal. No encoder of H.265 can be built with cargo
/// alone, so these few hundred bytes stand for one.
const H265_FIELDS: [&str; 3] = [
    "0000000140010c01ffff01600000030090000003000003003c92809000000001\
         42010101600000030090000003000003003ca00a080b9f7964a924caf0168080\
         000003008000000f04000000014401c172b462400000012801af0cd9d7718028\
         628efffe7227fff956ffff8a5877670e2aca4ebe966c9cd0793dfefffe3091bf\
         c8a2294f7ea07380ef56b000062cd572536dc370bef73e89e73469090c948389\
         fb9a928537e888f53b01185dc39593aed259aa890501dab4004a6e846ff0201a\
         2d73e1d32bfffbc22b757b2f9c36788137a3feabfc43fcad9f112ba65fb745be\
         691806080815e4daaf65f386cf10cf99ee86cbdb6c508fea2ed7b23c0ec0a14d\
         9d8000a7fc000003000012a00000030000030002adb9859e528ccb4e4a56b82d\
         61ba4f1f5c3f4c002e09d24d220014b0938a60c8ba3d974838d843ff23dc0085\
         bf179a3f400793c13970de3b157ea0062414cb0f542588424bbbf76a465a0063\
         bfdbf8c27ad674a1d09f3814d0199472bda006b2472c0ba23fec1c8379eb52f2\
         9faa3cb18016ca0906f99d809374892450c0000003000003000ae00000030000\
         0f28",
    "000000010201d0097e10c619b6f4a96c37f0f3e838eb57784a930cf706225145\
         80",
    "000000010201d011ffd443061936f4a96c37f0f3e838eb57784a930d431bd130",
];

/// The three units of [`H265_FIELDS`].
pub fn h265_fields() -> Vec<EncodedFrame> {
    H265_FIELDS
        .iter()
        .enumerate()
        .map(|(index, hex)| EncodedFrame {
            codec: Codec::H265,
            keyframe: index == 0,
            timestamp: index as i64,
            data: (0..hex.len())
                .step_by(2)
                .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).expect("hexadecimal"))
                .collect(),
        })
        .collect()
}

/// Checks the colours of the four fields in a picture of [`h265_fields`].
/// What they hold was read with another decoder (FFmpeg's).
#[track_caller]
pub fn assert_fields(held: &I420Frame, what: &str) {
    for (x, y, wanted) in [
        (80, 45, (95, 114, 90)),
        (240, 45, (101, 95, 187)),
        (80, 135, (89, 189, 105)),
        (240, 135, (208, 128, 128)),
    ] {
        let chroma = y / 2 * 160 + x / 2;
        let got = (held.y()[y * 320 + x], held.u()[chroma], held.v()[chroma]);
        assert_eq!(got, wanted, "{what} at {x}, {y}");
    }
}
