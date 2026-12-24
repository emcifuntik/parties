//! What the window's renderer holds on the graphics card, and how a host
//! hears of it.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use lurq::app::wgpu_render::{SharedWgpuContext, WgpuFrameExtension, WgpuFrameInfo};

/// How often [`StartOptions::on_gpu_memory`](super::StartOptions::on_gpu_memory)
/// is called at most. A window that does not draw is not asked: the report is
/// taken before a frame.
pub const GPU_MEMORY_INTERVAL: Duration = Duration::from_secs(5);

/// How many kinds of allocation a [`GpuMemory`] lists; the smallest of the
/// rest are summed into one line.
pub const MAX_GPU_MEMORY_KINDS: usize = 24;

/// What the window's renderer holds on the graphics card, as wgpu's
/// allocator reports it. It covers the textures and buffers lurq makes
/// through wgpu (atlases, layers and the glass's blur targets, images,
/// staging buffers), not the swap chain (the system's), nor what the
/// engine's codecs or the capture hold on their own devices.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GpuMemory {
    /// Bytes of the memory blocks the allocator holds, used or not: what
    /// the process is charged.
    pub reserved: u64,
    /// Bytes of the allocations in those blocks.
    pub allocated: u64,
    /// The size of each block, in the allocator's order.
    pub blocks: Vec<u64>,
    /// The allocations by name, largest first, at most
    /// [`MAX_GPU_MEMORY_KINDS`].
    pub kinds: Vec<GpuAllocations>,
}

/// The allocations of one name in a [`GpuMemory`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GpuAllocations {
    /// The label the resource was made with; "(others)" for the sum of the
    /// kinds that did not fit, "(unnamed)" for none.
    pub name: String,
    /// How many allocations have it.
    pub count: u32,
    /// Their bytes.
    pub bytes: u64,
}

impl GpuMemory {
    /// The report of an allocator: its totals, its blocks, and its
    /// allocations as names and sizes, summed by name.
    pub fn from_parts<'a>(
        reserved: u64,
        allocated: u64,
        blocks: impl IntoIterator<Item = u64>,
        allocations: impl IntoIterator<Item = (&'a str, u64)>,
    ) -> Self {
        let mut kinds: Vec<GpuAllocations> = Vec::new();
        for (name, size) in allocations {
            let name = if name.is_empty() { "(unnamed)" } else { name };
            match kinds.iter_mut().find(|kind| kind.name == name) {
                Some(kind) => {
                    kind.count = kind.count.saturating_add(1);
                    kind.bytes = kind.bytes.saturating_add(size);
                }
                None => kinds.push(GpuAllocations {
                    name: name.to_owned(),
                    count: 1,
                    bytes: size,
                }),
            }
        }
        kinds.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name)));
        if kinds.len() > MAX_GPU_MEMORY_KINDS {
            let rest = kinds.split_off(MAX_GPU_MEMORY_KINDS - 1);
            kinds.push(GpuAllocations {
                name: "(others)".to_owned(),
                count: rest.iter().map(|kind| kind.count).sum(),
                bytes: rest.iter().map(|kind| kind.bytes).sum(),
            });
        }
        Self {
            reserved,
            allocated,
            blocks: blocks.into_iter().collect(),
            kinds,
        }
    }
}

/// Called with what the renderer holds on the graphics card.
pub type OnGpuMemory = Arc<dyn Fn(&GpuMemory) + Send + Sync>;

/// Takes the allocator's report before a frame, at most every
/// [`GPU_MEMORY_INTERVAL`].
pub(super) struct GpuMemoryProbe {
    on_report: OnGpuMemory,
    last: Option<Instant>,
}

impl GpuMemoryProbe {
    pub(super) fn new(on_report: OnGpuMemory) -> Self {
        Self {
            on_report,
            last: None,
        }
    }
}

impl WgpuFrameExtension for GpuMemoryProbe {
    fn prepare(&mut self, gpu: &SharedWgpuContext, _frame: WgpuFrameInfo<'_>) {
        let now = Instant::now();
        if self
            .last
            .is_some_and(|last| now.duration_since(last) < GPU_MEMORY_INTERVAL)
        {
            return;
        }
        self.last = Some(now);
        // `None` on a back end without an allocator report (not Direct3D
        // 12 or Vulkan).
        if let Some(report) = gpu.device.generate_allocator_report() {
            let memory = GpuMemory::from_parts(
                report.total_reserved_bytes,
                report.total_allocated_bytes,
                report.blocks.iter().map(|block| block.size),
                report
                    .allocations
                    .iter()
                    .map(|allocation| (allocation.name.as_str(), allocation.size)),
            );
            (self.on_report)(&memory);
        }
    }
}
