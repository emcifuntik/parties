//! The video processor of Media Foundation, in front of the encoder. See the
//! [module documentation](super).

use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Media::MediaFoundation::{
    CLSID_VideoProcessorMFT, IMFDXGIDeviceManager, IMFSample, IMFTransform,
    MFCreateDXGISurfaceBuffer, MFCreateSample, MFT_MESSAGE_SET_D3D_MANAGER, MFT_OUTPUT_DATA_BUFFER,
    MFVideoFormat_ARGB32, MFVideoFormat_NV12,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::Interface;

use super::com::{self, Shared, failure};
use crate::error::BackendFailure;

/// The video processor that turns the caller's BGRA textures into NV12 of the
/// encoded size.
pub(super) struct Converter {
    transform: Shared<IMFTransform>,
}

impl Converter {
    pub(super) fn new(
        manager: &IMFDXGIDeviceManager,
        input: (u32, u32),
        output: (u32, u32),
    ) -> Result<Self, BackendFailure> {
        // SAFETY: plain COM creation.
        #[allow(unsafe_code)]
        let transform: IMFTransform =
            unsafe { CoCreateInstance(&CLSID_VideoProcessorMFT, None, CLSCTX_INPROC_SERVER) }
                .map_err(|error| failure("CoCreateInstance(VideoProcessorMFT)", &error))?;
        let input_type = com::video_type(MFVideoFormat_ARGB32, input.0, input.1, None)?;
        let output_type = com::video_type(MFVideoFormat_NV12, output.0, output.1, None)?;
        // SAFETY: the manager outlives the transform's use of it (it is
        // held by the encoder, which drops the converter first); the media
        // types are live.
        #[allow(unsafe_code)]
        unsafe {
            // Not checked: a converter without the manager fails at the first
            // frame.
            let _ =
                transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize);
            transform
                .SetInputType(0, &input_type, 0)
                .map_err(|error| failure("SetInputType(converter)", &error))?;
            transform
                .SetOutputType(0, &output_type, 0)
                .map_err(|error| failure("SetOutputType(converter)", &error))?;
        }
        Ok(Self {
            transform: Shared(transform),
        })
    }

    /// One BGRA texture in, one NV12 sample out.
    pub(super) fn convert(
        &self,
        texture: &ID3D11Texture2D,
    ) -> windows::core::Result<Option<IMFSample>> {
        // SAFETY: a live texture of the device the manager shares, and a
        // live transform; the output buffer is released below whatever the
        // result.
        #[allow(unsafe_code)]
        unsafe {
            let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, texture, 0, false)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            self.transform.0.ProcessInput(0, &sample, 0)?;
            let mut buffers = [MFT_OUTPUT_DATA_BUFFER::default()];
            let mut status = 0_u32;
            let result = self
                .transform
                .0
                .ProcessOutput(0, &mut buffers, &raw mut status);
            let [out] = &mut buffers;
            let sample = core::mem::ManuallyDrop::into_inner(core::mem::take(&mut out.pSample));
            drop(core::mem::ManuallyDrop::into_inner(core::mem::take(
                &mut out.pEvents,
            )));
            result?;
            Ok(sample)
        }
    }
}
