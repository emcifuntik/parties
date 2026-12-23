//! The initialised encoder: pictures in, bitstream out.

use core::ffi::c_void;
use core::ptr;
use std::sync::Arc;

#[cfg(windows)]
use super::buffers::RegisteredResource;
use super::buffers::{Bitstream, BitstreamBuffer, InputBuffer};
use super::config::{apply_rate, validate_rate};
use super::{BufferFormat, ConstantBitrate, EncoderConfig, Session, SessionShared, Tuning};
use crate::error::{Error, NvencStatus, Result};
use crate::sys::nvenc as sys;

/// The picture the encoder reads.
#[derive(Debug, Clone, Copy)]
pub enum Input<'a> {
    /// A picture in system memory.
    Buffer(&'a InputBuffer),
    /// A registered texture, read in place.
    #[cfg(windows)]
    Resource(&'a RegisteredResource),
}

/// What goes with one input picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Picture {
    /// The presentation time, in any unit; it comes back with the
    /// bitstream and is used by nothing else.
    pub timestamp: u64,
    /// Code this picture as a keyframe, with the stream headers, whatever
    /// the refresh policy says. This is how a viewer that asked for a clean
    /// picture gets one.
    pub force_keyframe: bool,
}

/// An initialised encoder session.
///
/// Dropping it flushes the encoder. Buffers and registered textures of the
/// session may be dropped before or after it.
pub struct Encoder {
    shared: Arc<SessionShared>,
    config: EncoderConfig,
    tuning: Tuning,
    // Kept for `set_bitrate`, which reconfigures with the same parameters
    // and a new rate control. Boxed: the two are several kilobytes.
    init: Box<sys::NV_ENC_INITIALIZE_PARAMS>,
    raw_config: Box<sys::NV_ENC_CONFIG>,
}

// SAFETY: the raw structures kept here are plain data (their pointer fields
// are null between calls), and every call into the session takes its lock.
unsafe impl Send for Encoder {}

impl Session {
    /// Configures the session and turns it into an encoder.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] for a configuration that is wrong on its
    /// face, [`Error::Unsupported`] when the GPU does not encode the codec,
    /// and the driver's error when it refuses the configuration (a size
    /// above its limit, for example). The session is closed on failure.
    pub fn into_encoder(self, config: &EncoderConfig) -> Result<Encoder> {
        // SAFETY: the closure changes nothing, so the configuration is the
        // one this crate built.
        unsafe { self.into_encoder_with(config, |_, _| {}) }
    }

