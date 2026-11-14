//! What the machine has, found without touching a GPU: the display
//! adapters DXGI lists, with their vendors.
//!
//! Listing adapters creates a DXGI factory and reads each adapter's
//! description. It makes no Direct3D device, loads no codec and opens no
//! window, so [`adapters`] is safe to call from anywhere, at any time,
//! including from [`Registry::machine`](crate::registry::Registry::machine)
//! through the hardware factories' `codecs`. On other platforms it lists
//! nothing.
//!
//! The vendor decides whether a hardware backend is worth trying at all:
//! whether the adapter's encoder or decoder handles a codec is only known
//! by asking the driver, which is what the backends' `create` does.

/// The most adapters [`adapters`] lists. A machine has one to three
/// (integrated, discrete, the software rasterizer); the bound keeps a
/// misbehaving enumeration from growing the list without limit.
pub const MAX_ADAPTERS: usize = 16;

/// The vendor of a display adapter, from its PCI vendor id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GpuVendor {
    /// NVIDIA (0x10DE): NVENC and NVDEC.
    Nvidia,
    /// AMD (0x1002, and 0x1022 on some integrated parts): AMF.
    Amd,
    /// Intel (0x8086): Media Foundation's hardware transforms (Quick Sync).
    Intel,
    /// Anything else, with its PCI vendor id.
    Other(u32),
}

impl GpuVendor {
    /// The vendor of a PCI vendor id.
    #[must_use]
    pub const fn from_pci_id(id: u32) -> Self {
        match id {
            0x10DE => Self::Nvidia,
            0x1002 | 0x1022 => Self::Amd,
            0x8086 => Self::Intel,
            other => Self::Other(other),
        }
    }
}

/// One display adapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Adapter {
    /// Its vendor.
    pub vendor: GpuVendor,
    /// Whether it is a software rasterizer (WARP, the "Microsoft Basic
    /// Render Driver"), which has no video engine.
    pub software: bool,
}

/// Whether one of `adapters` is hardware of `vendor`.
#[must_use]
pub fn has_vendor(adapters: &[Adapter], vendor: GpuVendor) -> bool {
    adapters
        .iter()
        .any(|adapter| !adapter.software && adapter.vendor == vendor)
}

/// Whether one of `adapters` is hardware at all.
#[must_use]
pub fn has_hardware(adapters: &[Adapter]) -> bool {
    adapters.iter().any(|adapter| !adapter.software)
}

/// The display adapters of the machine, at most [`MAX_ADAPTERS`]; empty
/// when DXGI is not there or fails, and on other platforms. See the
/// [module documentation](self).
#[must_use]
pub fn adapters() -> Vec<Adapter> {
    #[cfg(windows)]
    {
        dxgi_adapters()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

#[cfg(windows)]
fn dxgi_adapters() -> Vec<Adapter> {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1,
    };

    // SAFETY: no precondition; the factory is released when dropped.
    #[allow(unsafe_code)]
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for index in 0..MAX_ADAPTERS as u32 {
        // SAFETY: a live factory; an index past the last adapter returns
        // `DXGI_ERROR_NOT_FOUND`, which ends the loop.
        #[allow(unsafe_code)]
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(index) }) else {
            break;
        };
        // SAFETY: a live adapter; the description is a plain value.
        #[allow(unsafe_code)]
        let Ok(description) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        found.push(Adapter {
            vendor: GpuVendor::from_pci_id(description.VendorId),
            software: description.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0,
        });
    }
    found
}
