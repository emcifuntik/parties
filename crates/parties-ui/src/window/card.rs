//! Which graphics card the window draws with, for a crash report: most
//! crashes outside the program's own code are in the driver of one.

use lurq::app::wgpu_render::{SharedWgpuContext, WgpuFrameExtension};

/// Tells the crash reports the card whenever the renderer has a new one. It
/// draws nothing.
pub(super) struct CardOfReports;

impl WgpuFrameExtension for CardOfReports {
    fn initialize(&mut self, gpu: &SharedWgpuContext) {
        let card = gpu.adapter.get_info();
        // Where the version is depends on the graphics interface: under
        // Direct3D 12 it is the driver, under Vulkan the word about it.
        let driver = format!("{} {}", card.driver, card.driver_info);
        parties_crash::set_gpu(&card.name, &driver);
    }
}
