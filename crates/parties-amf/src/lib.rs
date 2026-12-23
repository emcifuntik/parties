//! A Rust wrapper for AMD's Advanced Media Framework (AMF): the hardware
//! video encoders and decoders of AMD GPUs.
//!
//! The crate is one of the two codec wrappers of decision D-12
//! (`docs/architecture/08-client-design.md` section 5.4). It has no
//! dependency on the rest of the workspace and no Parties types in its
//! interface.
//!
//! | Module | AMF header | What it holds |
//! |---|---|---|
//! | [`ffi`] | `core/*.h`, `components/Component.h` | The binary interface, declared by hand: tables of function pointers, structs, identifiers |
//! | [`runtime`] | `core/Factory.h`, `core/Trace.h` | [`Runtime`]: loading the runtime library at run time, its version, contexts, tracing |
//! | [`context`] | `core/Context.h` | [`Context`]: the tie to a Direct3D 11 or Direct3D 12 device; allocation of buffers and surfaces |
//! | [`data`] | `core/Data.h`, `Buffer.h`, `Surface.h`, `Plane.h` | [`Buffer`], [`Surface`], [`Plane`], [`Data`] |
//! | [`component`] | `components/Component.h`, `ComponentCaps.h` | [`Component`]: the thin layer over any AMF component; [`Caps`] |
//! | [`mod@property`], [`variant`] | `core/PropertyStorage.h`, `core/Variant.h` | Typed property keys ([`Property`]) and values ([`Variant`]) |
//! | [`properties`] | `components/VideoEncoder*.h`, `VideoDecoderUVD.h` | The property keys and enumerations of the encoders and decoders |
//! | [`encoder`] | | [`Encoder`]: a low-latency H.264, HEVC or AV1 encoder session |
//! | [`decoder`] | | [`Decoder`]: a low-latency decoder session |
//! | [`decode_state`] | | How a decoder reads AMF's result codes: pure code |
//!
//! # Availability
//!
//! Nothing is linked. [`Runtime::load`] looks for the runtime library the AMD
//! display driver installs (`amfrt64.dll`, in the system directory only) and
//! returns [`Error::NotAvailable`] with a typed reason ([`Unavailable`]) when
//! the machine has none, or one that is too old. On a target other than
//! Windows the crate compiles and `Runtime::load` always returns
//! [`Unavailable::UnsupportedPlatform`]; since every other object is made
//! from a `Runtime`, that is the only entry point.
//!
//! # Ownership
//!
//! Every AMF object lives in a type that releases it on drop; no interface
//! pointer crosses the boundary of the crate, and Direct3D objects cross it
//! as the interface types of the `windows` crate.
//!
//! - [`Runtime`], [`Context`] and [`Component`] are handles that can be
//!   cloned and shared between threads.
//! - [`Buffer`], [`Surface`] and [`Data`] are unique: they move between
//!   threads but are not shared, because the AMF reference says data objects
//!   are not thread-safe.
//! - A context is terminated when its last handle is gone, and everything
//!   made from it counts as a handle. A decoded surface on its way to the
//!   screen therefore keeps its decoder and its context alive: the order in
//!   which a pipeline drops things cannot leave a dangling surface.
//!
//! # Copies
//!
//! - Encoder input: a Direct3D 11 texture is wrapped, not copied
//!   (`Context::surface_from_dx11_texture`). A picture in system memory is
//!   written into a surface from [`Context::alloc_surface`]; the encoder
//!   uploads it. That is the fallback path.
//! - Encoder output: [`EncodedFrame::data`] borrows the bytes of the
//!   runtime's buffer.
//! - Decoder input: [`Decoder::decode`] copies the packet once into a buffer
//!   of the runtime; [`Decoder::decode_buffer`] takes a packet that was
//!   received straight into such a buffer, with no copy.
//! - Decoder output: a surface on the GPU; `Surface::dx11_texture` gives the
//!   texture. [`Surface::convert`] to system memory copies and is the
//!   fallback.
//!
//! # Example
//!
//! ```no_run
//! # #[cfg(all(windows, not(parties_amf_stub)))]
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! use parties_amf::{
//!     Codec, Decoder, DecoderConfig, DxVersion, Encoder, EncoderConfig, MemoryType, PlaneType,
//!     Rate, RateControl, Runtime, SurfaceFormat,
//! };
//!
//! // Fails with `Error::NotAvailable` on a machine without an AMD driver.
//! let runtime = Runtime::load()?;
//! let context = runtime.create_context()?;
//! // `None`: AMF creates a Direct3D 11 device on the AMD adapter.
//! context.init_dx11(None, DxVersion::Dx11_0)?;
//!
//! // 60 frames per second at 4 Mbit/s, with a VBV buffer of two frames.
//! let rate = RateControl::cbr(4_000_000, 2 * 4_000_000 / 60);
//! let mut config = EncoderConfig::low_latency(Codec::H264, 1280, 720, Rate::new(60, 1), rate, 7200);
//! config.input_format = SurfaceFormat::Nv12;
//! let mut encoder = Encoder::open(&context, &config)?;
//! let mut decoder = Decoder::open(&context, &DecoderConfig::low_latency(Codec::H264, 1280, 720))?;
//!
//! // A grey picture in system memory. A captured texture would be wrapped
//! // with `context.surface_from_dx11_texture` instead.
//! let mut picture = context.alloc_surface(MemoryType::Host, SurfaceFormat::Nv12, 1280, 720)?;
//! for kind in [PlaneType::Y, PlaneType::Uv] {
//!     let mut plane = picture.plane_mut(kind).ok_or("no plane")?;
//!     for y in 0..plane.as_plane().height() {
//!         plane.row_mut(y).ok_or("no row")?.fill(128);
//!     }
//! }
//!
//! let mut packets = Vec::new();
//! encoder.encode(&picture, true, |frame| packets.push(frame.data().to_vec()))?;
//! for packet in &packets {
//!     decoder.decode(packet, 0, |surface| println!("decoded {:?}", surface.format()))?;
//! }
//! # Ok(())
//! # }
//! # #[cfg(not(all(windows, not(parties_amf_stub))))]
//! # fn main() {}
//! ```
//!
//! # Licence of the interface
//!
//! The declarations in [`ffi`] and the tables in [`properties`] are derived
//! from the headers of the AMF SDK, which AMD publishes under the MIT
//! licence; the notice is reproduced in `src/ffi.rs`. The headers state that
//! AMD grants no licence to the codec standards themselves.

#[macro_use]
mod macros;

mod anchor;
mod interface;
mod pump;
mod sys;

pub mod codec;
pub mod component;
pub mod context;
pub mod data;
pub mod decode_state;
pub mod decoder;
pub mod encoder;
pub mod error;
pub mod ffi;
pub mod properties;
pub mod property;
pub mod result;
pub mod runtime;
pub mod types;
pub mod variant;
pub mod version;
pub mod wide;

#[cfg(all(windows, not(parties_amf_stub)))]
mod d3d;

pub use codec::{Codec, ComponentId};
pub use component::{Caps, Component, IoCaps, PropertyInfo};
pub use context::Context;
#[cfg(all(windows, not(parties_amf_stub)))]
pub use d3d::Dx11Lock;
pub use data::{Buffer, Data, DataObject, Plane, PlaneMut, Surface};
pub use decode_state::{
    QueryDisposition, SubmitDisposition, classify_query_result, classify_submit_result,
};
pub use decoder::{DEFAULT_DECODER_SIZE, DecodeError, DecodeOutcome, Decoder, DecoderConfig};
pub use encoder::{
    EncodeOutcome, EncodedFrame, Encoder, EncoderConfig, FrameKind, MIN_QUERY_TIMEOUT_MS,
    RateControl, RateUpdate, RejectedProperty, query_timeout_ms,
};
pub use error::{Error, Unavailable};
pub use property::{Property, PropertyStorage, PropertyValue};
pub use pump::{
    MAX_BACKPRESSURE_RETRIES, MAX_EMPTY_QUERIES, MAX_OUTPUTS_PER_POLL, MAX_OUTSTANDING_OUTPUTS,
    MAX_SUBMIT_RETRIES,
};
pub use result::AmfResult;
pub use runtime::{Runtime, Trace, TraceLevel, TraceSink, TraceWriter};
pub use types::{
    AccelerationType, Color, DataType, DxVersion, MemoryType, PlaneType, Point, Rate, Ratio, Rect,
    Size, SurfaceFormat,
};
pub use variant::{InterfaceRef, Variant, VariantType};
pub use version::{MINIMUM_RUNTIME_VERSION, SDK_VERSION, Version};
pub use wide::WideName;
