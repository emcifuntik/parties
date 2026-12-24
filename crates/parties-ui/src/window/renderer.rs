//! The renderer the windows are drawn with.

use std::sync::Arc;

use lurq::app::wgpu_render::{WgpuPresentMode, WgpuRenderEngine};

use super::{GpuMemoryProbe, OnGpuMemory};

/// The renderer of a window. It gives `on_gpu_memory` what it holds on the
/// graphics card.
pub(super) fn engine(on_gpu_memory: Option<&OnGpuMemory>) -> WgpuRenderEngine {
    let mut engine = with_present_mode(WgpuRenderEngine::new());
    if let Some(on_report) = on_gpu_memory {
        engine.add_frame_extension(GpuMemoryProbe::new(Arc::clone(on_report)));
    }
    engine
}

fn with_present_mode(engine: WgpuRenderEngine) -> WgpuRenderEngine {
    // Under Wayland a compositor takes no frame of a window that nobody can
    // see, and the usual `Fifo` then waits in `present`, on the thread of the
    // interface, for as long as that lasts. `Mailbox` did not wait when it
    // was tried (docs/spikes/004-lurq-on-linux.md); where a driver lacks it,
    // lurq takes `Fifo` after all.
    if cfg!(target_os = "linux") {
        engine.with_present_mode(WgpuPresentMode::Mailbox)
    } else {
        engine
    }
}
