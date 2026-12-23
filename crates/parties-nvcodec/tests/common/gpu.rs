//! Direct3D devices on the NVIDIA adapter, texture readback, and the
//! process counters the leak test watches.

use std::os::windows::io::{AsRawHandle, BorrowedHandle};

use windows::Win32::Foundation::{CloseHandle, HANDLE, HMODULE};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_FLAG, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC, D3D12_FENCE_FLAG_NONE,
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_READBACK,
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RANGE, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_TEXTURE_COPY_LOCATION,
    D3D12_TEXTURE_COPY_LOCATION_0, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
    D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, D3D12_TEXTURE_LAYOUT_ROW_MAJOR, D3D12CreateDevice,
    ID3D12CommandAllocator, ID3D12CommandList, ID3D12CommandQueue, ID3D12Device, ID3D12Fence,
    ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO,
    IDXGIAdapter1, IDXGIAdapter3, IDXGIFactory1,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, GetProcessHandleCount, WaitForSingleObject,
};
use windows::core::Interface;

/// The PCI vendor identifier of NVIDIA.
const NVIDIA: u32 = 0x10de;

/// The first NVIDIA adapter of the machine.
pub fn nvidia_adapter() -> IDXGIAdapter1 {
    // SAFETY: plain factory creation and enumeration.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().expect("a DXGI factory");
        let mut index = 0;
        while let Ok(adapter) = factory.EnumAdapters1(index) {
            if adapter.GetDesc1().expect("an adapter description").VendorId == NVIDIA {
                return adapter;
            }
            index += 1;
        }
    }
    panic!("no NVIDIA adapter");
}

/// The identifier of that adapter, low part first.
pub fn nvidia_luid() -> [u8; 8] {
    // SAFETY: a plain getter on a live adapter.
    let luid = unsafe { nvidia_adapter().GetDesc1() }
        .expect("an adapter description")
        .AdapterLuid;
    let mut bytes = [0; 8];
    bytes[..4].copy_from_slice(&luid.LowPart.to_le_bytes());
    bytes[4..].copy_from_slice(&luid.HighPart.to_le_bytes());
    bytes
}

/// A Direct3D 11 device on the NVIDIA adapter, with its immediate context.
pub fn d3d11_device() -> (ID3D11Device, ID3D11DeviceContext) {
    let adapter = nvidia_adapter();
    let mut device = None;
    let mut context = None;
    // SAFETY: the out-pointers are valid for the call.
    unsafe {
        D3D11CreateDevice(
            &adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_FLAG(0),
            Some(&[D3D_FEATURE_LEVEL_11_0]),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
    }
    .expect("a Direct3D 11 device");
    (device.expect("a device"), context.expect("a context"))
}

/// A texture the encoder can read.
pub fn d3d11_texture(
    device: &ID3D11Device,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
) -> ID3D11Texture2D {
    let description = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        ..Default::default()
    };
    let mut texture = None;
    // SAFETY: the description is valid and `texture` receives the object.
    unsafe { device.CreateTexture2D(&description, None, Some(&mut texture)) }.expect("a texture");
    texture.expect("a texture")
}

/// A Direct3D 12 device on the NVIDIA adapter.
pub fn d3d12_device() -> ID3D12Device {
    let adapter = nvidia_adapter();
    let mut device: Option<ID3D12Device> = None;
    // SAFETY: `device` receives the object.
    unsafe { D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device) }
        .expect("a Direct3D 12 device");
    device.expect("a device")
}

/// Blocks until `fence` reaches `value`.
fn wait_for_fence(fence: &ID3D12Fence, value: u64) {
    // SAFETY: plain fence and event calls; the event is closed below.
    unsafe {
        if fence.GetCompletedValue() >= value {
            return;
        }
        let event: HANDLE = CreateEventW(None, false, false, None).expect("an event");
        fence
            .SetEventOnCompletion(value, event)
            .expect("SetEventOnCompletion");
        let waited = WaitForSingleObject(event, 10_000);
        let _ = CloseHandle(event);
        assert_eq!(
            waited.0, 0,
            "the fence did not reach {value} within ten seconds"
        );
    }
}

/// Reads textures back to system memory.
pub struct Readback {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
}

/// A texture's bytes, row by row without padding.
pub struct Pixels {
    pub width: usize,
    pub height: usize,
    pub row_bytes: usize,
    pub bytes: Vec<u8>,
}

impl Readback {
    pub fn new(device: &ID3D12Device) -> Self {
        let description = D3D12_COMMAND_QUEUE_DESC {
            Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
            ..Default::default()
        };
        // SAFETY: the description is valid.
        let queue = unsafe { device.CreateCommandQueue(&description) }.expect("a command queue");
        Self {
            device: device.clone(),
            queue,
        }
    }

