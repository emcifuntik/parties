//! What the measurements of `tests/decoder_memory.rs` read: the graphics
//! memory and decode-engine time of this process, by every measure the
//! system offers, and its private bytes.
//!
//! | Measure | What it is |
//! |---|---|
//! | `dxgi` | `IDXGIAdapter3::QueryVideoMemoryInfo`, `CurrentUsage` of the local segment group: the process's own use as DXGI budgets it |
//! | `counter` | `\GPU Process Memory(pid_*)\Dedicated Usage`: what the task manager shows, per process |
//! | `shared` | `\GPU Process Memory(pid_*)\Shared Usage`: system memory the adapter maps for the process (what an integrated adapter mostly uses) |
//! | `private` | The process's private bytes (`PROCESS_MEMORY_COUNTERS_EX::PrivateUsage`) |
//! | `smi` | `nvidia-smi --query-gpu=memory.used`: the whole NVIDIA adapter, every process |
//!
//! Nothing here runs unless an ignored test calls it.
#![allow(dead_code)]

use std::fmt;
use std::process::Command;

use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL,
    DXGI_QUERY_VIDEO_MEMORY_INFO, IDXGIAdapter1, IDXGIAdapter3, IDXGIFactory1,
};
use windows::Win32::System::Performance::{
    PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA, PDH_RAW_COUNTER_ITEM_W, PdhAddEnglishCounterW,
    PdhCloseQuery, PdhCollectQueryData, PdhGetRawCounterArrayW, PdhOpenQueryW,
};
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::core::{Interface, PCWSTR};

/// The PCI vendor of NVIDIA.
pub const NVIDIA: u32 = 0x10DE;
/// The PCI vendor of AMD.
pub const AMD: u32 = 0x1002;

const MB: f64 = 1_000_000.0;

/// A display adapter of the machine.
pub struct Adapter {
    adapter: IDXGIAdapter3,
    /// Its PCI vendor.
    pub vendor: u32,
    /// Its name.
    pub name: String,
    /// The `luid_0x..._0x...` part of the system counters' instance names,
    /// in upper case.
    luid: String,
}

impl Adapter {
    /// The adapter as DXGI knows it.
    pub fn dxgi(&self) -> IDXGIAdapter1 {
        self.adapter.cast().expect("IDXGIAdapter1")
    }
}

/// Every hardware adapter, in DXGI's order.
pub fn adapters() -> Vec<Adapter> {
    // SAFETY: no precondition.
    #[allow(unsafe_code)]
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.expect("a DXGI factory");
    let mut out = Vec::new();
    for index in 0..16 {
        // SAFETY: a live factory; past the last adapter the call fails.
        #[allow(unsafe_code)]
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(index) }) else {
            break;
        };
        // SAFETY: a live adapter.
        #[allow(unsafe_code)]
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        // The software adapter (Microsoft Basic Render Driver).
        if desc.VendorId == 0x1414 {
            continue;
        }
        let Ok(adapter) = adapter.cast::<IDXGIAdapter3>() else {
            continue;
        };
        let end = desc
            .Description
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(desc.Description.len());
        out.push(Adapter {
            adapter,
            vendor: desc.VendorId,
            name: String::from_utf16_lossy(&desc.Description[..end]),
            luid: format!(
                "LUID_0X{:08X}_0X{:08X}",
                desc.AdapterLuid.HighPart, desc.AdapterLuid.LowPart
            ),
        });
    }
    out
}

/// The first adapter of `vendor`.
pub fn adapter_of(vendor: u32) -> Option<Adapter> {
    adapters()
        .into_iter()
        .find(|adapter| adapter.vendor == vendor)
}

/// One adapter's figures for this process.
#[derive(Clone, Copy, Debug, Default)]
pub struct AdapterSample {
    /// DXGI, local segment group.
    pub dxgi: u64,
    /// DXGI, non-local segment group.
    pub dxgi_nonlocal: u64,
    /// The system counter, dedicated.
    pub counter: u64,
    /// The system counter, shared.
    pub shared: u64,
}

/// Everything read at one moment.
#[derive(Clone, Debug)]
pub struct Sample {
    /// Per adapter, in the order of [`Probe::adapters`].
    pub adapters: Vec<AdapterSample>,
    /// Private bytes of the process.
    pub private: u64,
    /// MiB used on the NVIDIA adapter by every process, when asked for.
    pub smi: Option<u64>,
}

