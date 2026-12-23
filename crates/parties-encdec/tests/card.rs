//! Decoded pictures that stay on the graphics card (`parties_encdec::card`):
//! every hardware decoder, each on a card of its own vendor, against the
//! same decoder handing its pictures out in system memory. All of it needs
//! a GPU and is ignored:
//! `cargo test -p parties-encdec --test card -- --ignored --test-threads 1`.
#![cfg(windows)]

mod gpu_common;

use std::mem::ManuallyDrop;
use std::os::windows::io::{AsRawHandle, OwnedHandle};

use gpu_common::software_h264_stream;
use parties_encdec::backends::amf::AmfDecoder;
use parties_encdec::backends::d3d11::luid_value;
use parties_encdec::backends::media_foundation::MftDecoder;
use parties_encdec::backends::nvidia::NvdecDecoder;
use parties_encdec::card::{CardPicture, CardTexture};
use parties_encdec::limits::CARD_TEXTURES;
use parties_encdec::probe::{GpuVendor, vendor_of};
use parties_encdec::{
    Codec, CreateError, DecoderConfig, DrawingCard, EncodedFrame, GpuFrame, PixelFormat, Surface,
    VideoDecoder,
};
use windows::Win32::Foundation::{HANDLE, LUID};
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1, IDXGIFactory4,
};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};
use windows::core::Interface;

type Make = fn(&DecoderConfig) -> Result<Box<dyn VideoDecoder>, CreateError>;

/// The decoders with the vendor whose card each is tried on. Media
/// Foundation decodes on any; the first card of the machine is taken.
const DECODERS: [(&str, Option<GpuVendor>, Make); 3] = [
    ("NVDEC", Some(GpuVendor::Nvidia), |config| {
        Ok(Box::new(NvdecDecoder::new(config)?))
    }),
    ("AMF", Some(GpuVendor::Amd), |config| {
        Ok(Box::new(AmfDecoder::new(config)?))
    }),
    ("Media Foundation", None, |config| {
        Ok(Box::new(MftDecoder::for_config(config)?))
    }),
];

/// The first adapter of `vendor`, or the first of all.
fn adapter(vendor: Option<GpuVendor>) -> Option<u64> {
    // SAFETY: plain listing calls; an index past the last adapter is an
    // error, which ends the list.
    #[allow(unsafe_code)]
    let luids: Vec<u64> = unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().expect("DXGI");
        (0..)
            .map_while(|index| factory.EnumAdapters1(index).ok())
            .map(|adapter| {
                let luid = adapter.GetDesc1().expect("a description").AdapterLuid;
                luid_value(luid.LowPart, luid.HighPart)
            })
            .collect()
    };
    luids
        .into_iter()
        .find(|luid| vendor.is_none() || vendor_of(*luid) == vendor)
}

fn config(card: Option<u64>) -> DecoderConfig {
    DecoderConfig {
        card: card.map(|adapter| DrawingCard {
            adapter,
            nv12: true,
        }),
        ..DecoderConfig::new(Codec::H264)
    }
}

fn card_of(frame: &GpuFrame) -> &CardPicture {
    match &frame.surface {
        Surface::Card(picture) => picture,
        other => panic!("a {}", other.kind()),
    }
}

/// Reads shared textures back as the renderer opens them: on a Direct3D 12
/// device of the same card, by their handles.
struct Reader {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
}