    /// Opens the shared texture behind `handle`, copies it to a buffer and
    /// returns its bytes.
    pub fn read(&self, handle: BorrowedHandle<'_>) -> Pixels {
        // SAFETY: Direct3D 12 calls on live objects of one device; every
        // pointer handed over outlives the call it is handed to, and the
        // copy has completed (the fence wait) before the buffer is mapped.
        unsafe {
            let mut texture: Option<ID3D12Resource> = None;
            self.device
                .OpenSharedHandle(HANDLE(handle.as_raw_handle()), &mut texture)
                .expect("OpenSharedHandle");
            let texture = texture.expect("a texture");
            let description = texture.GetDesc();
            let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
            let mut rows = 0u32;
            let mut row_bytes = 0u64;
            let mut total = 0u64;
            self.device.GetCopyableFootprints(
                &description,
                0,
                1,
                0,
                Some(&mut footprint),
                Some(&mut rows),
                Some(&mut row_bytes),
                Some(&mut total),
            );

            let heap = D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_READBACK,
                ..Default::default()
            };
            let buffer_description = D3D12_RESOURCE_DESC {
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
            };
            let mut buffer: Option<ID3D12Resource> = None;
            self.device
                .CreateCommittedResource(
                    &heap,
                    D3D12_HEAP_FLAG_NONE,
                    &buffer_description,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut buffer,
                )
                .expect("a readback buffer");
            let buffer = buffer.expect("a readback buffer");

            let allocator: ID3D12CommandAllocator = self
                .device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                .expect("a command allocator");
            let list: ID3D12GraphicsCommandList = self
                .device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
                .expect("a command list");
            let source = D3D12_TEXTURE_COPY_LOCATION {
                pResource: core::mem::transmute_copy(&texture),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    SubresourceIndex: 0,
                },
            };
            let destination = D3D12_TEXTURE_COPY_LOCATION {
                pResource: core::mem::transmute_copy(&buffer),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: footprint,
                },
            };
            list.CopyTextureRegion(&destination, 0, 0, 0, &source, None);
            list.Close().expect("Close");

            let list: ID3D12CommandList = list.cast().expect("a command list");
            self.queue.ExecuteCommandLists(&[Some(list)]);
            let done: ID3D12Fence = self
                .device
                .CreateFence(0, D3D12_FENCE_FLAG_NONE)
                .expect("a fence");
            self.queue.Signal(&done, 1).expect("Signal");
            wait_for_fence(&done, 1);

            let mut mapped = core::ptr::null_mut();
            let range = D3D12_RANGE {
                Begin: 0,
                End: total as usize,
            };
            buffer.Map(0, Some(&range), Some(&mut mapped)).expect("Map");
            let mapped = mapped.cast::<u8>();
            let row_bytes = row_bytes as usize;
            let mut bytes = vec![0u8; row_bytes * rows as usize];
            for row in 0..rows as usize {
                let source = mapped
                    .add(footprint.Offset as usize + row * footprint.Footprint.RowPitch as usize);
                core::ptr::copy_nonoverlapping(
                    source,
                    bytes[row * row_bytes..].as_mut_ptr(),
                    row_bytes,
                );
            }
            buffer.Unmap(0, None);
            Pixels {
                width: description.Width as usize,
                height: rows as usize,
                row_bytes,
                bytes,
            }
        }
    }
}

/// What the operating system and the driver report about this process.
#[derive(Debug, Clone, Copy)]
pub struct ProcessCounters {
    /// Dedicated video memory of the NVIDIA adapter this process uses.
    pub video_memory: u64,
    /// Private bytes of the process.
    pub private_bytes: u64,
    /// Open handles of the process.
    pub handles: u32,
}

/// Reads the counters. The adapter is the one the devices were created on.
pub fn process_counters(adapter: &IDXGIAdapter1) -> ProcessCounters {
    // SAFETY: the out-structures are valid and sized as declared.
    unsafe {
        let adapter: IDXGIAdapter3 = adapter.cast().expect("IDXGIAdapter3");
        let mut video = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        adapter
            .QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut video)
            .expect("QueryVideoMemoryInfo");
        let process = GetCurrentProcess();
        let mut memory = PROCESS_MEMORY_COUNTERS::default();
        GetProcessMemoryInfo(
            process,
            &mut memory,
            size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        )
        .expect("GetProcessMemoryInfo");
        let mut handles = 0u32;
        GetProcessHandleCount(process, &mut handles).expect("GetProcessHandleCount");
        ProcessCounters {
            video_memory: video.CurrentUsage,
            private_bytes: memory.PagefileUsage as u64,
            handles,
        }
    }
}