/// Reads [`Sample`]s.
pub struct Probe {
    /// The adapters measured.
    pub adapters: Vec<Adapter>,
    /// Whether `nvidia-smi` is asked (a process start, about 100 ms).
    pub with_smi: bool,
}

impl Probe {
    /// A probe of every hardware adapter.
    pub fn new(with_smi: bool) -> Self {
        Self {
            adapters: adapters(),
            with_smi,
        }
    }

    /// The index of the adapter of `vendor` in samples.
    pub fn index_of(&self, vendor: u32) -> Option<usize> {
        self.adapters
            .iter()
            .position(|adapter| adapter.vendor == vendor)
    }

    /// Reads every measure now.
    pub fn sample(&self) -> Sample {
        let dedicated = own_instances(r"\GPU Process Memory(*)\Dedicated Usage");
        let shared = own_instances(r"\GPU Process Memory(*)\Shared Usage");
        let by_luid = |values: &[(String, i64)], luid: &str| -> u64 {
            values
                .iter()
                .filter(|(name, _)| name.contains(luid))
                .map(|(_, value)| u64::try_from(*value).unwrap_or(0))
                .sum()
        };
        let adapters = self
            .adapters
            .iter()
            .map(|adapter| AdapterSample {
                dxgi: video_memory(&adapter.adapter, DXGI_MEMORY_SEGMENT_GROUP_LOCAL),
                dxgi_nonlocal: video_memory(&adapter.adapter, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL),
                counter: by_luid(&dedicated, &adapter.luid),
                shared: by_luid(&shared, &adapter.luid),
            })
            .collect();
        Sample {
            adapters,
            private: private_bytes(),
            smi: if self.with_smi { smi_used_mib() } else { None },
        }
    }

    /// The video decode engines' running time of this process on the
    /// adapter of `vendor`, in units of 100 ns, summed. NVIDIA calls them
    /// `VideoDecode`, AMD `Video Decode 1` and `Video Codec 0`.
    pub fn decode_time(&self, vendor: u32) -> u64 {
        let Some(adapter) = self.adapters.iter().find(|a| a.vendor == vendor) else {
            return 0;
        };
        own_instances(r"\GPU Engine(*)\Running Time")
            .iter()
            .filter(|(name, _)| {
                let engine = name.rsplit("ENGTYPE_").next().unwrap_or_default();
                name.contains(&adapter.luid)
                    && engine.starts_with("VIDEO")
                    && (engine.contains("DECODE") || engine.contains("CODEC"))
            })
            .map(|(_, value)| u64::try_from(*value).unwrap_or(0))
            .sum()
    }
}

/// The difference between two samples, for one adapter.
#[derive(Clone, Copy, Debug)]
pub struct Delta {
    /// DXGI local, bytes.
    pub dxgi: i64,
    /// DXGI non-local, bytes.
    pub dxgi_nonlocal: i64,
    /// The dedicated counter, bytes.
    pub counter: i64,
    /// The shared counter, bytes.
    pub shared: i64,
    /// Private bytes.
    pub private: i64,
    /// `nvidia-smi`, MiB.
    pub smi: Option<i64>,
}

fn signed(after: u64, before: u64) -> i64 {
    i64::try_from(after).unwrap_or(i64::MAX) - i64::try_from(before).unwrap_or(i64::MAX)
}

impl Sample {
    /// What changed since `before`, on adapter `index`.
    pub fn since(&self, before: &Sample, index: usize) -> Delta {
        let (a, b) = (self.adapters[index], before.adapters[index]);
        Delta {
            dxgi: signed(a.dxgi, b.dxgi),
            dxgi_nonlocal: signed(a.dxgi_nonlocal, b.dxgi_nonlocal),
            counter: signed(a.counter, b.counter),
            shared: signed(a.shared, b.shared),
            private: signed(self.private, before.private),
            smi: match (self.smi, before.smi) {
                (Some(a), Some(b)) => Some(signed(a, b)),
                _ => None,
            },
        }
    }
}

impl fmt::Display for Delta {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mb = |v: i64| v as f64 / MB;
        write!(
            f,
            "dxgi {:+8.1} MB | counter {:+8.1} MB | nonlocal {:+7.1} | shared {:+7.1} | private {:+8.1} MB",
            mb(self.dxgi),
            mb(self.counter),
            mb(self.dxgi_nonlocal),
            mb(self.shared),
            mb(self.private)
        )?;
        if let Some(smi) = self.smi {
            write!(f, " | smi {smi:+5} MiB")?;
        }
        Ok(())
    }
}