impl Reader {
    fn new(luid: u64) -> Self {
        let luid = LUID {
            LowPart: luid as u32,
            HighPart: ((luid >> 32) as u32).cast_signed(),
        };
        // SAFETY: plain creation calls with valid out pointers.
        #[allow(unsafe_code)]
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory1().expect("DXGI");
            let adapter: IDXGIAdapter1 = factory.EnumAdapterByLuid(luid).expect("the adapter");
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &raw mut device)
                .expect("a Direct3D 12 device");
            let device = device.expect("a Direct3D 12 device");
            let queue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    ..Default::default()
                })
                .expect("a queue");
            Self { device, queue }
        }
    }

    /// The first `rows` rows of `row_bytes` bytes of each plane of a shared
    /// texture, given as `(row_bytes, rows)`.
    fn read(&self, handle: &OwnedHandle, planes: &[(usize, usize)]) -> Vec<Vec<u8>> {
        let mut layouts = [D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); 2];
        let mut total = 0_u64;
        // SAFETY: live objects and a live handle; the buffer is as large as
        // the footprints ask for, it is mapped only after the copy is done,
        // and everything outlives the wait.
        #[allow(unsafe_code)]
        unsafe {
            let mut texture: Option<ID3D12Resource> = None;
            self.device
                .OpenSharedHandle(HANDLE(handle.as_raw_handle()), &raw mut texture)
                .expect("opens on the same card");
            let texture = texture.expect("a texture");
            let count = planes.len() as u32;
            self.device.GetCopyableFootprints(
                &texture.GetDesc(),
                0,
                count,
                0,
                Some(layouts.as_mut_ptr()),
                None,
                None,
                Some(&raw mut total),
            );
            let mut buffer: Option<ID3D12Resource> = None;
            self.device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES {
                        Type: D3D12_HEAP_TYPE_READBACK,
                        ..Default::default()
                    },
                    D3D12_HEAP_FLAG_NONE,
                    &D3D12_RESOURCE_DESC {
                        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                        Width: total,
                        Height: 1,
                        DepthOrArraySize: 1,
                        MipLevels: 1,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                        ..Default::default()
                    },
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &raw mut buffer,
                )
                .expect("a read-back buffer");
            let buffer = buffer.expect("a read-back buffer");
            let allocator: ID3D12CommandAllocator = self
                .device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                .expect("an allocator");
            let list: ID3D12GraphicsCommandList = self
                .device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
                .expect("a list");
            for plane in 0..count {
                let mut to = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: ManuallyDrop::new(Some(buffer.clone())),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    ..Default::default()
                };
                to.Anonymous.PlacedFootprint = layouts[plane as usize];
                let mut from = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: ManuallyDrop::new(Some(texture.clone())),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    ..Default::default()
                };
                from.Anonymous.SubresourceIndex = plane;
                list.CopyTextureRegion(&raw const to, 0, 0, 0, &raw const from, None);
                ManuallyDrop::drop(&mut to.pResource);
                ManuallyDrop::drop(&mut from.pResource);
            }
            list.Close().expect("closes");
            self.queue
                .ExecuteCommandLists(&[Some(list.cast().expect("a list"))]);
            let fence: ID3D12Fence = self
                .device
                .CreateFence(0, D3D12_FENCE_FLAG_NONE)
                .expect("a fence");
            self.queue.Signal(&fence, 1).expect("signals");
            // Without an event the call returns when the value is reached.
            fence
                .SetEventOnCompletion(1, HANDLE::default())
                .expect("waits");
            let mut data = core::ptr::null_mut();
            buffer.Map(0, None, Some(&raw mut data)).expect("maps");
            let bytes = core::slice::from_raw_parts(data.cast::<u8>(), total as usize);
            let read = planes
                .iter()
                .zip(&layouts)
                .map(|(&(row_bytes, rows), layout)| {
                    let start = layout.Offset as usize;
                    let pitch = layout.Footprint.RowPitch as usize;
                    (0..rows)
                        .flat_map(|row| &bytes[start + row * pitch..][..row_bytes])
                        .copied()
                        .collect()
                })
                .collect();
            buffer.Unmap(0, None);
            read
        }
    }
}

/// Luma and chroma of a picture on the card, without padding.
fn read(reader: &Reader, frame: &GpuFrame) -> Vec<Vec<u8>> {
    let picture = card_of(frame);
    let (w, h) = (frame.width as usize, frame.height as usize);
    let luma_part = (w, h);
    let chroma_part = (w.next_multiple_of(2), h.div_ceil(2));
    match &picture.textures().as_slice()[picture.index()] {
        CardTexture::Nv12(handle) => {
            assert_eq!(picture.layout().format, PixelFormat::Nv12);
            reader.read(handle, &[luma_part, chroma_part])
        }
        CardTexture::Planes { luma, chroma } => {
            assert_eq!(picture.layout().format, PixelFormat::Nv12Planes);
            let mut planes = reader.read(luma, &[luma_part]);
            planes.extend(reader.read(chroma, &[chroma_part]));
            planes
        }
    }
}

/// Every picture of `units`, each handed to `each` as it comes.
fn decode(decoder: &mut dyn VideoDecoder, units: &[EncodedFrame], mut each: impl FnMut(GpuFrame)) {
    for unit in units {
        if let Some(frame) = decoder.decode(unit).expect("decodes") {
            each(frame);
        }
    }
    while let Some(frame) = decoder.flush().expect("drains") {
        each(frame);
    }
}