    /// Like [`Session::into_encoder`], with a last word on the raw
    /// structures: `customize` runs after the configuration has been
    /// written and before the encoder is initialised.
    ///
    /// This is the way to settings the safe configuration does not cover
    /// (a profile, adaptive quantisation, slices, colour description).
    ///
    /// # Safety
    ///
    /// The structures are handed to the driver as `customize` leaves them.
    /// Every pointer field it sets must be valid for the driver to read
    /// until this function returns, `encodeConfig` must be left alone, and
    /// the result must remain a configuration that returns the bitstream of
    /// every picture at once: no B-frames, no lookahead, no asynchronous
    /// mode. [`Encoder::encode`] detects a violation of the last rule and
    /// fails with [`Error::EncoderReordered`].
    pub unsafe fn into_encoder_with(
        self,
        config: &EncoderConfig,
        customize: impl FnOnce(&mut sys::NV_ENC_INITIALIZE_PARAMS, &mut sys::NV_ENC_CONFIG),
    ) -> Result<Encoder> {
        config.validate()?;
        if !self.codecs()?.contains(&config.codec) {
            return Err(Error::Unsupported(format!(
                "this GPU does not encode {}",
                config.codec
            )));
        }
        let codec_guid = config.codec.encode_guid();
        let preset_guid = config.preset.guid();

        let session = self.shared.lock()?;

        // The preset's own configuration is the base. A driver may not
        // have the tuning for a codec; the fallback is tried then.
        let mut preset = Box::new(sys::NV_ENC_PRESET_CONFIG::default());
        let mut chosen = None;
        let mut refusal = None;
        for tuning in core::iter::once(config.tuning).chain(config.fallback_tuning) {
            *preset = sys::NV_ENC_PRESET_CONFIG {
                version: sys::NVCODEC_NV_ENC_PRESET_CONFIG_VER,
                ..Default::default()
            };
            preset.presetCfg.version = sys::NVCODEC_NV_ENC_CONFIG_VER;
            // SAFETY: the session is live and locked; `preset` is
            // initialised for its version.
            let status = unsafe {
                (session.fns().get_encode_preset_config_ex)(
                    session.raw(),
                    codec_guid,
                    preset_guid,
                    tuning.raw(),
                    &mut *preset,
                )
            };
            match session.check("NvEncGetEncodePresetConfigEx", status) {
                Ok(()) => {
                    chosen = Some(tuning);
                    break;
                }
                Err(error) => refusal = Some(error),
            }
        }
        let Some(tuning) = chosen else {
            return Err(refusal.unwrap_or(Error::InvalidArgument("no tuning")));
        };

        let mut raw_config = Box::new(preset.presetCfg);
        config.apply(&mut raw_config);

        let mut init = Box::new(sys::NV_ENC_INITIALIZE_PARAMS {
            version: sys::NVCODEC_NV_ENC_INITIALIZE_PARAMS_VER,
            encodeGUID: codec_guid,
            presetGUID: preset_guid,
            encodeWidth: config.width,
            encodeHeight: config.height,
            darWidth: config.width,
            darHeight: config.height,
            frameRateNum: config.frame_rate.numerator,
            frameRateDen: config.frame_rate.denominator,
            // The encoder decides the picture types.
            enablePTD: 1,
            tuningInfo: tuning.raw(),
            maxEncodeWidth: config.width,
            maxEncodeHeight: config.height,
            ..Default::default()
        });
        customize(&mut init, &mut raw_config);
        init.encodeConfig = &mut *raw_config;

        // SAFETY: the session is live and locked; `init` is initialised for
        // its version and points at `raw_config`, which outlives the call.
        // Pointers `customize` added are valid by the caller's contract.
        let status = unsafe { (session.fns().initialize_encoder)(session.raw(), &mut *init) };
        let initialised = session.check("NvEncInitializeEncoder", status);
        // Nothing may keep the pointers past the call.
        init.encodeConfig = ptr::null_mut();
        init.privData = ptr::null_mut();
        initialised?;
        drop(session);

        Ok(Encoder {
            shared: self.shared,
            config: config.clone(),
            tuning,
            init,
            raw_config,
        })
    }
}

impl Encoder {
    /// The configuration the encoder runs with. The rate control follows
    /// [`Encoder::set_bitrate`].
    #[must_use]
    pub fn config(&self) -> &EncoderConfig {
        &self.config
    }

    /// The tuning the driver accepted: [`EncoderConfig::tuning`], or its
    /// fallback.
    #[must_use]
    pub fn tuning(&self) -> Tuning {
        self.tuning
    }

    /// Creates a system-memory input picture of the encoder's size.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] for a format this crate does not let a
    /// caller write (anything but NV12, ARGB and ABGR).
    pub fn create_input_buffer(&self, format: BufferFormat) -> Result<InputBuffer> {
        InputBuffer::create(&self.shared, self.config.width, self.config.height, format)
    }

    /// Creates a buffer for coded pictures.
    pub fn create_bitstream_buffer(&self) -> Result<BitstreamBuffer> {
        BitstreamBuffer::create(&self.shared)
    }

    /// Registers a texture of the session's Direct3D 11 device as an
    /// input the encoder reads in place.
    ///
    /// The texture must have the encoder's size and the layout `format`
    /// names (`B8G8R8A8_UNORM` for [`BufferFormat::Argb`], `NV12` for
    /// [`BufferFormat::Nv12`], and so on); the driver refuses one that
    /// does not. Register each texture once and reuse the registration:
    /// registering is far more expensive than encoding.
    #[cfg(windows)]
    pub fn register_d3d11_texture(
        &self,
        texture: &windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
        format: BufferFormat,
    ) -> Result<RegisteredResource> {
        RegisteredResource::register(
            &self.shared,
            texture,
            self.config.width,
            self.config.height,
            format,
        )
    }