fn video_memory(
    adapter: &IDXGIAdapter3,
    group: windows::Win32::Graphics::Dxgi::DXGI_MEMORY_SEGMENT_GROUP,
) -> u64 {
    let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
    // SAFETY: a live adapter and a valid out pointer.
    #[allow(unsafe_code)]
    let read = unsafe { adapter.QueryVideoMemoryInfo(0, group, &raw mut info) };
    read.map_or(0, |()| info.CurrentUsage)
}

/// Private bytes of this process.
pub fn private_bytes() -> u64 {
    let mut counters = PROCESS_MEMORY_COUNTERS_EX {
        cb: u32::try_from(size_of::<PROCESS_MEMORY_COUNTERS_EX>()).expect("small"),
        ..Default::default()
    };
    // SAFETY: the pseudo handle of this process and a structure of the size
    // given.
    #[allow(unsafe_code)]
    unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>(),
            counters.cb,
        )
    }
    .expect("the process's memory counters");
    counters.PrivateUsage as u64
}

/// MiB used on the first NVIDIA adapter, by every process.
pub fn smi_used_mib() -> Option<u64> {
    let output = Command::new("nvidia-smi")
        .args(["--query-gpu=memory.used", "--format=csv,noheader,nounits"])
        .output()
        .ok()?;
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .next()?
        .trim()
        .parse()
        .ok()
}

/// The raw values of a wildcard counter for this process's instances
/// (`pid_<this>_...`), with the instance names in upper case.
fn own_instances(path: &str) -> Vec<(String, i64)> {
    let prefix = format!("PID_{}_", std::process::id());
    pdh_raw(path)
        .into_iter()
        .map(|(name, value)| (name.to_uppercase(), value))
        .filter(|(name, _)| name.starts_with(&prefix))
        .collect()
}

/// Every instance of a wildcard counter path, raw first values.
fn pdh_raw(path: &str) -> Vec<(String, i64)> {
    let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    let mut query = PDH_HQUERY::default();
    let mut counter = PDH_HCOUNTER::default();
    // SAFETY: valid out pointers; the path is NUL-terminated and outlives
    // the call; the query is closed below.
    #[allow(unsafe_code)]
    unsafe {
        if PdhOpenQueryW(PCWSTR::null(), 0, &raw mut query) != 0 {
            return Vec::new();
        }
        if PdhAddEnglishCounterW(query, PCWSTR(wide.as_ptr()), 0, &raw mut counter) != 0
            || PdhCollectQueryData(query) != 0
        {
            PdhCloseQuery(query);
            return Vec::new();
        }
    }
    let mut out = Vec::new();
    for _ in 0..4 {
        let mut size = 0_u32;
        let mut count = 0_u32;
        // SAFETY: a sizing call with no buffer.
        #[allow(unsafe_code)]
        let status =
            unsafe { PdhGetRawCounterArrayW(counter, &raw mut size, &raw mut count, None) };
        if status != PDH_MORE_DATA {
            break;
        }
        // Items first, their names after them: a buffer of `size` bytes,
        // aligned for the items.
        let words = (size as usize).div_ceil(8) + 1;
        let mut buffer = vec![0_u64; words];
        let items = buffer.as_mut_ptr().cast::<PDH_RAW_COUNTER_ITEM_W>();
        // SAFETY: the buffer holds `size` bytes, aligned to 8.
        #[allow(unsafe_code)]
        let status =
            unsafe { PdhGetRawCounterArrayW(counter, &raw mut size, &raw mut count, Some(items)) };
        if status == PDH_MORE_DATA {
            continue;
        }
        if status != 0 {
            break;
        }
        for index in 0..count as usize {
            // SAFETY: PDH wrote `count` items at the start of the buffer, and
            // their names into the rest of it; the buffer lives until the
            // end of the loop body.
            #[allow(unsafe_code)]
            let (name, value) = unsafe {
                let item = &*items.add(index);
                (
                    item.szName.to_string().unwrap_or_default(),
                    item.RawValue.FirstValue,
                )
            };
            out.push((name, value));
        }
        break;
    }
    // SAFETY: the query opened above.
    #[allow(unsafe_code)]
    unsafe {
        PdhCloseQuery(query);
    }
    out
}

/// Waits for the counters to settle after memory was allocated or freed.
pub fn settle() {
    std::thread::sleep(std::time::Duration::from_millis(400));
}