#[test]
#[ignore = "needs a GPU"]
fn a_picture_on_the_card_is_the_picture_in_memory() {
    for (name, vendor, make) in DECODERS {
        let Some(luid) = adapter(vendor) else {
            println!("{name}: no card of its vendor");
            continue;
        };
        let reader = Reader::new(luid);
        for (width, height) in [(1280, 720), (638, 358)] {
            let units = software_h264_stream(width, height, 12);
            let mut in_memory = Vec::new();
            decode(
                make(&config(None)).expect("a decoder").as_mut(),
                &units,
                |frame| {
                    let nv12 = frame.as_nv12().expect("a picture in memory");
                    in_memory.push((frame.timestamp, vec![nv12.y().to_vec(), nv12.uv().to_vec()]));
                },
            );
            let mut compared = 0;
            decode(
                make(&config(Some(luid))).expect("a decoder").as_mut(),
                &units,
                |frame| {
                    assert_eq!((frame.width, frame.height), (width, height), "{name}");
                    let (_, expected) = in_memory
                        .iter()
                        .find(|(timestamp, _)| *timestamp == frame.timestamp)
                        .expect("the same picture in memory");
                    assert!(
                        read(&reader, &frame) == *expected,
                        "{name}: another picture"
                    );
                    compared += 1;
                },
            );
            println!("{name}: {compared} pictures of {width}x{height} are the same");
            assert!(compared >= 10, "{name}: {compared}");
        }
    }
}

#[test]
#[ignore = "needs a GPU"]
fn a_picture_that_is_held_is_never_written() {
    for (name, vendor, make) in DECODERS {
        let Some(luid) = adapter(vendor) else {
            continue;
        };
        let reader = Reader::new(luid);
        let mut decoder = make(&config(Some(luid))).expect("a decoder");
        let units = software_h264_stream(640, 360, 20);
        let (first, later) = units.split_at(1);
        let mut held = Vec::new();
        let mut seen = Vec::new();
        for unit in first.iter().chain(later) {
            if let Some(frame) = decoder.decode(unit).expect("decodes") {
                seen.push(read(&reader, &frame));
                held.push(frame);
            }
        }
        // A renderer that keeps everything gets no more than there is, and
        // the decoder went on.
        assert_eq!(held.len(), CARD_TEXTURES, "{name}");
        // Of a picture, its lease alone holds the texture.
        let lease = card_of(&held[0]).lease();
        let first = held.remove(0);
        let (index, textures) = (card_of(&first).index(), card_of(&first).textures().clone());
        drop(first);
        held.truncate(1);

        // Another size has another set; the pictures of the old one stay.
        let mut resized = 0;
        decode(
            decoder.as_mut(),
            &software_h264_stream(320, 240, 6),
            |frame| {
                if (frame.width, frame.height) == (320, 240) {
                    assert!(!card_of(&frame).textures().same(&textures), "{name}");
                    resized += 1;
                }
            },
        );
        assert!(resized > 0, "{name}");
        drop(decoder);
        assert!(read(&reader, &held[0]) == seen[1], "{name}: it was written");
        let (CardTexture::Nv12(luma) | CardTexture::Planes { luma, .. }) =
            &textures.as_slice()[index];
        assert!(
            reader.read(luma, &[(640, 360)])[0] == seen[0][0],
            "{name}: a leased texture was written"
        );
        drop(lease);
    }
}

#[test]
#[ignore = "needs a GPU"]
fn streams_that_come_and_go_leave_no_handles() {
    fn handles() -> u32 {
        let mut count = 0;
        // SAFETY: a pseudo handle and a valid out pointer.
        #[allow(unsafe_code)]
        unsafe { GetProcessHandleCount(GetCurrentProcess(), &raw mut count) }.expect("a count");
        count
    }
    for (name, vendor, make) in DECODERS {
        let Some(luid) = adapter(vendor) else {
            continue;
        };
        let units = software_h264_stream(640, 360, 4);
        let round = || {
            let mut held = Vec::new();
            let mut decoder = make(&config(Some(luid))).expect("a decoder");
            decode(decoder.as_mut(), &units, |frame| held.push(frame));
            assert!(!held.is_empty(), "{name}");
            drop(decoder);
        };
        // The drivers keep some for good at first.
        (0..15).for_each(|_| round());
        let before = handles();
        (0..30).for_each(|_| round());
        let after = handles();
        println!("{name}: {before} handles, {after} after 30 more streams");
        assert!(
            after < before + 30,
            "{name}: from {before} to {after} handles in 30 streams"
        );
    }
}