    /// Encodes one picture and returns its bitstream.
    ///
    /// The call blocks until the picture is coded. `input` is only read
    /// during the call. The returned [`Bitstream`] borrows `output`; drop
    /// it before the next picture goes into the same buffer.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] when `input` or `output` belongs to
    /// another session or has another size; the driver's error otherwise.
    /// [`Error::EncoderReordered`] when the encoder held the picture back,
    /// which a raw configuration with B-frames or lookahead causes: the
    /// session cannot be used after that.
    pub fn encode<'b>(
        &mut self,
        input: Input<'_>,
        output: &'b mut BitstreamBuffer,
        picture: &Picture,
    ) -> Result<Bitstream<'b>> {
        if !self.shared.is(output.shared()) {
            return Err(Error::InvalidArgument(
                "the bitstream buffer is of another session",
            ));
        }
        let (input_shared, width, height) = match input {
            Input::Buffer(buffer) => (buffer.shared(), buffer.width(), buffer.height()),
            #[cfg(windows)]
            Input::Resource(resource) => (resource.shared(), resource.width(), resource.height()),
        };
        if !self.shared.is(input_shared) {
            return Err(Error::InvalidArgument("the input is of another session"));
        }
        if width != self.config.width || height != self.config.height {
            return Err(Error::InvalidArgument(
                "the input does not have the encoder's size",
            ));
        }

        let session = self.shared.lock()?;

        // A registered texture is mapped for the duration of the call.
        let (input_pointer, format, pitch, mapped): (*mut c_void, _, u32, bool) = match input {
            Input::Buffer(buffer) => (
                buffer.raw(),
                buffer.format().raw(),
                buffer.pitch() as u32,
                false,
            ),
            #[cfg(windows)]
            Input::Resource(resource) => {
                let mut map = sys::NV_ENC_MAP_INPUT_RESOURCE {
                    version: sys::NVCODEC_NV_ENC_MAP_INPUT_RESOURCE_VER,
                    registeredResource: resource.raw(),
                    ..Default::default()
                };
                // SAFETY: the session is live and locked; the registration
                // belongs to it and is not mapped.
                let status = unsafe { (session.fns().map_input_resource)(session.raw(), &mut map) };
                session.check("NvEncMapInputResource", status)?;
                (map.mappedResource, map.mappedBufferFmt, 0, true)
            }
        };
        let unmap = |session: &super::Locked<'_>| -> Result<()> {
            if !mapped {
                return Ok(());
            }
            // SAFETY: the session is live and locked, and `input_pointer`
            // is the mapping made above, unmapped once.
            let status =
                unsafe { (session.fns().unmap_input_resource)(session.raw(), input_pointer) };
            session.check("NvEncUnmapInputResource", status)
        };

        let mut flags = 0u32;
        if picture.force_keyframe {
            flags |= (sys::NV_ENC_PIC_FLAG_FORCEIDR | sys::NV_ENC_PIC_FLAG_OUTPUT_SPSPPS) as u32;
        }
        // On the stack, like everything else of this call: encoding a
        // picture allocates nothing.
        let mut params = sys::NV_ENC_PIC_PARAMS {
            version: sys::NVCODEC_NV_ENC_PIC_PARAMS_VER,
            inputWidth: width,
            inputHeight: height,
            inputPitch: pitch,
            encodePicFlags: flags,
            inputTimeStamp: picture.timestamp,
            inputBuffer: input_pointer,
            outputBitstream: output.raw(),
            bufferFmt: format,
            pictureStruct: sys::NV_ENC_PIC_STRUCT_FRAME,
            ..Default::default()
        };
        // SAFETY: the session is live and locked; `params` is initialised
        // for its version and names an input and an output of this session,
        // both unlocked (the borrows of this call guarantee it).
        let status = unsafe { (session.fns().encode_picture)(session.raw(), &mut params) };
        if status != sys::NV_ENC_SUCCESS {
            let error = if status == sys::NV_ENC_ERR_NEED_MORE_INPUT {
                // The encoder kept the picture and still refers to the
                // input and the output. This path cannot track that.
                self.shared.fail();
                Error::EncoderReordered
            } else {
                session
                    .check("NvEncEncodePicture", status)
                    .err()
                    .unwrap_or(Error::Nvenc {
                        call: "NvEncEncodePicture",
                        status: NvencStatus(status),
                        detail: None,
                    })
            };
            let _ = unmap(&session);
            return Err(error);
        }

        // Blocks until the picture is coded. The input has to stay mapped
        // until then, which is why it is unmapped after this call and not
        // before.
        let mut lock = sys::NV_ENC_LOCK_BITSTREAM {
            version: sys::NVCODEC_NV_ENC_LOCK_BITSTREAM_VER,
            outputBitstream: output.raw(),
            ..Default::default()
        };
        // SAFETY: the session is live and locked; the buffer belongs to it
        // and has just been handed a picture.
        let status = unsafe { (session.fns().lock_bitstream)(session.raw(), &mut lock) };
        let locked = session.check("NvEncLockBitstream", status);
        let unmapped = unmap(&session);
        locked?;
        drop(session);
        // SAFETY: the lock above succeeded and nothing unlocked the buffer
        // since. If unmapping failed, dropping this value unlocks it.
        let bitstream = unsafe { Bitstream::from_lock(output, &lock) };
        unmapped?;
        Ok(bitstream)
    }

    /// Changes the bitrate and its buffer without a new session and
    /// without a keyframe.
    ///
    /// On failure the encoder keeps its previous rate control.
    pub fn set_bitrate(&mut self, rate: ConstantBitrate) -> Result<()> {
        validate_rate(&rate)?;
        if rate == self.config.rate_control {
            return Ok(());
        }
        let mut candidate = Box::new(*self.raw_config);
        apply_rate(&rate, &mut candidate.rcParams);

        let mut params = Box::new(sys::NV_ENC_RECONFIGURE_PARAMS {
            version: sys::NVCODEC_NV_ENC_RECONFIGURE_PARAMS_VER,
            reInitEncodeParams: *self.init,
            ..Default::default()
        });
        params.reInitEncodeParams.encodeConfig = &mut *candidate;

        let session = self.shared.lock()?;
        // SAFETY: the session is live and locked; `params` is initialised
        // for its version and points at `candidate`, which outlives the
        // call.
        let status = unsafe { (session.fns().reconfigure_encoder)(session.raw(), &mut *params) };
        session.check("NvEncReconfigureEncoder", status)?;
        drop(session);

        self.raw_config = candidate;
        self.config.rate_control = rate;
        Ok(())
    }

    /// The stream headers: SPS and PPS for H.264, VPS, SPS and PPS for
    /// HEVC, the sequence header for AV1.
    pub fn sequence_headers(&self) -> Result<Vec<u8>> {
        let mut buffer = vec![0u8; sys::NV_MAX_SEQ_HDR_LEN as usize];
        let mut written = 0u32;
        let mut payload = sys::NV_ENC_SEQUENCE_PARAM_PAYLOAD {
            version: sys::NVCODEC_NV_ENC_SEQUENCE_PARAM_PAYLOAD_VER,
            inBufferSize: sys::NV_MAX_SEQ_HDR_LEN,
            spsppsBuffer: buffer.as_mut_ptr().cast(),
            outSPSPPSPayloadSize: &mut written,
            ..Default::default()
        };
        let session = self.shared.lock()?;
        // SAFETY: the session is live and locked; the payload names a
        // buffer of the size it declares and a valid out-pointer.
        let status = unsafe { (session.fns().get_sequence_params)(session.raw(), &mut payload) };
        session.check("NvEncGetSequenceParams", status)?;
        drop(session);
        buffer.truncate((written as usize).min(buffer.len()));
        Ok(buffer)
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        let Some(session) = self.shared.lock_for_release() else {
            return;
        };
        let mut params = sys::NV_ENC_PIC_PARAMS {
            version: sys::NVCODEC_NV_ENC_PIC_PARAMS_VER,
            encodePicFlags: sys::NV_ENC_PIC_FLAG_EOS as u32,
            ..Default::default()
        };
        // SAFETY: the session is live and locked; an end-of-stream picture
        // names no buffers. It tells the encoder to finish what it holds
        // before its buffers and the session are released.
        unsafe { (session.fns().encode_picture)(session.raw(), &mut params) };
    }
}

impl core::fmt::Debug for Encoder {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Encoder")
            .field("config", &self.config)
            .field("tuning", &self.tuning)
            .finish_non_exhaustive()
    }
}
